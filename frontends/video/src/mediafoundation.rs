//! Media Foundation (Windows): Microsoft's H.264 decoder MFT in D3D11 mode, so it decodes
//! on the GPU through DXVA. For a window on the same GPU each wanted picture is copied on
//! the GPU into a texture shared with the window (an NT handle and a keyed mutex), and
//! never leaves the GPU. Otherwise it is read back once: as NV12 planes the window
//! converts, or through the GPU's video processor as BGRA.

use crate::{
    clip, AccessUnit, Copies, DecodeError, Decoder, DecoderKind, NativeDecoder, Output, Picture,
    StreamConfig, WindowGpu, MAX_PIXELS,
};
use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use windows::core::Interface;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HMODULE, LUID, RECT, RPC_E_CHANGED_MODE, S_OK,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11 as d3d;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory1, IDXGIKeyedMutex, IDXGIResource1,
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE,
};
use windows::Win32::Media::MediaFoundation as mf;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};

/// Picture buffers kept for reuse.
const SPARE: usize = 3;
/// D3D11's colour space bits: YCbCr_Matrix (bit 2) 0 is BT.601, Nominal_Range (bits 4 and
/// 5) 1 is 16 to 235.
const BT601_LIMITED: d3d::D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    d3d::D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 4 };
/// RGB_Range (bit 1) 0 is full range, 0 to 255.
const FULL_RANGE_RGB: d3d::D3D11_VIDEO_PROCESSOR_COLOR_SPACE =
    d3d::D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
/// Units in a row that fail before the decoder counts as broken.
const FAILURES: u32 = 3;
/// Sample times are in 100 ns steps; the stream is real time, so any steady step does.
const STEP: i64 = 10_000_000 / 60;
/// Microsoft's Basic Render Driver: Direct3D on the CPU, never video hardware.
const BASIC_RENDER: (u32, u32) = (0x1414, 0x8c);
/// Shared textures at most: one for every place a picture can be held at once (the
/// pipeline, the window and the window's draws in flight) and the one being written.
const SHARED_TEXTURES: usize = 8;
/// How long a picture waits for the window to let go of a shared texture, in ms.
const ACQUIRE_MS: u32 = 100;

pub(crate) fn open(output: &Output) -> Result<NativeDecoder, String> {
    let window = match output {
        Output::Native(window) => Some(window),
        Output::Bgra => None,
    };
    let mut decoder = MediaFoundation::new(window)?;
    clip::probe(&mut decoder)?;
    if decoder.on_dxva != Some(true) {
        return Err("Media Foundation decoded the probe picture without DXVA".into());
    }
    tracing::info!(
        gpu = %decoder.gpu.name,
        path = decoder.kind().copies.path,
        "Media Foundation decodes H.264 on the video hardware"
    );
    Ok(Box::new(decoder))
}

/// Probes only: decodes the probe picture into a texture shared with a window on the first
/// adapter, the way the zero-copy path does. Ok with what was shared, or why the picture
/// was read back instead. (WARP, the only adapter on GitHub's Windows runners, has no
/// video decoder: there this says so.)
pub(crate) fn probe_zero_copy() -> Result<String, String> {
    let adapter = first_adapter().ok_or("no graphics adapter")?;
    let window = WindowGpu {
        d3d11_adapter: Some(adapter),
        ..WindowGpu::default()
    };
    let mut decoder = MediaFoundation::new(Some(&window))?;
    let picture = clip::probe_picture(&mut decoder)?;
    if decoder.on_dxva != Some(true) {
        return Err("Media Foundation decoded the probe picture without DXVA".into());
    }
    match picture {
        Picture::D3d11(texture) => Ok(format!(
            "d3d11 texture shared from {}, {}x{} for a {}x{} picture",
            decoder.gpu.name,
            texture.texture_width,
            texture.texture_height,
            texture.width,
            texture.height
        )),
        _ => Err(format!(
            "the picture was read back on {} (the log says why)",
            decoder.gpu.name
        )),
    }
}

/// The first adapter's LUID, as [`adapter_key`] gives it.
fn first_adapter() -> Option<u64> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = factory.EnumAdapters1(0).ok()?;
        let description = adapter.GetDesc1().ok()?;
        Some(adapter_key(description.AdapterLuid))
    }
}

