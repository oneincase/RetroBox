//! Vulkan 一帧图像的生命周期（计划 §5.3，阶段 3）。
//!
//! 每个 in-flight slot 保存：command pool / command buffer / fence /
//! staging buffer + memory。核心通过 `set_image` 交来 `retro_vulkan_image`
//! （VkImageView + VkImage + image_layout + VkImageViewCreateInfo），
//! 这里对它做 layout transition → `vkCmdCopyImageToBuffer` → fence 等待 →
//! 读回 CPU RGBA。
//!
//! 布局转换的语义（libretro_vulkan.h）：核心在 `set_image` 后不会再碰 image，
//! 直到下次 `wait_sync_index` 返回；前端可以自由对其进行 layout transition。

use ash::vk;

/// 一个 in-flight 帧槽位的设备资源。
pub struct FrameSlot {
    pub command_pool: vk::CommandPool,
    pub command_buffer: vk::CommandBuffer,
    pub fence: vk::Fence,
    pub staging_buffer: vk::Buffer,
    pub staging_memory: vk::DeviceMemory,
    pub staging_size: vk::DeviceSize,
    /// 上一帧提交时用的宽度/高度（诊断）。
    pub width: u32,
    pub height: u32,
    pub in_flight: bool,
}

/// 读回结果：尺寸 + RGBA 字节。
#[derive(Debug, Clone)]
pub struct ReadbackFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 把常见 VkFormat 转成 (每像素字节, 是否 BGRA 通道顺序) 的简单分类。
/// 第一版只支持 PPSSPP 用的 `VK_FORMAT_B8G8R8A8_UNORM` / `R8G8B8A8_UNORM`。
pub fn format_layout(format: vk::Format) -> Option<(u8, bool)> {
    match format {
        vk::Format::B8G8R8A8_UNORM => Some((4, true)),
        vk::Format::R8G8B8A8_UNORM => Some((4, false)),
        vk::Format::B8G8R8A8_SRGB => Some((4, true)),
        vk::Format::R8G8B8A8_SRGB => Some((4, false)),
        _ => None,
    }
}

/// 把 BGRA 排布转为 RGBA 缓冲（原地交换 R/B）。
pub fn bgra_to_rgba_in_place(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        chunk.swap(0, 2);
        // PPSSPP 的 swapchain alpha 通常是 0（只在部分画面有值）。显示层用
        // RGBA8888 直接交给 Slint，alpha=0 会变成全透明；统一按不透明处理。
        chunk[3] = 255;
    }
}

/// 已经是 RGBA 的路径也强制 alpha = 255。
pub fn force_opaque(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        chunk[3] = 255;
    }
}

pub struct FrameReader {
    pub slots: Vec<FrameSlot>,
}

impl FrameReader {
    pub fn new(slot_count: usize) -> Self {
        Self {
            slots: Vec::with_capacity(slot_count),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_layout_accepts_ppsspp_bgra_and_rgba() {
        assert_eq!(format_layout(vk::Format::B8G8R8A8_UNORM), Some((4, true)));
        assert_eq!(format_layout(vk::Format::R8G8B8A8_UNORM), Some((4, false)));
        assert_eq!(format_layout(vk::Format::B8G8R8A8_SRGB), Some((4, true)));
        assert_eq!(format_layout(vk::Format::R8G8B8A8_SRGB), Some((4, false)));
        assert_eq!(format_layout(vk::Format::R16G16B16A16_SFLOAT), None);
        assert_eq!(format_layout(vk::Format::UNDEFINED), None);
    }

    #[test]
    fn bgra_to_rgba_swaps_channels_and_makes_opaque() {
        let mut pixels = vec![0x11, 0x22, 0x33, 0x00, 0xAA, 0xBB, 0xCC, 0x7F];
        bgra_to_rgba_in_place(&mut pixels);
        assert_eq!(&pixels[..4], &[0x33, 0x22, 0x11, 255]);
        assert_eq!(&pixels[4..], &[0xCC, 0xBB, 0xAA, 255]);
    }

    #[test]
    fn force_opaque_sets_alpha_only() {
        let mut pixels = vec![1, 2, 3, 0, 4, 5, 6, 0];
        force_opaque(&mut pixels);
        assert_eq!(pixels, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn frame_reader_allocates_requested_slots() {
        let r = FrameReader::new(4);
        assert_eq!(r.slots.capacity(), 4);
    }
}
