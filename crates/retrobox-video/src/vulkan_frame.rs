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
    /// 持久映射的 host-visible staging 指针（避免每帧重复 vkMapMemory/vkUnmapMemory）。
    pub mapped_ptr: *mut u8,
    /// Staging buffer lacks `HOST_COHERENT_BIT` and must invalidate CPU caches before reads.
    pub staging_needs_invalidate: bool,
    /// 上一帧提交时用的宽度/高度/格式（供 1 帧流水线异步回读复用）。
    pub width: u32,
    pub height: u32,
    pub format: vk::Format,
    pub in_flight: bool,
    pub has_data: bool,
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

/// 单遍流式拷贝 BGRA8 → 不透明 RGBA8（32-bit 字位操作利于 LLVM SIMD 向量化，避免先拷贝再原地二次遍历）。
pub fn copy_bgra_to_rgba_opaque(src: &[u8], dst: &mut [u8]) {
    let n = src.len().min(dst.len()) & !3;
    for (s, d) in src[..n].chunks_exact(4).zip(dst[..n].chunks_exact_mut(4)) {
        let px = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
        let out = (px & 0x0000_FF00)
            | ((px & 0x00FF_0000) >> 16)
            | ((px & 0x0000_00FF) << 16)
            | 0xFF00_0000;
        d.copy_from_slice(&out.to_le_bytes());
    }
}

/// 单遍流式拷贝 RGBA8 → 不透明 RGBA8（alpha 强制 255；双像素 64-bit 打包便于 ARM64/NEON 与 x64 SIMD 向量化）。
pub fn copy_rgba_opaque(src: &[u8], dst: &mut [u8]) {
    let n = src.len().min(dst.len()) & !3;
    let pairs = n & !7;
    for (s, d) in src[..pairs].chunks_exact(8).zip(dst[..pairs].chunks_exact_mut(8)) {
        let px = u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
            | 0xFF00_0000_FF00_0000;
        d.copy_from_slice(&px.to_le_bytes());
    }
    if pairs < n {
        let px = u32::from_le_bytes([src[pairs], src[pairs + 1], src[pairs + 2], src[pairs + 3]])
            | 0xFF00_0000;
        dst[pairs..pairs + 4].copy_from_slice(&px.to_le_bytes());
    }
}

/// 单遍流式拷贝 `VK_FORMAT_A2B10G10R10_UNORM_PACK32` → 不透明 RGBA8（Dolphin GC Vulkan 路径）。
pub fn copy_a2b10g10r10_to_rgba_opaque(src: &[u8], dst: &mut [u8]) {
    let n = src.len().min(dst.len()) & !3;
    for (s, d) in src[..n].chunks_exact(4).zip(dst[..n].chunks_exact_mut(4)) {
        // 小端打包的 R/G/B 高八位分别从 bit 2、12、22 开始。
        // 直接拼相邻字节，便于编译器按 8 位通道向量化。
        let r = (s[0] >> 2) | (s[1] << 6);
        let g = (s[1] >> 4) | (s[2] << 4);
        let b = (s[2] >> 6) | (s[3] << 2);
        d.copy_from_slice(&[r, g, b, 255]);
    }
}

/// 把 BGRA 排布转为 RGBA 缓冲（原地交换 R/B）。
pub fn bgra_to_rgba_in_place(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        let px = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        // PPSSPP 的 swapchain alpha 通常是 0（只在部分画面有值）。显示层用
        // RGBA8888 直接交给 Slint，alpha=0 会变成全透明；统一按不透明处理。
        let out = (px & 0x0000_FF00)
            | ((px & 0x00FF_0000) >> 16)
            | ((px & 0x0000_00FF) << 16)
            | 0xFF00_0000;
        chunk.copy_from_slice(&out.to_le_bytes());
    }
}

