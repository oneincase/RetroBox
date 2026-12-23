//! 通用 CPU 画质增强基线（与 WGSL 语义一致，用于无 GPU 硬件/CI 回归与自动兜底）。

use super::super::options::{ContentClass, SuperResMode};

#[inline]
fn fetch(data: &[u8], w: usize, h: usize, x: i32, y: i32) -> [f32; 3] {
    let qx = x.clamp(0, w as i32 - 1) as usize;
    let qy = y.clamp(0, h as i32 - 1) as usize;
    let idx = (qy * w + qx) * 4;
    [
        data[idx] as f32 / 255.0,
        data[idx + 1] as f32 / 255.0,
        data[idx + 2] as f32 / 255.0,
    ]
}

#[inline]
fn fetch_clamped_y(data: &[u8], w: usize, min_y: i32, max_y: i32, x: i32, y: i32) -> [f32; 3] {
    let qx = x.clamp(0, w as i32 - 1) as usize;
    let qy = y.clamp(min_y, max_y) as usize;
    let idx = (qy * w + qx) * 4;
    [
        data[idx] as f32 / 255.0,
        data[idx + 1] as f32 / 255.0,
        data[idx + 2] as f32 / 255.0,
    ]
}

#[inline]
fn luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub fn upscale_cpu(
    src: &[u8],
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    mode: SuperResMode,
    sharpness: u32,
) -> Option<Vec<u8>> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() != sw as usize * sh as usize * 4 {
        return None;
    }
    let (sw_u, sh_u, dw_u, dh_u) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let sharp = sharpness.min(100) as f32 * 0.01;
    let mut out = vec![0u8; dw_u * dh_u * 4];

    for dy in 0..dh_u {
        let vy = (dy as f32 + 0.5) * sh as f32 / dh as f32;
        for dx in 0..dw_u {
            let vx = (dx as f32 + 0.5) * sw as f32 / dw as f32;
            let mut c = match mode {
                SuperResMode::PixelArt => {
                    let ix = vx.floor() as i32;
                    let iy = vy.floor() as i32;
                    let fx = vx - vx.floor();
                    let fy = vy - vy.floor();
                    let center = fetch(src, sw_u, sh_u, ix, iy);
                    let n = fetch(src, sw_u, sh_u, ix, iy - 1);
                    let s = fetch(src, sw_u, sh_u, ix, iy + 1);
                    let w = fetch(src, sw_u, sh_u, ix - 1, iy);
                    let e = fetch(src, sw_u, sh_u, ix + 1, iy);
                    let (lc, ln, ls, lw, le) = (luma(center), luma(n), luma(s), luma(w), luma(e));
                    let eps = 0.06;
                    if fx < 0.5
                        && fy < 0.5
                        && (ln - lw).abs() < eps
                        && (ln - lc).abs() > 0.10
                        && (ls - le).abs() > 0.08
                    {
                        lerp3(center, lerp3(n, w, 0.5), ((1.0 - (fx + fy)) * 0.5).clamp(0.0, 0.5))
                    } else if fx >= 0.5
                        && fy < 0.5
                        && (ln - le).abs() < eps
                        && (ln - lc).abs() > 0.10
                        && (ls - lw).abs() > 0.08
                    {
                        lerp3(
                            center,
                            lerp3(n, e, 0.5),
                            (((fx - 0.5) + (0.5 - fy)) * 0.5).clamp(0.0, 0.5),
                        )
                    } else if fx < 0.5
                        && fy >= 0.5
                        && (ls - lw).abs() < eps
                        && (ls - lc).abs() > 0.10
                        && (ln - le).abs() > 0.08
                    {
                        lerp3(
                            center,
                            lerp3(s, w, 0.5),
                            (((0.5 - fx) + (fy - 0.5)) * 0.5).clamp(0.0, 0.5),
                        )
                    } else if fx >= 0.5
                        && fy >= 0.5
                        && (ls - le).abs() < eps
                        && (ls - lc).abs() > 0.10
                        && (ln - lw).abs() > 0.08
                    {
                        lerp3(
                            center,
                            lerp3(s, e, 0.5),
                            (((fx - 0.5) + (fy - 0.5)) * 0.5).clamp(0.0, 0.5),
                        )
                    } else {
                        center
                    }
                }
                _ => {
                    let bx = (vx - 0.5).floor() as i32;
                    let by = (vy - 0.5).floor() as i32;
                    let fx = (vx - 0.5) - (vx - 0.5).floor();
                    let fy = (vy - 0.5) - (vy - 0.5).floor();
                    let c00 = fetch(src, sw_u, sh_u, bx, by);
                    let c10 = fetch(src, sw_u, sh_u, bx + 1, by);
                    let c01 = fetch(src, sw_u, sh_u, bx, by + 1);
                    let c11 = fetch(src, sw_u, sh_u, bx + 1, by + 1);
                    lerp3(lerp3(c00, c10, fx), lerp3(c01, c11, fx), fy)
                }
            };

            if sharp > 0.001 && mode != SuperResMode::Off {
                let ix = vx.floor() as i32;
                let iy = vy.floor() as i32;
                let n = fetch(src, sw_u, sh_u, ix, iy - 1);
                let s = fetch(src, sw_u, sh_u, ix, iy + 1);
                let w = fetch(src, sw_u, sh_u, ix - 1, iy);
                let e = fetch(src, sw_u, sh_u, ix + 1, iy);
                let gain = if mode == SuperResMode::PixelArt {
                    sharp * 0.42
                } else {
                    sharp * 0.85
                };
                for k in 0..3 {
                    let mn = c[k].min(n[k]).min(s[k]).min(w[k]).min(e[k]);
                    let mx = c[k].max(n[k]).max(s[k]).max(w[k]).max(e[k]);
                    let blur = (n[k] + s[k] + w[k] + e[k]) * 0.25;
                    c[k] = (c[k] + (c[k] - blur) * gain).clamp(mn, mx);
                }
            }

            let dst = (dy * dw_u + dx) * 4;
            out[dst] = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 1] = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 2] = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 3] = 255;
        }
    }
    Some(out)
}

