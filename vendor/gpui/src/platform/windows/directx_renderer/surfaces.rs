//! Ours (Kanto), see KANTO_PATCH.md: the pictures surfaces carry on Windows. A D3D11
//! picture is an NV12 texture the video decoder shares from this GPU: it is opened once
//! per key and read while holding its keyed mutex. An NV12 picture in memory is uploaded
//! once per version into two textures. Either way the shader turns YCbCr into RGB.
use super::{
    create_blend_state, create_fragment_shader, create_vertex_shader,
    shader_resources::{RawShaderBytes, ShaderModule, ShaderTarget},
    update_buffer,
};
use crate::{D3d11Surface, Nv12Surface, PaintSurface, SurfaceSource, SurfaceSupport};
use anyhow::{Context as _, Result, anyhow};
use collections::FxHashMap;
use std::{any::Any, sync::Arc};
use windows::{
    Win32::{
        Foundation::{HANDLE, LUID},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{HRESULT, Interface},
};

/// Draws a shared texture or a texture pair may go unused before it is let go. The
/// decoder cycles through a handful of textures, so a live stream keeps using them.
const UNUSED_DRAWS: u64 = 30;

/// Whether what was last drawn in draw `last_used` has gone unused too long by `draw`.
fn unused_too_long(last_used: u64, draw: u64) -> bool {
    last_used + UNUSED_DRAWS < draw
}

/// How long a draw waits for the decoder to let go of a picture. The decoder never
/// writes the picture on show, so waiting at all means something is wrong.
const ACQUIRE_TIMEOUT_MS: u32 = 100;
/// What IDXGIKeyedMutex::AcquireSync returns, as a success code, when it timed out.
const WAIT_TIMEOUT: HRESULT = HRESULT(0x102);

/// `cbuffer SurfaceParams` in shaders.hlsl.
#[repr(C)]
#[derive(Clone, Copy)]
struct SurfaceParams {
    bounds: [f32; 4],
    content_mask: [f32; 4],
    /// YCbCr (and 1) to RGB, one row a channel.
    to_rgb: [[f32; 4]; 3],
    /// The share of each texture the picture covers.
    uv_scale: [f32; 2],
    pad: [f32; 2],
}

struct Opened {
    handle: isize,
    mutex: IDXGIKeyedMutex,
    views: [Option<ID3D11ShaderResourceView>; 2],
    uv_scale: [f32; 2],
    last_used: u64,
}

struct Uploaded {
    textures: [ID3D11Texture2D; 2],
    views: [Option<ID3D11ShaderResourceView>; 2],
    size: (u32, u32),
    version: Option<u64>,
    last_used: u64,
}

pub(crate) struct DirectXSurfaces {
    /// The LUID of the adapter this renderer draws on, as `adapter_key` makes it.
    adapter: u64,
    vertex: ID3D11VertexShader,
    fragment: ID3D11PixelShader,
    blend_state: ID3D11BlendState,
    params: [Option<ID3D11Buffer>; 1],
    sampler: [Option<ID3D11SamplerState>; 1],
    shared: FxHashMap<u64, Opened>,
    nv12: FxHashMap<u64, Uploaded>,
    /// Counts draws, for letting go of what goes unused.
    draw: u64,
    /// The pictures this draw and the one before showed. The keyed mutex orders the GPU
    /// work; holding them keeps the decoder from refilling a texture a queued draw reads.
    drawing: Vec<Arc<dyn Any + Send + Sync>>,
    drawn: Vec<Arc<dyn Any + Send + Sync>>,
    failure: Option<String>,
}

/// An adapter LUID as one number: `(HighPart as u32) << 32 | LowPart`.
pub(crate) fn adapter_key(luid: LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | luid.LowPart as u64
}

impl DirectXSurfaces {
    pub fn new(device: &ID3D11Device, adapter: &IDXGIAdapter1) -> Result<Self> {
        let adapter = adapter_key(unsafe { adapter.GetDesc1() }?.AdapterLuid);
        let vertex = {
            let raw_shader = RawShaderBytes::new(ShaderModule::Surface, ShaderTarget::Vertex)?;
            create_vertex_shader(device, raw_shader.as_bytes())?
        };
        let fragment = {
            let raw_shader = RawShaderBytes::new(ShaderModule::Surface, ShaderTarget::Fragment)?;
            create_fragment_shader(device, raw_shader.as_bytes())?
        };
        let params = unsafe {
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<SurfaceParams>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut buffer = None;
            device.CreateBuffer(&desc, None, Some(&mut buffer))?;
            [buffer]
        };
        // Clamped, so the edges of the picture do not pick up the opposite edge.
        let sampler = unsafe {
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_ALWAYS,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: D3D11_FLOAT32_MAX,
            };
            let mut output = None;
            device.CreateSamplerState(&desc, Some(&mut output))?;
            [output]
        };
        Ok(Self {
            adapter,
            vertex,
            fragment,
            blend_state: create_blend_state(device)?,
            params,
            sampler,
            shared: FxHashMap::default(),
            nv12: FxHashMap::default(),
            draw: 0,
            drawing: Vec::new(),
            drawn: Vec::new(),
            failure: None,
        })
    }

    pub fn support(&self) -> SurfaceSupport {
        SurfaceSupport {
            dmabuf: None,
            d3d11_adapter: Some(self.adapter),
            nv12: true,
        }
    }

    /// Opens a shared texture now, so a failure shows before the picture is painted.
    pub fn prepare(&mut self, device: &ID3D11Device, source: &SurfaceSource) -> Result<()> {
        match source {
            SurfaceSource::D3d11(surface) => self.open(device, surface).map(|_| ()),
            SurfaceSource::Nv12(surface) if !surface.is_whole() => {
                Err(anyhow!("an NV12 picture is shorter than its size"))
            }
            SurfaceSource::Nv12(_) => Ok(()),
        }
    }

    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// Call before each draw: lets go of the pictures two draws back and of textures
    /// that went unused a while (D3D11 keeps them alive for work still queued).
    pub fn begin_frame(&mut self) {
        self.drawn = std::mem::take(&mut self.drawing);
        self.draw += 1;
        let draw = self.draw;
        self.shared
            .retain(|_, opened| !unused_too_long(opened.last_used, draw));
        self.nv12
            .retain(|_, uploaded| !unused_too_long(uploaded.last_used, draw));
    }

    fn open(&mut self, device: &ID3D11Device, surface: &D3d11Surface) -> Result<&mut Opened> {
        if self
            .shared
            .get(&surface.key)
            .is_some_and(|opened| opened.handle != surface.handle)
        {
            self.shared.remove(&surface.key);
        }
        if !self.shared.contains_key(&surface.key) {
            if surface.adapter != self.adapter {
                return Err(anyhow!(
                    "the picture is on adapter {:#x}, this window draws on {:#x}",
                    surface.adapter,
                    self.adapter
                ));
            }
            let device1: ID3D11Device1 = device.cast().context("D3D11.1 is missing")?;
            let texture: ID3D11Texture2D =
                unsafe { device1.OpenSharedResource1(HANDLE(surface.handle as *mut _)) }
                    .context("opening the shared texture")?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            if desc.Format != DXGI_FORMAT_NV12 {
                return Err(anyhow!("the shared texture is {:?}, not NV12", desc.Format));
            }
            let mutex: IDXGIKeyedMutex = texture
                .cast()
                .context("the shared texture has no keyed mutex")?;
            // An R8 view reads the luma plane of an NV12 texture, an R8G8 view the chroma.
            let views = [
                plane_view(device, &texture, DXGI_FORMAT_R8_UNORM)?,
                plane_view(device, &texture, DXGI_FORMAT_R8G8_UNORM)?,
            ];
            self.shared.insert(
                surface.key,
                Opened {
                    handle: surface.handle,
                    mutex,
                    views,
                    uv_scale: crate::plane_share(
                        (surface.width, surface.height),
                        (desc.Width, desc.Height),
                    ),
                    last_used: self.draw,
                },
            );
        }
        Ok(self.shared.get_mut(&surface.key).expect("opened above"))
    }

    /// The views of an NV12 picture in memory, uploaded when its version is new.
    fn upload(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        nv12: &Nv12Surface,
    ) -> Result<[Option<ID3D11ShaderResourceView>; 2]> {
        let size = (nv12.width, nv12.height);
        if self
            .nv12
            .get(&nv12.key)
            .is_some_and(|uploaded| uploaded.size != size)
        {
            // D3D11 keeps the old pair alive for draws still queued.
            self.nv12.remove(&nv12.key);
        }
        if !self.nv12.contains_key(&nv12.key) {
            let (chroma_width, chroma_height) = (size.0.div_ceil(2), size.1.div_ceil(2));
            let (luma, luma_view) = plane_texture(device, DXGI_FORMAT_R8_UNORM, size.0, size.1)?;
            let (chroma, chroma_view) =
                plane_texture(device, DXGI_FORMAT_R8G8_UNORM, chroma_width, chroma_height)?;
            self.nv12.insert(
                nv12.key,
                Uploaded {
                    textures: [luma, chroma],
                    views: [luma_view, chroma_view],
                    size,
                    version: None,
                    last_used: self.draw,
                },
            );
        }
        let uploaded = self.nv12.get_mut(&nv12.key).expect("made above");
        uploaded.last_used = self.draw;
        if uploaded.version != Some(nv12.version) {
            let split = (nv12.width * nv12.height) as usize;
            unsafe {
                context.UpdateSubresource(
                    &uploaded.textures[0],
                    0,
                    None,
                    nv12.data.as_ptr() as *const _,
                    nv12.width,
                    0,
                );
                context.UpdateSubresource(
                    &uploaded.textures[1],
                    0,
                    None,
                    nv12.data[split..].as_ptr() as *const _,
                    nv12.width.div_ceil(2) * 2,
                    0,
                );
            }
            uploaded.version = Some(nv12.version);
        }
        Ok(uploaded.views.clone())
    }

    /// Draws a batch of surfaces. A picture that cannot be drawn is left out and its
    /// failure reported through `take_failure`.
    pub fn draw(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        viewport: &[D3D11_VIEWPORT],
        global_params: &[Option<ID3D11Buffer>],
        surfaces: &[PaintSurface],
    ) -> Result<()> {
        unsafe {
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.RSSetViewports(Some(viewport));
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.fragment, None);
            context.VSSetConstantBuffers(0, Some(global_params));
            context.PSSetConstantBuffers(0, Some(global_params));
            context.VSSetConstantBuffers(1, Some(&self.params));
            context.PSSetConstantBuffers(1, Some(&self.params));
            context.PSSetSamplers(1, Some(&self.sampler));
            context.OMSetBlendState(&self.blend_state, None, 0xFFFFFFFF);
        }
        for surface in surfaces {
            let draw = self.draw;
            let picked = match &surface.source {
                SurfaceSource::D3d11(shared) => self.open(device, shared).map(|opened| {
                    opened.last_used = draw;
                    let mutex = Some(opened.mutex.clone());
                    (opened.views.clone(), shared.range, opened.uv_scale, mutex)
                }),
                SurfaceSource::Nv12(nv12) if !nv12.is_whole() => {
                    Err(anyhow!("an NV12 picture is shorter than its size"))
                }
                SurfaceSource::Nv12(nv12) => self
                    .upload(device, context, nv12)
                    .map(|views| (views, nv12.range, [1.0; 2], None)),
            };
            let (views, range, uv_scale, mutex) = match picked {
                Ok(picked) => picked,
                Err(err) => {
                    self.failure = Some(format!("{err:#}"));
                    continue;
                }
            };
            let bounds = surface.bounds;
            let mask = surface.content_mask.bounds;
            update_buffer(
                context,
                self.params[0].as_ref().expect("made in new"),
                &[SurfaceParams {
                    bounds: [
                        bounds.origin.x.0,
                        bounds.origin.y.0,
                        bounds.size.width.0,
                        bounds.size.height.0,
                    ],
                    content_mask: [
                        mask.origin.x.0,
                        mask.origin.y.0,
                        mask.size.width.0,
                        mask.size.height.0,
                    ],
                    to_rgb: crate::ycbcr_to_rgb(range),
                    uv_scale,
                    pad: [0.0; 2],
                }],
            )?;
            if let Some(mutex) = &mutex {
                // The safe wrapper turns WAIT_TIMEOUT into Ok, so look at the code itself.
                let code = unsafe {
                    (Interface::vtable(mutex).AcquireSync)(
                        Interface::as_raw(mutex),
                        0,
                        ACQUIRE_TIMEOUT_MS,
                    )
                };
                if code == WAIT_TIMEOUT || code.is_err() {
                    self.failure = Some(format!(
                        "the decoder held the picture for over {ACQUIRE_TIMEOUT_MS} ms ({code:?})"
                    ));
                    continue;
                }
            }
            unsafe {
                context.PSSetShaderResources(2, Some(&views));
                context.Draw(4, 0);
                // Not left bound: the next acquire of a shared texture is the decoder's.
                context.PSSetShaderResources(2, Some(&[None, None]));
            }
            if let Some(mutex) = mutex {
                if let Err(err) = unsafe { mutex.ReleaseSync(0) } {
                    self.failure = Some(format!("handing the picture back: {err}"));
                }
            }
            if let SurfaceSource::D3d11(shared) = &surface.source {
                self.drawing.push(shared.keep_alive.clone());
            }
        }
        Ok(())
    }
}

