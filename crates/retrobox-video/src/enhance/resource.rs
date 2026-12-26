//! 跨平台帧资源、原生纹理句柄与同步契约。

use super::options::{ContentClass, SuperResQuality};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelLayout {
    #[default]
    Rgba8Unorm,
    Bgra8Unorm,
    Rgba16Float,
}

/// 平台原生 GPU 纹理/缓冲不透明句柄，用于同构零拷贝链路。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeTextureHandle {
    AppleMetal {
        mtl_texture_ptr: usize,
        io_surface_ptr: usize,
    },
    WindowsDx12 {
        d3d12_resource_ptr: usize,
        shared_nt_handle: usize,
    },
    VulkanImage {
        vk_image: u64,
        vk_image_view: u64,
        vk_format: i32,
        vk_layout: i32,
        queue_family: u32,
    },
    AndroidHardwareBuffer {
        ahb_ptr: usize,
    },
    OhosNativeBuffer {
        oh_buffer_ptr: usize,
    },
    LinuxDmaBuf {
        fd: i32,
        drm_fourcc: u32,
        modifier: u64,
    },
}

/// 跨队列/跨 API 显式同步原语。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncContract {
    pub wait_handle: Option<u64>,
    pub wait_value: u64,
    pub signal_handle: Option<u64>,
    pub signal_value: u64,
}

/// 统一帧载荷（同时兼容 CPU 软件帧与平台 GPU 纹理零拷贝）。
#[derive(Clone, Debug)]
pub enum FramePayload {
    CpuBuffer {
        data: Arc<Vec<u8>>,
        width: u32,
        height: u32,
        stride_bytes: u32,
        layout: PixelLayout,
    },
    GpuTexture {
        handle: NativeTextureHandle,
        width: u32,
        height: u32,
        layout: PixelLayout,
        sync: SyncContract,
        lease: Option<Arc<NativeSurfaceLease>>,
    },
}

impl FramePayload {
    pub fn from_rgba(data: Arc<Vec<u8>>, width: u32, height: u32) -> Self {
        Self::CpuBuffer {
            data,
            width,
            height,
            stride_bytes: width.saturating_mul(4),
            layout: PixelLayout::Rgba8Unorm,
        }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        match self {
            Self::CpuBuffer { width, height, .. } | Self::GpuTexture { width, height, .. } => {
                [*width, *height]
            }
        }
    }

    pub fn as_cpu_rgba(&self) -> Option<(&[u8], u32, u32)> {
        match self {
            Self::CpuBuffer {
                data,
                width,
                height,
                layout: PixelLayout::Rgba8Unorm,
                ..
            } => Some((data.as_slice(), *width, *height)),
            _ => None,
        }
    }
}

/// 帧时序、场景重置与辅助硬件纹理元数据。
#[derive(Clone, Debug)]
pub struct FrameMeta {
    pub frame_seq: u64,
    pub reset_epoch: u64,
    pub pts_ns: u64,
    pub nominal_fps: f32,
    pub speed_multiplier: u32,
    pub content_class: ContentClass,
    pub aspect_ratio: f32,
    pub crop_px: u32,
    pub aux_depth: Option<u64>,
    pub aux_motion_vectors: Option<u64>,
    /// Number of host-side duplicate ticks collapsed before this keyframe arrived.
    pub host_dup_frames: u32,
}

impl Default for FrameMeta {
    fn default() -> Self {
        Self {
            frame_seq: 0,
            reset_epoch: 0,
            pts_ns: 0,
            nominal_fps: 60.0,
            speed_multiplier: 1,
            content_class: ContentClass::Pixel2D,
            aspect_ratio: 0.0,
            crop_px: 0,
            aux_depth: None,
            aux_motion_vectors: None,
            host_dup_frames: 0,
        }
    }
}

/// 增强阶段可选后置复古显示滤镜（Stage 3：在 GPU 输出前直接合成，消除大尺寸 CPU 克隆与遍历）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetroFilterSpec {
    pub time: crate::graphics::temporal::DisplayParams,
    pub effect: u32,
    pub strength: u32,
    pub vis_width: u32,
    pub vis_height: u32,
}

/// 跨平台原生纹理生命周期守护：允许后台释放环槽时仍安全保活正在排队呈现的 `IOSurface` 等系统资源。
pub struct NativeSurfaceLease {
    raw_ptr: usize,
    release_fn: unsafe extern "C" fn(usize),
}

unsafe impl Send for NativeSurfaceLease {}
unsafe impl Sync for NativeSurfaceLease {}

impl std::fmt::Debug for NativeSurfaceLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeSurfaceLease")
            .field("raw_ptr", &self.raw_ptr)
            .finish()
    }
}

impl NativeSurfaceLease {
    /// # Safety
    /// 调用方必须保证 `raw_ptr` 已被持有一次额外引用计数，且 `release_fn(raw_ptr)` 可在任意线程安全释放该引用。
    pub unsafe fn new(raw_ptr: usize, release_fn: unsafe extern "C" fn(usize)) -> Self {
        Self {
            raw_ptr,
            release_fn,
        }
    }

    pub fn raw_ptr(&self) -> usize {
        self.raw_ptr
    }
}

impl Drop for NativeSurfaceLease {
    fn drop(&mut self) {
        if self.raw_ptr != 0 {
            unsafe { (self.release_fn)(self.raw_ptr) };
        }
    }
}

/// 增强输出目标（支持回读 RGBA 缓冲或平台原生零拷贝纹理槽）。
#[derive(Debug)]
pub struct FrameTarget {
    pub width: u32,
    pub height: u32,
    pub layout: PixelLayout,
    pub rgba_out: Vec<u8>,
    pub native_handle: Option<NativeTextureHandle>,
    pub native_lease: Option<Arc<NativeSurfaceLease>>,
    pub prefer_native: bool,
    pub retro: RetroFilterSpec,
    pub retro_applied_on_gpu: bool,
}

impl FrameTarget {
    pub fn new_rgba(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            layout: PixelLayout::Rgba8Unorm,
            rgba_out: Vec::new(),
            native_handle: None,
            native_lease: None,
            prefer_native: false,
            retro: RetroFilterSpec::default(),
            retro_applied_on_gpu: false,
        }
    }

    pub fn new_native(width: u32, height: u32, retro: RetroFilterSpec) -> Self {
        Self {
            width,
            height,
            layout: PixelLayout::Rgba8Unorm,
            rgba_out: Vec::new(),
            native_handle: None,
            native_lease: None,
            prefer_native: true,
            retro,
            retro_applied_on_gpu: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuperResInputSpec {
    pub input_width: u32,
    pub input_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub quality: SuperResQuality,
    pub content_class: ContentClass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInterpInputSpec {
    pub width: u32,
    pub height: u32,
    pub content_class: ContentClass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformWindowBinding {
    pub raw_window_handle: usize,
    pub raw_layer_handle: usize,
    pub width: u32,
    pub height: u32,
}

/// 单次 Pass 耗时与执行路径诊断。
#[derive(Clone, Copy, Debug, Default)]
pub struct PassMetrics {
    pub pass_us: u64,
    pub used_zero_copy: bool,
    pub used_gpu: bool,
}