pub fn interpolate_cpu(
    prev: &[u8],
    curr: &[u8],
    w: u32,
    h: u32,
    alpha: f32,
    content_class: ContentClass,
) -> Option<Vec<u8>> {
    let len = w as usize * h as usize * 4;
    if w == 0 || h == 0 || prev.len() != len || curr.len() != len {
        return None;
    }
    let (wu, hu) = (w as usize, h as usize);
    let split_y = match content_class {
        ContentClass::DualScreen { split_y_px, .. } => split_y_px,
        _ => 0,
    };
    let step = if w > 640 { 2i32 } else { 1i32 };
    let mut out = vec![0u8; len];

    for y in 0..hu {
        let min_y = if split_y > 0 && y as u32 >= split_y {
            split_y as i32
        } else {
            0
        };
        let max_y = if split_y > 0 && (y as u32) < split_y {
            split_y as i32 - 1
        } else {
            hu as i32 - 1
        };

        for x in 0..wu {
            let (ix, iy) = (x as i32, y as i32);
            let mut zero_sad = 0.0f32;
            for sy in -1..=1 {
                for sx in -1..=1 {
                    let a = fetch_clamped_y(prev, wu, min_y, max_y, ix + sx, iy + sy);
                    let b = fetch_clamped_y(curr, wu, min_y, max_y, ix + sx, iy + sy);
                    zero_sad += (luma(a) - luma(b)).abs();
                }
            }

            let mut best_v = [0i32, 0i32];
            let mut best_sad = zero_sad;
            if zero_sad > 0.04 {
                for vy in -4..=4 {
                    for vx in -4..=4 {
                        if vx == 0 && vy == 0 {
                            continue;
                        }
                        let dvx = vx * step;
                        let dvy = vy * step;
                        let mut sad = 0.008 * ((vx.abs() + vy.abs()) as f32);
                        for sy in -1..=1 {
                            for sx in -1..=1 {
                                let ox0 = (dvx as f32 * alpha).round() as i32;
                                let oy0 = (dvy as f32 * alpha).round() as i32;
                                let ox1 = (dvx as f32 * (1.0 - alpha)).round() as i32;
                                let oy1 = (dvy as f32 * (1.0 - alpha)).round() as i32;
                                let a = fetch_clamped_y(
                                    prev,
                                    wu,
                                    min_y,
                                    max_y,
                                    ix + sx - ox0,
                                    iy + sy - oy0,
                                );
                                let b = fetch_clamped_y(
                                    curr,
                                    wu,
                                    min_y,
                                    max_y,
                                    ix + sx + ox1,
                                    iy + sy + oy1,
                                );
                                sad += (luma(a) - luma(b)).abs();
                            }
                        }
                        if sad < best_sad {
                            best_sad = sad;
                            best_v = [dvx, dvy];
                        }
                    }
                }
            }

            let p0 = fetch_clamped_y(
                prev,
                wu,
                min_y,
                max_y,
                ix - (best_v[0] as f32 * alpha).round() as i32,
                iy - (best_v[1] as f32 * alpha).round() as i32,
            );
            let p1 = fetch_clamped_y(
                curr,
                wu,
                min_y,
                max_y,
                ix + (best_v[0] as f32 * (1.0 - alpha)).round() as i32,
                iy + (best_v[1] as f32 * (1.0 - alpha)).round() as i32,
            );
            let warped = lerp3(p0, p1, alpha);
            let fallback = lerp3(
                fetch_clamped_y(prev, wu, min_y, max_y, ix, iy),
                fetch_clamped_y(curr, wu, min_y, max_y, ix, iy),
                alpha,
            );
            let t = ((best_sad / 9.0 - 0.35) / (1.45 - 0.35)).clamp(0.0, 1.0);
            let conf = 1.0 - t * t * (3.0 - 2.0 * t);
            let c = lerp3(fallback, warped, conf);

            let dst = (y * wu + x) * 4;
            out[dst] = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 1] = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 2] = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            out[dst + 3] = 255;
        }
    }
    Some(out)
}