/// An adapter's LUID as one number, `(HighPart as u32) << 32 | LowPart`, the way the window
/// names its own.
pub(crate) fn adapter_key(luid: LUID) -> u64 {
    (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart)
}

/// The adapter with this LUID, when there is one.
fn find_adapter(wanted: u64) -> Option<IDXGIAdapter> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .find(|adapter| {
                adapter
                    .GetDesc1()
                    .is_ok_and(|description| adapter_key(description.AdapterLuid) == wanted)
            })
            .and_then(|adapter| adapter.cast().ok())
    }
}

/// COM on this thread (the multithreaded apartment unless the thread already chose) and
/// Media Foundation for the process, once.
pub(crate) fn start() -> Result<(), String> {
    let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if status.is_err() && status != RPC_E_CHANGED_MODE {
        return Err(format!("COM did not start ({status})"));
    }
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    let started = STARTED.get_or_init(|| {
        let started = unsafe { mf::MFStartup(mf::MF_VERSION, mf::MFSTARTUP_NOSOCKET) };
        started.map_err(|why| format!("Media Foundation did not start ({why})"))
    });
    started.clone()
}

/// A Direct3D 11 device on a real GPU with video support, shared with Media Foundation.
pub(crate) struct Gpu {
    pub(crate) device: d3d::ID3D11Device,
    pub(crate) context: d3d::ID3D11DeviceContext,
    pub(crate) manager: mf::IMFDXGIDeviceManager,
    /// The adapter's own name, for logs.
    pub(crate) name: String,
    /// The adapter's LUID, as [`adapter_key`] gives it.
    pub(crate) adapter: u64,
}

impl Gpu {
    pub(crate) fn open() -> Result<Self, String> {
        Self::open_on(None)
    }

    /// On the adapter with this LUID when there is one, else on the system's first GPU.
    pub(crate) fn open_on(adapter: Option<u64>) -> Result<Self, String> {
        let levels = [
            D3D_FEATURE_LEVEL_11_1,
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        let adapter = adapter.and_then(find_adapter);
        // With an adapter given, Direct3D wants no driver type of its own.
        let driver = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };
        let (mut device, mut context) = (None, None);
        unsafe {
            d3d::D3D11CreateDevice(
                adapter.as_ref(),
                driver,
                HMODULE::default(),
                d3d::D3D11_CREATE_DEVICE_VIDEO_SUPPORT | d3d::D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels[..]),
                d3d::D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|why| format!("no Direct3D 11 GPU with video support ({why})"))?;
            let device: d3d::ID3D11Device = device.ok_or("Direct3D gave no device")?;
            let context = context.ok_or("Direct3D gave no device context")?;
            let adapter = device
                .cast::<IDXGIDevice>()
                .and_then(|dxgi| dxgi.GetAdapter())
                .and_then(|adapter| adapter.GetDesc())
                .map_err(|why| format!("the GPU does not describe itself ({why})"))?;
            let end = adapter
                .Description
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(adapter.Description.len());
            let name = String::from_utf16_lossy(&adapter.Description[..end]);
            if (adapter.VendorId, adapter.DeviceId) == BASIC_RENDER {
                return Err(format!("{name} draws on the CPU"));
            }
            // Media Foundation's threads and ours share the device.
            if let Ok(threads) = device.cast::<d3d::ID3D11Multithread>() {
                let _ = threads.SetMultithreadProtected(true);
            }
            let mut token = 0;
            let mut manager = None;
            mf::MFCreateDXGIDeviceManager(&mut token, &mut manager)
                .map_err(|why| format!("no DXGI device manager ({why})"))?;
            let manager: mf::IMFDXGIDeviceManager = manager.ok_or("no DXGI device manager")?;
            manager
                .ResetDevice(&device, token)
                .map_err(|why| format!("the DXGI device manager refused the GPU ({why})"))?;
            Ok(Self {
                device,
                context,
                manager,
                name,
                adapter: adapter_key(adapter.AdapterLuid),
            })
        }
    }
}

/// The GPU decodes H.264 into NV12.
fn decodes_h264(video: &d3d::ID3D11VideoDevice) -> bool {
    unsafe {
        let profile = d3d::D3D11_DECODER_PROFILE_H264_VLD_NOFGT;
        let listed = (0..video.GetVideoDecoderProfileCount()).any(|index| {
            video
                .GetVideoDecoderProfile(index)
                .is_ok_and(|found| found == profile)
        });
        listed
            && video
                .CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12)
                .is_ok_and(|yes| yes.as_bool())
    }
}