/// Dolphin 的 Vulkan 交换链用 `VK_FORMAT_A2B10G10R10_UNORM_PACK32`（32 位字：
/// 低 10 位 R、10-19 G、20-29 B、30-31 A）。转成 RGBA8（10→8 位右移 2，alpha 强制 255）。
pub fn a2b10g10r10_to_rgba_in_place(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        let v = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let r = (v >> 2) & 0xFF;
        let g = (v >> 12) & 0xFF;
        let b = (v >> 22) & 0xFF;
        let out = r | (g << 8) | (b << 16) | 0xFF00_0000;
        chunk.copy_from_slice(&out.to_le_bytes());
    }
}

/// 已经是 RGBA 的路径也强制 alpha = 255。
pub fn force_opaque(pixels: &mut [u8]) {
    for chunk in pixels.chunks_exact_mut(4) {
        let px = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) | 0xFF00_0000;
        chunk.copy_from_slice(&px.to_le_bytes());
    }
}

pub struct FrameReader {
    pub slots: Vec<FrameSlot>,
    /// 最近一次提交复制的槽位索引，供下一帧走 1 帧异步流水线回读。
    pub last_slot: Option<usize>,
}

impl FrameReader {
    pub fn new(slot_count: usize) -> Self {
        Self {
            slots: Vec::with_capacity(slot_count),
            last_slot: None,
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
    fn a2b10g10r10_converts_to_rgba8() {
        // R=0x3ff, G=0x200, B=0x000, A=0x3
        let v: u32 = 0x3ff | (0x200 << 10) | (0x000 << 20) | (0x3 << 30);
        let mut px = v.to_le_bytes().to_vec();
        a2b10g10r10_to_rgba_in_place(&mut px);
        assert_eq!(px, vec![0xff, 0x80, 0x00, 0xff]);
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
    fn single_pass_copy_kernels_match_in_place_converters() {
        let src_bgra = vec![0x11, 0x22, 0x33, 0x00, 0xAA, 0xBB, 0xCC, 0x7F];
        let mut dst = vec![0u8; src_bgra.len()];
        copy_bgra_to_rgba_opaque(&src_bgra, &mut dst);
        let mut expected = src_bgra.clone();
        bgra_to_rgba_in_place(&mut expected);
        assert_eq!(dst, expected);

        let src_rgba = vec![1, 2, 3, 0, 4, 5, 6, 12];
        copy_rgba_opaque(&src_rgba, &mut dst);
        let mut expected_rgba = src_rgba.clone();
        force_opaque(&mut expected_rgba);
        assert_eq!(dst, expected_rgba);

        let p0: u32 = 0x3ff | (0x200 << 10) | (0x100 << 20) | (0x2 << 30);
        let p1: u32 = 0x040 | (0x180 << 10) | (0x3c0 << 20) | (0x0 << 30);
        let mut src_10 = Vec::new();
        src_10.extend_from_slice(&p0.to_le_bytes());
        src_10.extend_from_slice(&p1.to_le_bytes());
        copy_a2b10g10r10_to_rgba_opaque(&src_10, &mut dst);
        let mut expected_10 = src_10.clone();
        a2b10g10r10_to_rgba_in_place(&mut expected_10);
        assert_eq!(dst, expected_10);
    }

    #[test]
    fn packed_10bit_copy_matches_reference_with_unaligned_tail() {
        let mut src = vec![0];
        for v in 0..1024u32 {
            for shift in [0, 10, 20] {
                src.extend_from_slice(&((v << shift) | ((v & 3) << 30)).to_le_bytes());
            }
        }
        src.extend_from_slice(&[0xff; 7]);
        let mut expected = src[1..].to_vec();
        a2b10g10r10_to_rgba_in_place(&mut expected);
        let mut dst = vec![0xff; src.len() + 1];
        copy_a2b10g10r10_to_rgba_opaque(&src[1..], &mut dst[1..]);
        assert_eq!(&dst[1..src.len()], expected);
        assert_eq!((dst[0], dst[src.len()]), (255, 255));
    }

    #[test]
    fn frame_reader_allocates_requested_slots() {
        let r = FrameReader::new(4);
        assert_eq!(r.slots.capacity(), 4);
    }
}
