//! Ours (Kanto), see KANTO_PATCH.md: the pictures surfaces carry on Linux. A dmabuf
//! picture is imported once per key (the decoder's surface) and sampled where the video
//! hardware wrote it; an NV12 picture in memory is uploaded once per version into two
//! textures. Either way the shader turns YCbCr into RGB. What a draw samples stays alive
//! until the GPU is done with that draw.
use crate::{DmabufSurface, Nv12Surface, PaintSurface, SurfaceSource, SurfaceSupport, YuvRange};
use anyhow::{Result, anyhow};
use blade_graphics as gpu;
use blade_util::{BufferBelt, BufferBeltDescriptor};
use collections::FxHashMap;
use std::{any::Any, sync::Arc};

/// Draws an import or a texture pair may go unused before it is freed. The decoder
/// cycles through a handful of surfaces, so a live stream keeps using its imports.
const UNUSED_DRAWS: u64 = 30;

/// Whether what was last drawn in draw `last_used` has gone unused too long by `draw`.
fn unused_too_long(last_used: u64, draw: u64) -> bool {
    last_used + UNUSED_DRAWS < draw
}

/// What the shader samples for one surface.
pub(crate) struct SurfaceTextures {
    pub y: gpu::TextureView,
    pub cb_cr: gpu::TextureView,
    pub range: YuvRange,
    /// The share of each texture the picture covers (planes may be padded).
    pub uv_scale: [f32; 2],
}

struct Imported {
    luma: gpu::DmabufTexture,
    chroma: gpu::DmabufTexture,
    uv_scale: [f32; 2],
    last_used: u64,
}

struct Uploaded {
    textures: [gpu::Texture; 2],
    views: [gpu::TextureView; 2],
    size: (u32, u32),
    version: Option<u64>,
    last_used: u64,
}

pub(crate) struct BladeSurfaces {
    dmabufs: FxHashMap<u64, Imported>,
    nv12: FxHashMap<u64, Uploaded>,
    /// Texture pairs of NV12 streams that changed size, freed once unused a while.
    resized: Vec<Uploaded>,
    upload_belt: BufferBelt,
    /// Counts draws, for freeing what goes unused.
    draw: u64,
    /// What this draw samples, kept alive until the GPU is done with it: during the
    /// next draw, which waits for this one at its end.
    drawing: Vec<Arc<dyn Any + Send + Sync>>,
    in_flight: Vec<Arc<dyn Any + Send + Sync>>,
    /// Dmabuf keys taken from the decoder for this draw, handed back after it.
    acquired: Vec<u64>,
    failure: Option<String>,
}

impl BladeSurfaces {
    pub fn new() -> Self {
        Self {
            dmabufs: FxHashMap::default(),
            nv12: FxHashMap::default(),
            resized: Vec::new(),
            upload_belt: BufferBelt::new(BufferBeltDescriptor {
                memory: gpu::Memory::Upload,
                min_chunk_size: 0x10000,
                alignment: 64,
            }),
            draw: 0,
            drawing: Vec::new(),
            in_flight: Vec::new(),
            acquired: Vec::new(),
            failure: None,
        }
    }

    pub fn support(gpu: &gpu::Context) -> SurfaceSupport {
        let dmabuf = gpu.dmabuf_support().map(|support| {
            let modifiers = |format| {
                support
                    .modifiers
                    .iter()
                    .find(|(known, _)| *known == format)
                    .map(|(_, modifiers)| modifiers.clone())
                    .unwrap_or_default()
            };
            crate::DmabufSupport {
                render_node: support.render_node,
                luma_modifiers: modifiers(gpu::TextureFormat::R8Unorm),
                chroma_modifiers: modifiers(gpu::TextureFormat::Rg8Unorm),
            }
        });
        SurfaceSupport {
            dmabuf,
            d3d11_adapter: None,
            nv12: true,
        }
    }