/// A sample holding a copy of `data`.
pub(crate) fn memory_sample(
    data: &[u8],
    time: i64,
    duration: i64,
) -> windows::core::Result<mf::IMFSample> {
    unsafe {
        let buffer = mf::MFCreateMemoryBuffer(data.len() as u32)?;
        let mut memory = std::ptr::null_mut();
        buffer.Lock(&mut memory, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), memory, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(data.len() as u32)?;
        let sample = mf::MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(duration)?;
        Ok(sample)
    }
}

/// The bytes a sample in memory holds.
#[cfg_attr(not(feature = "encode"), allow(dead_code))]
pub(crate) fn sample_bytes(sample: &mf::IMFSample) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut memory = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut memory, None, Some(&mut length))?;
        let bytes = std::slice::from_raw_parts(memory, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

/// An empty output slot for ProcessOutput, with the sample the MFT provides or `sample`.
pub(crate) fn output_slot(
    stream: u32,
    sample: Option<mf::IMFSample>,
) -> mf::MFT_OUTPUT_DATA_BUFFER {
    mf::MFT_OUTPUT_DATA_BUFFER {
        dwStreamID: stream,
        pSample: ManuallyDrop::new(sample),
        dwStatus: 0,
        pEvents: ManuallyDrop::new(None),
    }
}

/// Takes the sample (and drops the events) ProcessOutput left in a slot.
pub(crate) fn take_output(slot: &mut mf::MFT_OUTPUT_DATA_BUFFER) -> Option<mf::IMFSample> {
    unsafe {
        drop(ManuallyDrop::take(&mut slot.pEvents));
        ManuallyDrop::take(&mut slot.pSample)
    }
}

/// The GPU's video processor for one picture size: NV12 decoder textures in, BGRA out,
/// then one copy to memory through a staging texture.
struct Converter {
    /// The decoder texture's size and the picture's (cropped) size.
    sizes: ((u32, u32), (u32, u32)),
    enumerator: d3d::ID3D11VideoProcessorEnumerator,
    processor: d3d::ID3D11VideoProcessor,
    target: d3d::ID3D11Texture2D,
    target_view: d3d::ID3D11VideoProcessorOutputView,
    staging: d3d::ID3D11Texture2D,
}

impl Converter {
    fn new(
        gpu: &Gpu,
        video: &d3d::ID3D11VideoDevice,
        sizes: ((u32, u32), (u32, u32)),
    ) -> windows::core::Result<Self> {
        let ((input_width, input_height), (width, height)) = sizes;
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = d3d::D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: d3d::D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input_width,
            InputHeight: input_height,
            OutputFrameRate: rate,
            OutputWidth: width,
            OutputHeight: height,
            Usage: d3d::D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        unsafe {
            let enumerator = video.CreateVideoProcessorEnumerator(&content)?;
            let support = enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?;
            if (support & d3d::D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32) == 0 {
                return Err(windows::core::Error::new(
                    windows::Win32::Foundation::E_FAIL,
                    "the video processor cannot write BGRA",
                ));
            }
            let processor = video.CreateVideoProcessor(&enumerator, 0)?;
            let mut description = d3d::D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: d3d::D3D11_USAGE_DEFAULT,
                BindFlags: d3d::D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut target = None;
            gpu.device
                .CreateTexture2D(&description, None, Some(&mut target))?;
            let target = target
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            description.Usage = d3d::D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = d3d::D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            gpu.device
                .CreateTexture2D(&description, None, Some(&mut staging))?;
            let staging = staging
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let view = d3d::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: d3d::D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: d3d::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: d3d::D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut target_view = None;
            video.CreateVideoProcessorOutputView(
                &target,
                &enumerator,
                &view,
                Some(&mut target_view),
            )?;
            let target_view = target_view
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let video_context: d3d::ID3D11VideoContext = gpu.context.cast()?;
            let area = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                d3d::D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            // Kanto's streams name no colours: BT.601 limited range in, full-range RGB out,
            // the colours every decoder here gives (see the crate docs).
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &BT601_LIMITED);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &FULL_RANGE_RGB);
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&area));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&area));
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&area));
            Ok(Self {
                sizes,
                enumerator,
                processor,
                target,
                target_view,
                staging,
            })
        }
    }

    /// Converts slice `slice` of `texture` and copies the BGRA rows into `out`.
    fn convert(
        &self,
        gpu: &Gpu,
        video: &d3d::ID3D11VideoDevice,
        texture: &d3d::ID3D11Texture2D,
        slice: u32,
        out: &mut [u8],
    ) -> windows::core::Result<()> {
        let (width, height) = self.sizes.1;
        let (width, height) = (width as usize, height as usize);
        unsafe {
            let view = d3d::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: d3d::D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: d3d::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: d3d::D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: slice,
                    },
                },
            };
            let mut input = None;
            video.CreateVideoProcessorInputView(
                texture,
                &self.enumerator,
                &view,
                Some(&mut input),
            )?;
            let video_context: d3d::ID3D11VideoContext = gpu.context.cast()?;
            let mut streams = [d3d::D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(input),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];
            let drawn =
                video_context.VideoProcessorBlt(&self.processor, &self.target_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            drawn?;
            gpu.context.CopyResource(&self.staging, &self.target);
            let mut mapped = d3d::D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&self.staging, 0, d3d::D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let base = mapped.pData as *const u8;
            let row = width * 4;
            for (y, line) in out.chunks_exact_mut(row).take(height).enumerate() {
                line.copy_from_slice(std::slice::from_raw_parts(
                    base.add(y * mapped.RowPitch as usize),
                    row,
                ));
            }
            gpu.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }
}

