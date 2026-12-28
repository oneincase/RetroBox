//! 无第三方依赖的紧凑 ISO 18004 字节模式 QR（纠错等级 L，Version 1..12）生成 Slint RGBA 像素缓冲。

pub use retrobox_netplay::qr::encode_qr_matrix;

/// 生成带 2 模块白边的 `slint::Image`（`ImageRendering::Pixelated` 下清晰锐利）。
pub fn render_qr_slint_image(text: &str) -> Option<slint::Image> {
    let (size, grid) = encode_qr_matrix(text)?;
    let quiet = 2usize;
    let total = size + quiet * 2;
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(total as u32, total as u32);
    let dst = buf.make_mut_slice();
    dst.fill(slint::Rgba8Pixel::new(248, 250, 252, 255));
    for y in 0..size {
        for x in 0..size {
            if grid[y * size + x] {
                dst[(y + quiet) * total + (x + quiet)] = slint::Rgba8Pixel::new(10, 14, 24, 255);
            }
        }
    }
    Some(slint::Image::from_rgba8(buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_invite_sized_payload_to_deterministic_valid_qr_grid() {
        let invite = format!("rbnp1:{}", "a".repeat(170));
        let (size, grid) = encode_qr_matrix(&invite).expect("rbnp1 ipv4 invite fits in QR V8");
        assert!(size >= 45 && size <= 65);
        assert_eq!(grid.len(), size * size);
        // Check top-left finder outer corners and center
        assert!(grid[0]);
        assert!(grid[6]);
        assert!(grid[3 * size + 3]);
        assert!(!grid[size + 1]);
        // Dark module above bottom-left format strip
        assert!(grid[(size - 8) * size + 8]);

        let img = render_qr_slint_image(&invite).expect("slint qr image builds");
        assert_eq!(img.size().width as usize, size + 4);
    }
}