    /// Imports a dmabuf surface now, so a failure shows before the picture is painted.
    pub fn prepare(&mut self, gpu: &gpu::Context, source: &SurfaceSource) -> Result<()> {
        match source {
            SurfaceSource::Dmabuf(surface) => self.import(gpu, surface).map(|_| ()),
            SurfaceSource::Nv12(surface) if !surface.is_whole() => {
                Err(anyhow!("an NV12 picture is shorter than its size"))
            }
            SurfaceSource::Nv12(_) => Ok(()),
        }
    }

    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    fn import(&mut self, gpu: &gpu::Context, surface: &DmabufSurface) -> Result<&mut Imported> {
        if !self.dmabufs.contains_key(&surface.key) {
            if let Some(node) = gpu.dmabuf_support().and_then(|support| support.render_node)
                && node != surface.render_node
            {
                return Err(anyhow!(
                    "the picture is on render node {:?}, this window draws on {:?}",
                    surface.render_node,
                    node
                ));
            }
            let plane = |index: usize| {
                let plane = &surface.planes[index];
                let texture = gpu::DmabufPlane {
                    fd: plane.fd,
                    offset: plane.offset as u64,
                    pitch: plane.pitch as u64,
                    modifier: plane.modifier,
                };
                let size = gpu::Extent {
                    width: plane.width,
                    height: plane.height,
                    depth: 1,
                };
                (texture, size)
            };
            let (luma, luma_size) = plane(0);
            let (chroma, chroma_size) = plane(1);
            let luma = gpu
                .import_dmabuf(luma, gpu::TextureFormat::R8Unorm, luma_size)
                .map_err(|err| anyhow!("importing the luma plane: {err}"))?;
            let chroma = match gpu.import_dmabuf(chroma, gpu::TextureFormat::Rg8Unorm, chroma_size)
            {
                Ok(chroma) => chroma,
                Err(err) => {
                    gpu.destroy_dmabuf(luma);
                    return Err(anyhow!("importing the chroma plane: {err}"));
                }
            };
            self.dmabufs.insert(
                surface.key,
                Imported {
                    luma,
                    chroma,
                    uv_scale: crate::plane_share(
                        (surface.width, surface.height),
                        (luma_size.width, luma_size.height),
                    ),
                    last_used: self.draw,
                },
            );
        }
        Ok(self.dmabufs.get_mut(&surface.key).expect("imported above"))
    }

    /// Imports, uploads and takes from the decoder what this draw's surfaces sample.
    /// Records into `encoder` outside of any pass.
    pub fn before_frame(
        &mut self,
        gpu: &gpu::Context,
        encoder: &mut gpu::CommandEncoder,
        surfaces: &[PaintSurface],
    ) {
        let mut uploads = Vec::new();
        for surface in surfaces {
            match &surface.source {
                SurfaceSource::Dmabuf(dmabuf) => {
                    let draw = self.draw;
                    let fresh = !self.acquired.contains(&dmabuf.key);
                    let imported = self.import(gpu, dmabuf).map(|imported| {
                        imported.last_used = draw;
                        if fresh {
                            encoder.acquire_dmabuf(&imported.luma);
                            encoder.acquire_dmabuf(&imported.chroma);
                        }
                    });
                    if let Err(err) = imported {
                        self.failure = Some(format!("{err:#}"));
                        continue;
                    }
                    if fresh {
                        self.acquired.push(dmabuf.key);
                    }
                    self.drawing.push(dmabuf.keep_alive.clone());
                }
                SurfaceSource::Nv12(nv12) => {
                    if !nv12.is_whole() {
                        self.failure = Some("an NV12 picture is shorter than its size".into());
                        continue;
                    }
                    let draw = self.draw;
                    let uploaded = self.textures(gpu, encoder, nv12);
                    uploaded.last_used = draw;
                    if uploaded.version != Some(nv12.version) {
                        uploaded.version = Some(nv12.version);
                        uploads.push((uploaded.textures, nv12.clone()));
                    }
                }
            }
        }
        if uploads.is_empty() {
            return;
        }
        let mut transfers = encoder.transfer("surfaces");
        for ([luma, chroma], nv12) in uploads {
            let (width, height) = (nv12.width, nv12.height);
            let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
            let split = (width * height) as usize;
            let end = Nv12Surface::len(width, height);
            for (texture, bytes, row, size) in [
                (luma, &nv12.data[..split], width, (width, height)),
                (
                    chroma,
                    &nv12.data[split..end],
                    chroma_width * 2,
                    (chroma_width, chroma_height),
                ),
            ] {
                let data = self.upload_belt.alloc_bytes(bytes, gpu);
                transfers.copy_buffer_to_texture(
                    data,
                    row,
                    gpu::TexturePiece {
                        texture,
                        mip_level: 0,
                        array_layer: 0,
                        origin: [0, 0, 0],
                    },
                    gpu::Extent {
                        width: size.0,
                        height: size.1,
                        depth: 1,
                    },
                );
            }
        }
    }