/// A decoded picture copied on the GPU into a texture shared with the window. The window
/// opens the handle on its own device and reads the texture under its keyed mutex (key 0).
pub struct SharedTexture {
    /// The picture's size.
    pub width: u32,
    pub height: u32,
    /// The texture's size: the picture's rounded up to even, as NV12 needs.
    pub texture_width: u32,
    pub texture_height: u32,
    /// The same for every picture in one texture, and never the same for two textures:
    /// the window opens each texture once.
    pub key: u64,
    /// The texture's NT handle, open while `keep_alive` lives.
    pub handle: isize,
    /// The LUID of the adapter it is on, as [`adapter_key`] gives it.
    pub adapter: u64,
    pub keep_alive: Arc<dyn Any + Send + Sync>,
}

/// One shared NV12 texture. The decoder writes it again once nobody else holds it.
struct Shared {
    texture: d3d::ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
    handle: HANDLE,
    key: u64,
}

// Direct3D 11 resources may be used and released from any thread; the window only reads
// the handle's number.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Every shared texture there has been in this process, so no two share a key.
static SHARED: AtomicU64 = AtomicU64::new(1);

impl Shared {
    fn new(gpu: &Gpu, (width, height): (u32, u32)) -> windows::core::Result<Self> {
        let description = d3d::D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: d3d::D3D11_USAGE_DEFAULT,
            BindFlags: d3d::D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (d3d::D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0
                | d3d::D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32,
        };
        unsafe {
            let mut texture = None;
            gpu.device
                .CreateTexture2D(&description, None, Some(&mut texture))?;
            let texture = texture
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
            let mutex: IDXGIKeyedMutex = texture.cast()?;
            let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                windows::core::PCWSTR::null(),
            )?;
            Ok(Self {
                texture,
                mutex,
                handle,
                key: SHARED.fetch_add(1, Ordering::Relaxed),
            })
        }
    }
}

/// The shared textures for one picture size.
#[derive(Default)]
struct SharedPool {
    size: (u32, u32),
    textures: Vec<Arc<Shared>>,
}