fn plane_texture(
    device: &ID3D11Device,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, Option<ID3D11ShaderResourceView>)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }?;
    let texture = texture.context("no plane texture")?;
    let view = plane_view(device, &texture, format)?;
    Ok((texture, view))
}

fn plane_view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
) -> Result<Option<ID3D11ShaderResourceView>> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    };
    let mut view = None;
    unsafe { device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view)) }
        .with_context(|| format!("a {format:?} view"))?;
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_luid_packs_high_over_low() {
        let luid = LUID {
            LowPart: 0x1234,
            HighPart: -1,
        };
        assert_eq!(adapter_key(luid), 0xffff_ffff_0000_1234);
        let luid = LUID {
            LowPart: 0xdead_beef,
            HighPart: 7,
        };
        assert_eq!(adapter_key(luid), 0x0000_0007_dead_beef);
    }

    #[test]
    fn textures_are_let_go_only_after_thirty_unused_draws() {
        assert!(!unused_too_long(10, 10));
        assert!(!unused_too_long(10, 40));
        assert!(unused_too_long(10, 41));
    }

    #[test]
    fn params_match_the_shader_constant_buffer() {
        // Two bounds, three float4 rows, a float2 and its padding: 96 bytes.
        assert_eq!(std::mem::size_of::<SurfaceParams>(), 96);
    }
}