    /// The textures for an NV12 stream, made (again) when it is new or changed size.
    fn textures(
        &mut self,
        gpu: &gpu::Context,
        encoder: &mut gpu::CommandEncoder,
        nv12: &Nv12Surface,
    ) -> &mut Uploaded {
        let size = (nv12.width, nv12.height);
        if let Some(old) = self.nv12.get(&nv12.key)
            && old.size != size
        {
            // The GPU may still read the old pair: it is freed once it went unused a while.
            let old = self.nv12.remove(&nv12.key).expect("checked above");
            self.resized.push(old);
        }
        self.nv12.entry(nv12.key).or_insert_with(|| {
            let mut make = |format, width: u32, height: u32| {
                let texture = gpu.create_texture(gpu::TextureDesc {
                    name: "nv12 plane",
                    format,
                    size: gpu::Extent {
                        width,
                        height,
                        depth: 1,
                    },
                    array_layer_count: 1,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: gpu::TextureDimension::D2,
                    usage: gpu::TextureUsage::COPY | gpu::TextureUsage::RESOURCE,
                    external: None,
                });
                let view = gpu.create_texture_view(
                    texture,
                    gpu::TextureViewDesc {
                        name: "",
                        format,
                        dimension: gpu::ViewDimension::D2,
                        subresources: &Default::default(),
                    },
                );
                encoder.init_texture(texture);
                (texture, view)
            };
            let (luma, luma_view) = make(gpu::TextureFormat::R8Unorm, size.0, size.1);
            let (chroma, chroma_view) = make(
                gpu::TextureFormat::Rg8Unorm,
                size.0.div_ceil(2),
                size.1.div_ceil(2),
            );
            Uploaded {
                textures: [luma, chroma],
                views: [luma_view, chroma_view],
                size,
                version: None,
                last_used: 0,
            }
        })
    }

    /// What the shader samples for `source`, if it is ready.
    pub fn sampled(&self, source: &SurfaceSource) -> Option<SurfaceTextures> {
        match source {
            SurfaceSource::Dmabuf(surface) => {
                let imported = self.dmabufs.get(&surface.key)?;
                Some(SurfaceTextures {
                    y: imported.luma.view(),
                    cb_cr: imported.chroma.view(),
                    range: surface.range,
                    uv_scale: imported.uv_scale,
                })
            }
            SurfaceSource::Nv12(surface) => {
                let uploaded = self.nv12.get(&surface.key)?;
                (uploaded.version == Some(surface.version)).then(|| SurfaceTextures {
                    y: uploaded.views[0],
                    cb_cr: uploaded.views[1],
                    range: surface.range,
                    uv_scale: [1.0, 1.0],
                })
            }
        }
    }

    /// Hands the dmabufs back to the decoder. Records outside of any pass.
    pub fn after_pass(&mut self, encoder: &mut gpu::CommandEncoder) {
        for key in self.acquired.drain(..) {
            if let Some(imported) = self.dmabufs.get(&key) {
                encoder.release_dmabuf(&imported.luma);
                encoder.release_dmabuf(&imported.chroma);
            }
        }
    }

    pub fn after_frame(&mut self, sync_point: &gpu::SyncPoint) {
        self.upload_belt.flush(sync_point);
    }

    /// Call once the previous draw is done on the GPU: lets go of what it sampled and
    /// frees what went unused for a while.
    pub fn retire(&mut self, gpu: &gpu::Context) {
        self.in_flight = std::mem::take(&mut self.drawing);
        self.draw += 1;
        let draw = self.draw;
        let stale = |last_used: u64| unused_too_long(last_used, draw);
        let keys: Vec<u64> = self
            .dmabufs
            .iter()
            .filter(|(_, imported)| stale(imported.last_used))
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            if let Some(imported) = self.dmabufs.remove(&key) {
                gpu.destroy_dmabuf(imported.luma);
                gpu.destroy_dmabuf(imported.chroma);
            }
        }
        let keys: Vec<u64> = self
            .nv12
            .iter()
            .filter(|(_, uploaded)| stale(uploaded.last_used))
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            if let Some(uploaded) = self.nv12.remove(&key) {
                free_textures(gpu, uploaded);
            }
        }
        let (stale_pairs, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.resized)
            .into_iter()
            .partition(|uploaded| stale(uploaded.last_used));
        self.resized = kept;
        for uploaded in stale_pairs {
            free_textures(gpu, uploaded);
        }
    }

    /// Frees everything. The GPU must be idle.
    pub fn destroy(&mut self, gpu: &gpu::Context) {
        for (_, imported) in self.dmabufs.drain() {
            gpu.destroy_dmabuf(imported.luma);
            gpu.destroy_dmabuf(imported.chroma);
        }
        for uploaded in self
            .nv12
            .drain()
            .map(|(_, uploaded)| uploaded)
            .chain(self.resized.drain(..))
        {
            free_textures(gpu, uploaded);
        }
        self.upload_belt.destroy(gpu);
        self.drawing.clear();
        self.in_flight.clear();
    }
}

fn free_textures(gpu: &gpu::Context, uploaded: Uploaded) {
    for view in uploaded.views {
        gpu.destroy_texture_view(view);
    }
    for texture in uploaded.textures {
        gpu.destroy_texture(texture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_and_textures_are_freed_only_after_thirty_unused_draws() {
        assert!(!unused_too_long(10, 10));
        assert!(!unused_too_long(10, 40));
        assert!(unused_too_long(10, 41));
    }
}