impl SharedPool {
    /// Copies subresource `subresource` of the decoder's `texture` (`coded` big) into a
    /// free shared texture. None when every one is still held: the picture is skipped.
    fn copy(
        &mut self,
        gpu: &Gpu,
        texture: &d3d::ID3D11Texture2D,
        subresource: u32,
        coded: (u32, u32),
        (width, height): (u32, u32),
    ) -> windows::core::Result<Option<SharedTexture>> {
        let size = shared_size((width, height), coded);
        if self.size != size {
            self.textures.clear();
            self.size = size;
        }
        let free = self
            .textures
            .iter()
            .find(|shared| Arc::strong_count(shared) == 1)
            .cloned();
        let shared = match free {
            Some(shared) => shared,
            None if self.textures.len() < SHARED_TEXTURES => {
                let shared = Arc::new(Shared::new(gpu, size)?);
                self.textures.push(shared.clone());
                shared
            }
            None => return Ok(None),
        };
        unsafe {
            // WAIT_TIMEOUT is a success code the wrapper would let through: check it here.
            let mutex = &shared.mutex;
            let status =
                (Interface::vtable(mutex).AcquireSync)(Interface::as_raw(mutex), 0, ACQUIRE_MS);
            if status != S_OK {
                status.ok()?;
                return Ok(None);
            }
            let area = d3d::D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: size.0,
                bottom: size.1,
                back: 1,
            };
            gpu.context.CopySubresourceRegion(
                &shared.texture,
                0,
                0,
                0,
                0,
                texture,
                subresource,
                Some(&area),
            );
            mutex.ReleaseSync(0)?;
        }
        Ok(Some(SharedTexture {
            width,
            height,
            texture_width: size.0,
            texture_height: size.1,
            key: shared.key,
            handle: shared.handle.0 as isize,
            adapter: gpu.adapter,
            keep_alive: shared,
        }))
    }
}

/// A shared texture's size for a picture: rounded up to even for NV12, and never past the
/// decoder's texture it is copied from.
fn shared_size((width, height): (u32, u32), coded: (u32, u32)) -> (u32, u32) {
    (
        width.div_ceil(2).saturating_mul(2).min(coded.0),
        height.div_ceil(2).saturating_mul(2).min(coded.1),
    )
}

/// An NV12 texture the CPU reads decoded pictures back from, the decoder's size.
struct Staging {
    size: (u32, u32),
    texture: d3d::ID3D11Texture2D,
}

impl Staging {
    fn new(gpu: &Gpu, (width, height): (u32, u32)) -> windows::core::Result<Self> {
        let description = d3d::D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: d3d::D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: d3d::D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe {
            gpu.device
                .CreateTexture2D(&description, None, Some(&mut texture))?;
        }
        let texture = texture
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
        Ok(Self {
            size: (width, height),
            texture,
        })
    }

    /// Copies subresource `subresource` of `texture` here and reads the picture's
    /// `(width, height)` into `out` as planes ([`crate::planes_len`]).
    fn read(
        &self,
        gpu: &Gpu,
        texture: &d3d::ID3D11Texture2D,
        subresource: u32,
        (width, height): (u32, u32),
        out: &mut Vec<u8>,
    ) -> windows::core::Result<()> {
        let (width, height) = (width as usize, height as usize);
        out.resize(crate::planes_len(width as u32, height as u32), 0);
        unsafe {
            gpu.context.CopySubresourceRegion(
                &self.texture,
                0,
                0,
                0,
                0,
                texture,
                subresource,
                None,
            );
            let mut mapped = d3d::D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&self.texture, 0, d3d::D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let base = mapped.pData as *const u8;
            let pitch = mapped.RowPitch as usize;
            let (luma, chroma) = out.split_at_mut(width * height);
            for (row, line) in luma.chunks_exact_mut(width).enumerate() {
                line.copy_from_slice(std::slice::from_raw_parts(base.add(row * pitch), width));
            }
            // The Cb and Cr rows follow the texture's luma rows.
            let pairs = base.add(pitch * self.size.1 as usize);
            let chroma_row = width.div_ceil(2) * 2;
            for (row, line) in chroma.chunks_exact_mut(chroma_row).enumerate() {
                line.copy_from_slice(std::slice::from_raw_parts(
                    pairs.add(row * pitch),
                    chroma_row,
                ));
            }
            gpu.context.Unmap(&self.texture, 0);
        }
        Ok(())
    }
}

/// Where a wanted picture goes.
enum Mode {
    /// Copied on the GPU into a texture the window opens.
    Shared(SharedPool),
    /// Read back as NV12 planes the window converts.
    Planes(Option<Staging>),
    /// Turned into BGRA by the video processor and read back.
    Bgra,
}

/// Where pictures go once they can't be shared: planes when the window draws them.
fn readback(planes: bool) -> Mode {
    if planes {
        Mode::Planes(None)
    } else {
        Mode::Bgra
    }
}

struct MediaFoundation {
    gpu: Gpu,
    video: d3d::ID3D11VideoDevice,
    transform: mf::IMFTransform,
    converter: Option<Converter>,
    mode: Mode,
    /// The window draws planes: where pictures go when sharing them fails.
    planes: bool,
    headers: Vec<u8>,
    /// The cropped size the stream's configuration gives.
    size: Option<(u32, u32)>,
    stream: Vec<u8>,
    time: i64,
    spare: Vec<Vec<u8>>,
    failures: u32,
    /// Whether the last picture came out of DXVA (a decoder-bound texture). None until one has.
    on_dxva: Option<bool>,
}

// Media Foundation's objects here live in the multithreaded apartment and the device is
// multithread protected; the decoder is used by one thread at a time.
unsafe impl Send for MediaFoundation {}

impl MediaFoundation {
    fn new(window: Option<&WindowGpu>) -> Result<Self, String> {
        start()?;
        let shared = window.and_then(|window| window.d3d11_adapter);
        let planes = window.is_some_and(|window| window.planes);
        let gpu = Gpu::open_on(shared)?;
        let mode = match shared {
            Some(adapter) if adapter == gpu.adapter => Mode::Shared(SharedPool::default()),
            Some(_) => {
                tracing::info!(gpu = %gpu.name, "the window draws on another GPU than the decoder; pictures are read back");
                readback(planes)
            }
            None => readback(planes),
        };
        let video: d3d::ID3D11VideoDevice = gpu
            .device
            .cast()
            .map_err(|why| format!("{} has no video device ({why})", gpu.name))?;
        if !decodes_h264(&video) {
            return Err(format!("{} does not decode H.264", gpu.name));
        }
        let transform = unsafe { decoder_transform(&gpu) }?;
        Ok(Self {
            gpu,
            video,
            transform,
            converter: None,
            mode,
            planes,
            headers: Vec::new(),
            size: None,
            stream: Vec::new(),
            time: 0,
            spare: Vec::new(),
            failures: 0,
            on_dxva: None,
        })
    }

    /// Sends `self.stream` and takes what comes out.
    fn decode_stream(&mut self, key: bool, want: bool) -> windows::core::Result<Option<Picture>> {
        let sample = memory_sample(&self.stream, self.time, STEP)?;
        self.time += STEP;
        unsafe {
            if key {
                sample.SetUINT32(&mf::MFSampleExtension_CleanPoint, 1)?;
            }
            let mut picture = None;
            if let Err(why) = self.transform.ProcessInput(0, &sample, 0) {
                if why.code() != mf::MF_E_NOTACCEPTING {
                    return Err(why);
                }
                // Pictures are still waiting: take them, then the unit goes in.
                picture = self.drain(want)?;
                self.transform.ProcessInput(0, &sample, 0)?;
            }
            if let Some(newer) = self.drain(want)? {
                if let Some(older) = picture.replace(newer) {
                    self.recycle(older);
                }
            }
            Ok(picture)
        }
    }

    /// Takes every picture the decoder has ready; the newest one when `want` is set.
    unsafe fn drain(&mut self, want: bool) -> windows::core::Result<Option<Picture>> {
        let mut picture = None;
        loop {
            let mut slots = [output_slot(0, None)];
            let mut status = 0;
            let result = self.transform.ProcessOutput(0, &mut slots, &mut status);
            let sample = take_output(&mut slots[0]);
            match result {
                Ok(()) => {
                    let Some(sample) = sample else {
                        return Ok(picture);
                    };
                    let newer = self.read_sample(&sample, want)?;
                    if let Some(older) = std::mem::replace(&mut picture, newer) {
                        self.recycle(older);
                    }
                }
                Err(why) if why.code() == mf::MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(picture),
                Err(why) if why.code() == mf::MF_E_TRANSFORM_STREAM_CHANGE => {
                    choose_nv12(&self.transform)?
                }
                Err(why) => return Err(why),
            }
        }
    }

    unsafe fn read_sample(
        &mut self,
        sample: &mf::IMFSample,
        want: bool,
    ) -> windows::core::Result<Option<Picture>> {
        let buffer: mf::IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
        let mut raw = std::ptr::null_mut();
        buffer.GetResource(&d3d::ID3D11Texture2D::IID, &mut raw)?;
        let texture = d3d::ID3D11Texture2D::from_raw(raw);
        let subresource = buffer.GetSubresourceIndex()?;
        let mut description = d3d::D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut description);
        self.on_dxva = Some((description.BindFlags & d3d::D3D11_BIND_DECODER.0 as u32) != 0);
        if !want {
            return Ok(None);
        }
        let coded = (description.Width, description.Height);
        let (width, height) = picture_size(self.size, coded);
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Ok(None);
        }
        if let Mode::Shared(pool) = &mut self.mode {
            match pool.copy(&self.gpu, &texture, subresource, coded, (width, height)) {
                Ok(picture) => return Ok(picture.map(Picture::D3d11)),
                Err(why) => {
                    tracing::info!(
                        "pictures can't be shared with the window ({why}); reading them back from now on"
                    );
                    self.mode = readback(self.planes);
                }
            }
        }
        if let Mode::Planes(staging) = &mut self.mode {
            if staging.as_ref().is_none_or(|staging| staging.size != coded) {
                *staging = Some(Staging::new(&self.gpu, coded)?);
            }
            let staging = staging.as_ref().expect("a staging texture for this size");
            let mut data = self.spare.pop().unwrap_or_default();
            staging.read(&self.gpu, &texture, subresource, (width, height), &mut data)?;
            return Ok(Some(Picture::Planes {
                width,
                height,
                data,
            }));
        }
        let sizes = (coded, (width, height));
        if self
            .converter
            .as_ref()
            .is_none_or(|converter| converter.sizes != sizes)
        {
            self.converter = Some(Converter::new(&self.gpu, &self.video, sizes)?);
        }
        let converter = self.converter.as_ref().expect("a converter for this size");
        let mut pixels = self.spare.pop().unwrap_or_default();
        pixels.resize(width as usize * height as usize * 4, 0);
        let slice = subresource / description.MipLevels.max(1);
        converter.convert(&self.gpu, &self.video, &texture, slice, &mut pixels)?;
        Ok(Some(Picture::Bgra {
            width,
            height,
            pixels,
        }))
    }
}

/// The picture's size: the configuration's cropped size when the decoder's texture holds
/// it, else the texture's own.
fn picture_size(configured: Option<(u32, u32)>, texture: (u32, u32)) -> (u32, u32) {
    match configured {
        Some((width, height)) if width <= texture.0 && height <= texture.1 => (width, height),
        _ => texture,
    }
}

/// Microsoft's H.264 decoder on the GPU, low latency, ready for a stream.
unsafe fn decoder_transform(gpu: &Gpu) -> Result<mf::IMFTransform, String> {
    let transform: mf::IMFTransform =
        CoCreateInstance(&mf::CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)
            .map_err(|why| format!("no H.264 decoder in Media Foundation ({why})"))?;
    let attributes = transform
        .GetAttributes()
        .map_err(|why| format!("the decoder has no settings ({why})"))?;
    if attributes.GetUINT32(&mf::MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
        return Err("the H.264 decoder cannot decode on Direct3D 11".into());
    }
    // Every picture comes out as soon as it is decoded.
    let _ = attributes.SetUINT32(&mf::CODECAPI_AVLowLatencyMode, 1);
    transform
        .ProcessMessage(
            mf::MFT_MESSAGE_SET_D3D_MANAGER,
            gpu.manager.as_raw() as usize,
        )
        .map_err(|why| format!("no DXVA for the H.264 decoder ({why})"))?;
    let input = mf::MFCreateMediaType().map_err(|why| why.to_string())?;
    let setup = (|| {
        input.SetGUID(&mf::MF_MT_MAJOR_TYPE, &mf::MFMediaType_Video)?;
        input.SetGUID(&mf::MF_MT_SUBTYPE, &mf::MFVideoFormat_H264)?;
        input.SetUINT32(
            &mf::MF_MT_INTERLACE_MODE,
            mf::MFVideoInterlace_Progressive.0 as u32,
        )?;
        transform.SetInputType(0, &input, 0)?;
        choose_nv12(&transform)?;
        let info = transform.GetOutputStreamInfo(0)?;
        if (info.dwFlags & mf::MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) == 0 {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "the decoder wants pictures in memory, not on the GPU",
            ));
        }
        transform.ProcessMessage(mf::MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(mf::MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
    })();
    setup.map_err(|why| format!("the H.264 decoder did not start ({why})"))?;
    Ok(transform)
}

/// Picks NV12 among the decoder's output types.
unsafe fn choose_nv12(transform: &mf::IMFTransform) -> windows::core::Result<()> {
    for index in 0.. {
        let kind = match transform.GetOutputAvailableType(0, index) {
            Ok(kind) => kind,
            Err(why) if why.code() == mf::MF_E_NO_MORE_TYPES => break,
            Err(why) => return Err(why),
        };
        if kind.GetGUID(&mf::MF_MT_SUBTYPE)? == mf::MFVideoFormat_NV12 {
            return transform.SetOutputType(0, &kind, 0);
        }
    }
    Err(windows::core::Error::new(
        windows::Win32::Foundation::E_FAIL,
        "the decoder offers no NV12",
    ))
}

impl Decoder for MediaFoundation {
    type Picture = Picture;

    fn kind(&self) -> DecoderKind {
        let copies = match self.mode {
            Mode::Shared(_) => Copies::D3D11,
            // Copied into a staging texture, read back, uploaded.
            Mode::Planes(_) => Copies::new("planes", 1, 2, false),
            // Converted by the video processor, copied into a staging texture, read back,
            // uploaded.
            Mode::Bgra => Copies::new("bgra", 2, 2, false),
        };
        DecoderKind::new("mediafoundation", true, copies)
    }

    fn configure(&mut self, config: &StreamConfig) -> Result<(), DecodeError> {
        self.headers = config.annex_b_headers();
        self.size = config.size;
        // The next unit is a key picture: nothing before it is needed.
        let flushed = unsafe {
            self.transform
                .ProcessMessage(mf::MFT_MESSAGE_COMMAND_FLUSH, 0)
        };
        flushed.map_err(|why| DecodeError::Broken(format!("the decoder did not flush ({why})")))
    }

    fn decode(
        &mut self,
        unit: &AccessUnit<'_>,
        want: bool,
    ) -> Result<Option<Picture>, DecodeError> {
        self.stream.clear();
        if unit.key {
            self.stream.extend_from_slice(&self.headers);
        }
        unit.annex_b(&mut self.stream).ok_or(DecodeError::NeedKey)?;
        match self.decode_stream(unit.key, want) {
            Ok(picture) => {
                self.failures = 0;
                Ok(picture)
            }
            Err(why) if gpu_lost(why.code()) => {
                Err(DecodeError::Broken(format!("the GPU went away ({why})")))
            }
            Err(why) => {
                self.failures += 1;
                if self.failures >= FAILURES {
                    return Err(DecodeError::Broken(why.to_string()));
                }
                tracing::debug!("Media Foundation unit failed ({why})");
                Err(DecodeError::NeedKey)
            }
        }
    }

    fn recycle(&mut self, picture: Picture) {
        // A shared picture just lets its texture go.
        if let Picture::Bgra { pixels, .. } | Picture::Planes { data: pixels, .. } = picture {
            if self.spare.len() < SPARE && pixels.capacity() > 0 {
                self.spare.push(pixels);
            }
        }
    }
}

fn gpu_lost(code: windows::core::HRESULT) -> bool {
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET};
    code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(mf::MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_adapter_luid_packs_high_over_low() {
        let luid = LUID {
            LowPart: 0x1234_5678,
            HighPart: -1,
        };
        assert_eq!(adapter_key(luid), 0xffff_ffff_1234_5678);
        let luid = LUID {
            LowPart: 7,
            HighPart: 2,
        };
        assert_eq!(adapter_key(luid), (2 << 32) | 7);
    }

    #[test]
    fn a_shared_texture_is_even_and_never_past_the_decoder_s() {
        assert_eq!(shared_size((1280, 720), (1280, 736)), (1280, 720));
        assert_eq!(shared_size((1279, 719), (1280, 736)), (1280, 720));
        assert_eq!(shared_size((1281, 720), (1296, 736)), (1282, 720));
    }

    #[test]
    fn the_cropped_size_is_used_when_the_texture_holds_it() {
        assert_eq!(picture_size(Some((1920, 1080)), (1920, 1088)), (1920, 1080));
        assert_eq!(picture_size(None, (1280, 720)), (1280, 720));
        assert_eq!(
            picture_size(Some((1920, 1080)), (1280, 720)),
            (1280, 720),
            "a stale size"
        );
    }
}
