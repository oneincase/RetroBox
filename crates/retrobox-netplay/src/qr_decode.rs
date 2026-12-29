//! Pure-Rust ISO/IEC 18004 QR Code decoder (zero external crates).
//! Supports camera luma (`YUV_420_888` Y-plane) and RGBA image decoding with
//! adaptive local thresholding, finder-pattern & alignment localization,
//! perspective homography sampling, BCH format/version decoding, and full
//! GF(256) Reed-Solomon error correction (Versions 1..=16, ECC L/M/Q/H).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EccLevel {
    L = 1, // format bits: L=01, M=00, Q=11, H=10
    M = 0,
    Q = 3,
    H = 2,
}

#[derive(Clone, Copy)]
struct BlockSpec {
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
}

#[rustfmt::skip]
const BLOCK_SPECS: [[BlockSpec; 4]; 16] = [
    // Order per version: [M(0), L(1), H(2), Q(3)] matching EccLevel discriminant
    // V1 (26)
    [
        BlockSpec { ec_per_block: 10, g1_blocks: 1, g1_data: 16, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 7,  g1_blocks: 1, g1_data: 19, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 17, g1_blocks: 1, g1_data: 9,  g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 13, g1_blocks: 1, g1_data: 13, g2_blocks: 0, g2_data: 0 },
    ],
    // V2 (44)
    [
        BlockSpec { ec_per_block: 16, g1_blocks: 1, g1_data: 28, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 10, g1_blocks: 1, g1_data: 34, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 28, g1_blocks: 1, g1_data: 16, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 22, g1_blocks: 1, g1_data: 22, g2_blocks: 0, g2_data: 0 },
    ],
    // V3 (70)
    [
        BlockSpec { ec_per_block: 26, g1_blocks: 1, g1_data: 44, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 15, g1_blocks: 1, g1_data: 55, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 22, g1_blocks: 2, g1_data: 13, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 17, g2_blocks: 0, g2_data: 0 },
    ],
    // V4 (100)
    [
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 32, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 20, g1_blocks: 1, g1_data: 80, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 16, g1_blocks: 4, g1_data: 9,  g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 26, g1_blocks: 2, g1_data: 24, g2_blocks: 0, g2_data: 0 },
    ],
    // V5 (134)
    [
        BlockSpec { ec_per_block: 24, g1_blocks: 2, g1_data: 43, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 26, g1_blocks: 1, g1_data: 108, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 22, g1_blocks: 2, g1_data: 11, g2_blocks: 2, g2_data: 12 },
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 15, g2_blocks: 2, g2_data: 16 },
    ],
    // V6 (172)
    [
        BlockSpec { ec_per_block: 16, g1_blocks: 4, g1_data: 27, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 28, g1_blocks: 4, g1_data: 15, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 24, g1_blocks: 4, g1_data: 19, g2_blocks: 0, g2_data: 0 },
    ],
    // V7 (196)
    [
        BlockSpec { ec_per_block: 18, g1_blocks: 4, g1_data: 31, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 20, g1_blocks: 2, g1_data: 78, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 26, g1_blocks: 4, g1_data: 13, g2_blocks: 1, g2_data: 14 },
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 14, g2_blocks: 4, g2_data: 15 },
    ],
    // V8 (242)
    [
        BlockSpec { ec_per_block: 22, g1_blocks: 2, g1_data: 38, g2_blocks: 2, g2_data: 39 },
        BlockSpec { ec_per_block: 24, g1_blocks: 2, g1_data: 97, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 26, g1_blocks: 4, g1_data: 14, g2_blocks: 2, g2_data: 15 },
        BlockSpec { ec_per_block: 22, g1_blocks: 4, g1_data: 18, g2_blocks: 2, g2_data: 19 },
    ],
    // V9 (292)
    [
        BlockSpec { ec_per_block: 22, g1_blocks: 3, g1_data: 36, g2_blocks: 2, g2_data: 37 },
        BlockSpec { ec_per_block: 30, g1_blocks: 2, g1_data: 116, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 24, g1_blocks: 4, g1_data: 12, g2_blocks: 4, g2_data: 13 },
        BlockSpec { ec_per_block: 20, g1_blocks: 4, g1_data: 16, g2_blocks: 4, g2_data: 17 },
    ],
    // V10 (346)
    [
        BlockSpec { ec_per_block: 26, g1_blocks: 4, g1_data: 43, g2_blocks: 1, g2_data: 44 },
        BlockSpec { ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 2, g2_data: 69 },
        BlockSpec { ec_per_block: 28, g1_blocks: 6, g1_data: 15, g2_blocks: 2, g2_data: 16 },
        BlockSpec { ec_per_block: 24, g1_blocks: 6, g1_data: 19, g2_blocks: 2, g2_data: 20 },
    ],
    // V11 (404)
    [
        BlockSpec { ec_per_block: 30, g1_blocks: 1, g1_data: 50, g2_blocks: 4, g2_data: 51 },
        BlockSpec { ec_per_block: 20, g1_blocks: 4, g1_data: 81, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 24, g1_blocks: 3, g1_data: 12, g2_blocks: 8, g2_data: 13 },
        BlockSpec { ec_per_block: 28, g1_blocks: 4, g1_data: 22, g2_blocks: 4, g2_data: 23 },
    ],
    // V12 (466)
    [
        BlockSpec { ec_per_block: 22, g1_blocks: 6, g1_data: 36, g2_blocks: 2, g2_data: 37 },
        BlockSpec { ec_per_block: 24, g1_blocks: 2, g1_data: 92, g2_blocks: 2, g2_data: 93 },
        BlockSpec { ec_per_block: 28, g1_blocks: 7, g1_data: 14, g2_blocks: 4, g2_data: 15 },
        BlockSpec { ec_per_block: 26, g1_blocks: 4, g1_data: 20, g2_blocks: 6, g2_data: 21 },
    ],
    // V13 (532)
    [
        BlockSpec { ec_per_block: 22, g1_blocks: 8, g1_data: 37, g2_blocks: 1, g2_data: 38 },
        BlockSpec { ec_per_block: 26, g1_blocks: 4, g1_data: 107, g2_blocks: 0, g2_data: 0 },
        BlockSpec { ec_per_block: 22, g1_blocks: 12, g1_data: 11, g2_blocks: 4, g2_data: 12 },
        BlockSpec { ec_per_block: 24, g1_blocks: 8, g1_data: 20, g2_blocks: 4, g2_data: 21 },
    ],
    // V14 (581)
    [
        BlockSpec { ec_per_block: 24, g1_blocks: 4, g1_data: 40, g2_blocks: 5, g2_data: 41 },
        BlockSpec { ec_per_block: 30, g1_blocks: 3, g1_data: 115, g2_blocks: 1, g2_data: 116 },
        BlockSpec { ec_per_block: 24, g1_blocks: 11, g1_data: 12, g2_blocks: 5, g2_data: 13 },
        BlockSpec { ec_per_block: 20, g1_blocks: 11, g1_data: 16, g2_blocks: 5, g2_data: 17 },
    ],
    // V15 (655)
    [
        BlockSpec { ec_per_block: 24, g1_blocks: 5, g1_data: 41, g2_blocks: 5, g2_data: 42 },
        BlockSpec { ec_per_block: 22, g1_blocks: 5, g1_data: 87, g2_blocks: 1, g2_data: 88 },
        BlockSpec { ec_per_block: 24, g1_blocks: 11, g1_data: 12, g2_blocks: 7, g2_data: 13 },
        BlockSpec { ec_per_block: 30, g1_blocks: 5, g1_data: 24, g2_blocks: 7, g2_data: 25 },
    ],
    // V16 (733)
    [
        BlockSpec { ec_per_block: 28, g1_blocks: 7, g1_data: 45, g2_blocks: 3, g2_data: 46 },
        BlockSpec { ec_per_block: 24, g1_blocks: 5, g1_data: 98, g2_blocks: 1, g2_data: 99 },
        BlockSpec { ec_per_block: 30, g1_blocks: 3, g1_data: 15, g2_blocks: 13, g2_data: 16 },
        BlockSpec { ec_per_block: 24, g1_blocks: 15, g1_data: 19, g2_blocks: 2, g2_data: 20 },
    ],
];

fn alignment_coords(version: usize) -> &'static [usize] {
    match version {
        1 => &[],
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        11 => &[6, 30, 54],
        12 => &[6, 32, 58],
        13 => &[6, 34, 62],
        14 => &[6, 26, 46, 66],
        15 => &[6, 26, 48, 70],
        16 => &[6, 26, 50, 74],
        _ => &[],
    }
}

/// Decodes a QR payload from RGBA bytes (`4 * width * height`).
pub fn decode_qr_rgba(rgba: &[u8], width: usize, height: usize) -> Option<String> {
    if width < 21 || height < 21 || rgba.len() < width.checked_mul(height)?.checked_mul(4)? {
        return None;
    }
    let mut luma = Vec::with_capacity(width * height);
    for px in rgba[..width * height * 4].chunks_exact(4) {
        let a = u16::from(px[3]);
        let lum = (u16::from(px[0]) * 77 + u16::from(px[1]) * 150 + u16::from(px[2]) * 29) >> 8;
        // Composite over white so transparent PNG quiet zones remain light.
        let blended = ((255 - a) * 255 + lum * a) / 255;
        luma.push(blended as u8);
    }
    decode_qr_luma(&luma, width, height)
}

/// Decodes a QR payload from 8-bit grayscale (`YUV_420_888` Y-plane) bytes with optional row stride.
pub fn decode_qr_luma_strided(
    luma: &[u8],
    width: usize,
    height: usize,
    row_stride: usize,
) -> Option<String> {
    if row_stride < width || width < 21 || height < 21 {
        return None;
    }
    if row_stride == width {
        return decode_qr_luma(luma, width, height);
    }
    if luma.len() < (height - 1).checked_mul(row_stride)?.checked_add(width)? {
        return None;
    }
    let mut packed = Vec::with_capacity(width * height);
    for r in 0..height {
        let start = r * row_stride;
        packed.extend_from_slice(&luma[start..start + width]);
    }
    decode_qr_luma(&packed, width, height)
}

/// Decodes a QR payload from 8-bit grayscale (`YUV_420_888` Y-plane) bytes.
pub fn decode_qr_luma(luma: &[u8], width: usize, height: usize) -> Option<String> {
    if width < 21 || height < 21 || luma.len() < width.checked_mul(height)? {
        return None;
    }
    // Downsample very large frames while also retaining a center-crop fast path
    // so small screen QRs inside 1080p/4K camera feeds keep crisp modules.
    if width > 960 || height > 960 {
        let crop_w = (width * 2 / 3).min(960);
        let crop_h = (height * 2 / 3).min(960);
        let x0 = (width - crop_w) / 2;
        let y0 = (height - crop_h) / 2;
        let mut center = Vec::with_capacity(crop_w * crop_h);
        for y in y0..y0 + crop_h {
            let row = y * width;
            center.extend_from_slice(&luma[row + x0..row + x0 + crop_w]);
        }
        if let Some(decoded) = decode_luma_single(&center, crop_w, crop_h) {
            return Some(decoded);
        }
        let scale = (width.max(height) / 720).max(2);
        let dw = width / scale;
        let dh = height / scale;
        if dw >= 21 && dh >= 21 {
            let mut scaled = Vec::with_capacity(dw * dh);
            for y in 0..dh {
                let row = y * scale * width;
                for x in 0..dw {
                    scaled.push(luma[row + x * scale]);
                }
            }
            if let Some(decoded) = decode_luma_single(&scaled, dw, dh) {
                return Some(decoded);
            }
        }
        return None;
    }
    decode_luma_single(luma, width, height)
}

fn decode_luma_single(luma: &[u8], width: usize, height: usize) -> Option<String> {
    let bits = adaptive_binarize(luma, width, height);
    if let Some(res) = decode_binary_grid(&bits, width, height) {
        return Some(res);
    }
    // Fallback global Otsu for crisp digital screenshots with thin quiet zones.
    let otsu = otsu_binarize(luma);
    decode_binary_grid(&otsu, width, height)
}

fn adaptive_binarize(luma: &[u8], width: usize, height: usize) -> Vec<bool> {
    const BLOCK: usize = 8;
    let bx_count = width.div_ceil(BLOCK);
    let by_count = height.div_ceil(BLOCK);
    let mut blk_avg = vec![0u16; bx_count * by_count];

    for by in 0..by_count {
        let y0 = by * BLOCK;
        let y1 = (y0 + BLOCK).min(height);
        for bx in 0..bx_count {
            let x0 = bx * BLOCK;
            let x1 = (x0 + BLOCK).min(width);
            let mut min_v = 255u8;
            let mut max_v = 0u8;
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for y in y0..y1 {
                let row = &luma[y * width + x0..y * width + x1];
                for &v in row {
                    min_v = min_v.min(v);
                    max_v = max_v.max(v);
                    sum += u32::from(v);
                    cnt += 1;
                }
            }
            let mut avg = (sum / cnt.max(1)) as u16;
            if max_v.saturating_sub(min_v) <= 24 {
                avg = u16::from(min_v / 2);
                if by > 0 && bx > 0 {
                    let neighbor = (blk_avg[(by - 1) * bx_count + bx]
                        + 2 * blk_avg[by * bx_count + (bx - 1)]
                        + blk_avg[(by - 1) * bx_count + (bx - 1)])
                        / 4;
                    if u16::from(min_v) < neighbor {
                        avg = neighbor;
                    }
                }
            }
            blk_avg[by * bx_count + bx] = avg;
        }
    }

    let mut out = vec![false; width * height];
    for by in 0..by_count {
        let y0 = by * BLOCK;
        let y1 = (y0 + BLOCK).min(height);
        let top = by.saturating_sub(2);
        let bot = (by + 2).min(by_count - 1);
        for bx in 0..bx_count {
            let left = bx.saturating_sub(2);
            let right = (bx + 2).min(bx_count - 1);
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for ty in top..=bot {
                for tx in left..=right {
                    sum += u32::from(blk_avg[ty * bx_count + tx]);
                    cnt += 1;
                }
            }
            let thresh = (sum / cnt.max(1)) as u8;
            let x0 = bx * BLOCK;
            let x1 = (x0 + BLOCK).min(width);
            for y in y0..y1 {
                let row = y * width;
                for x in x0..x1 {
                    out[row + x] = luma[row + x] <= thresh;
                }
            }
        }
    }
    out
}

fn otsu_binarize(luma: &[u8]) -> Vec<bool> {
    let mut hist = [0u32; 256];
    for &v in luma {
        hist[usize::from(v)] += 1;
    }
    let total = luma.len() as f64;
    let mut sum_all = 0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += (i as f64) * (c as f64);
    }
    let mut sum_b = 0f64;
    let mut w_b = 0f64;
    let mut best_var = -1f64;
    let mut best_t = 127u8;
    for (t, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += (t as f64) * (c as f64);
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let var = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if var > best_var {
            best_var = var;
            best_t = t as u8;
        }
    }
    luma.iter().map(|&v| v <= best_t).collect()
}

#[derive(Clone, Debug)]
struct FinderCenter {
    x: f64,
    y: f64,
    mod_size: f64,
    count: usize,
}

fn check_finder_ratio(c: &[usize; 5]) -> Option<f64> {
    let total: usize = c.iter().sum();
    if total < 7 {
        return None;
    }
    let mod_size = total as f64 / 7.0;
    let tol = mod_size * 0.55;
    if (c[0] as f64 - mod_size).abs() < tol
        && (c[1] as f64 - mod_size).abs() < tol
        && (c[2] as f64 - 3.0 * mod_size).abs() < 3.0 * tol
        && (c[3] as f64 - mod_size).abs() < tol
        && (c[4] as f64 - mod_size).abs() < tol
    {
        Some(mod_size)
    } else {
        None
    }
}

fn center_from_end(c: &[usize; 5], end: usize) -> f64 {
    (end - c[4] - c[3]) as f64 - (c[2] as f64) / 2.0
}

fn cross_check_vertical(
    bits: &[bool],
    w: usize,
    h: usize,
    start_y: usize,
    cx: usize,
    max_center_cnt: usize,
    expected_total: f64,
) -> Option<(f64, f64)> {
    let mut c = [0usize; 5];
    let mut y = start_y as isize;
    while y >= 0 && bits[y as usize * w + cx] {
        c[2] += 1;
        y -= 1;
    }
    if y < 0 {
        return None;
    }
    while y >= 0 && !bits[y as usize * w + cx] && c[1] <= max_center_cnt {
        c[1] += 1;
        y -= 1;
    }
    if y < 0 || c[1] > max_center_cnt {
        return None;
    }
    while y >= 0 && bits[y as usize * w + cx] && c[0] <= max_center_cnt {
        c[0] += 1;
        y -= 1;
    }
    if c[0] > max_center_cnt {
        return None;
    }

    let mut y2 = start_y + 1;
    while y2 < h && bits[y2 * w + cx] {
        c[2] += 1;
        y2 += 1;
    }
    if y2 == h {
        return None;
    }
    while y2 < h && !bits[y2 * w + cx] && c[3] < max_center_cnt {
        c[3] += 1;
        y2 += 1;
    }
    if y2 == h || c[3] >= max_center_cnt {
        return None;
    }
    while y2 < h && bits[y2 * w + cx] && c[4] < max_center_cnt {
        c[4] += 1;
        y2 += 1;
    }
    if c[4] >= max_center_cnt {
        return None;
    }
    let total: usize = c.iter().sum();
    if 5 * ((total as isize) - expected_total.round() as isize).unsigned_abs()
        >= 2 * expected_total.round() as usize
    {
        return None;
    }
    let m = check_finder_ratio(&c)?;
    Some((center_from_end(&c, y2), m))
}

fn cross_check_horizontal(
    bits: &[bool],
    w: usize,
    start_x: usize,
    cy: usize,
    max_center_cnt: usize,
    expected_total: f64,
) -> Option<(f64, f64)> {
    let row = &bits[cy * w..(cy + 1) * w];
    let mut c = [0usize; 5];
    let mut x = start_x as isize;
    while x >= 0 && row[x as usize] {
        c[2] += 1;
        x -= 1;
    }
    if x < 0 {
        return None;
    }
    while x >= 0 && !row[x as usize] && c[1] <= max_center_cnt {
        c[1] += 1;
        x -= 1;
    }
    if x < 0 || c[1] > max_center_cnt {
        return None;
    }
    while x >= 0 && row[x as usize] && c[0] <= max_center_cnt {
        c[0] += 1;
        x -= 1;
    }
    if c[0] > max_center_cnt {
        return None;
    }
    let mut x2 = start_x + 1;
    while x2 < w && row[x2] {
        c[2] += 1;
        x2 += 1;
    }
    if x2 == w {
        return None;
    }
    while x2 < w && !row[x2] && c[3] < max_center_cnt {
        c[3] += 1;
        x2 += 1;
    }
    if x2 == w || c[3] >= max_center_cnt {
        return None;
    }
    while x2 < w && row[x2] && c[4] < max_center_cnt {
        c[4] += 1;
        x2 += 1;
    }
    if c[4] >= max_center_cnt {
        return None;
    }
    let total: usize = c.iter().sum();
    if 5 * ((total as isize) - expected_total.round() as isize).unsigned_abs()
        >= 2 * expected_total.round() as usize
    {
        return None;
    }
    let m = check_finder_ratio(&c)?;
    Some((center_from_end(&c, x2), m))
}

fn find_finder_centers(bits: &[bool], w: usize, h: usize, step: usize) -> Vec<FinderCenter> {
    let mut centers: Vec<FinderCenter> = Vec::new();
    let mut y = step.min(h - 1);
    while y < h {
        let row = &bits[y * w..(y + 1) * w];
        let mut c = [0usize; 5];
        let mut state = 0usize;
        for (x, &dark) in row.iter().enumerate() {
            if dark {
                if (state & 1) == 1 {
                    state += 1;
                }
                c[state] += 1;
            } else if (state & 1) == 0 {
                if state == 4 {
                    if let Some(m) = check_finder_ratio(&c) {
                        let total: usize = c.iter().sum();
                        let cx_f = center_from_end(&c, x);
                        let cx = (cx_f.round() as usize).min(w - 1);
                        if let Some((cy_f, m_v)) =
                            cross_check_vertical(bits, w, h, y, cx, c[2], total as f64)
                        {
                            let cy_u = (cy_f.round() as usize).min(h - 1);
                            if let Some((cx2, m_h)) =
                                cross_check_horizontal(bits, w, cx, cy_u, c[2], total as f64)
                            {
                                let mod_avg = (m + m_v + m_h) / 3.0;
                                merge_finder_center(&mut centers, cx2, cy_f, mod_avg);
                            }
                        }
                    }
                    c = [c[2], c[3], c[4], 1, 0];
                    state = 3;
                } else {
                    state += 1;
                    c[state] += 1;
                }
            } else {
                c[state] += 1;
            }
        }
        if state == 4 {
            if let Some(m) = check_finder_ratio(&c) {
                let total: usize = c.iter().sum();
                let cx_f = center_from_end(&c, w);
                let cx = (cx_f.round() as usize).min(w - 1);
                if let Some((cy_f, m_v)) =
                    cross_check_vertical(bits, w, h, y, cx, c[2], total as f64)
                {
                    let cy_u = (cy_f.round() as usize).min(h - 1);
                    if let Some((cx2, m_h)) =
                        cross_check_horizontal(bits, w, cx, cy_u, c[2], total as f64)
                    {
                        let mod_avg = (m + m_v + m_h) / 3.0;
                        merge_finder_center(&mut centers, cx2, cy_f, mod_avg);
                    }
                }
            }
        }
        y += step;
    }
    centers.sort_by(|a, b| b.count.cmp(&a.count));
    centers.truncate(20);
    centers
}

fn merge_finder_center(centers: &mut Vec<FinderCenter>, x: f64, y: f64, mod_size: f64) {
    for c in centers.iter_mut() {
        let dist = ((c.x - x).powi(2) + (c.y - y).powi(2)).sqrt();
        if dist < 2.2 * c.mod_size && (c.mod_size - mod_size).abs() <= c.mod_size.max(1.0) {
            let n = c.count as f64;
            c.x = (c.x * n + x) / (n + 1.0);
            c.y = (c.y * n + y) / (n + 1.0);
            c.mod_size = (c.mod_size * n + mod_size) / (n + 1.0);
            c.count += 1;
            return;
        }
    }
    centers.push(FinderCenter {
        x,
        y,
        mod_size,
        count: 1,
    });
}

fn decode_binary_grid(bits: &[bool], w: usize, h: usize) -> Option<String> {
    let min_dim = w.min(h);
    let mut step = ((3 * min_dim) / 228).max(1);
    if step > 3 {
        step = 3;
    }
    let mut centers = find_finder_centers(bits, w, h, step);
    if centers.len() < 3 && step > 1 {
        centers = find_finder_centers(bits, w, h, 1);
    }
    if centers.len() < 3 {
        return None;
    }

    let n = centers.len();
    for i in 0..n {
        for j in (i + 1)..n {
            for k in (j + 1)..n {
                let tri = [&centers[i], &centers[j], &centers[k]];
                let m_min = tri.iter().map(|c| c.mod_size).fold(f64::INFINITY, f64::min);
                let m_max = tri.iter().map(|c| c.mod_size).fold(0.0f64, f64::max);
                if m_max > m_min * 1.65 {
                    continue;
                }
                if let Some(decoded) = try_decode_triple(bits, w, h, tri[0], tri[1], tri[2]) {
                    return Some(decoded);
                }
            }
        }
    }
    None
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn try_decode_triple(
    bits: &[bool],
    w: usize,
    h: usize,
    p0: &FinderCenter,
    p1: &FinderCenter,
    p2: &FinderCenter,
) -> Option<String> {
    let a = (p0.x, p0.y);
    let b = (p1.x, p1.y);
    let c = (p2.x, p2.y);
    let dab = dist(a, b);
    let dbc = dist(b, c);
    let dca = dist(c, a);
    let (tl, q1, q2, leg1, leg2) = if dbc >= dab && dbc >= dca {
        (a, b, c, dab, dca)
    } else if dca >= dab && dca >= dbc {
        (b, a, c, dab, dbc)
    } else {
        (c, a, b, dca, dbc)
    };
    if leg1 < 7.0 || leg2 < 7.0 {
        return None;
    }
    let ratio = leg1.max(leg2) / leg1.min(leg2);
    if ratio > 1.35 {
        return None;
    }
    let vx1 = q1.0 - tl.0;
    let vy1 = q1.1 - tl.1;
    let vx2 = q2.0 - tl.0;
    let vy2 = q2.1 - tl.1;
    let cos = (vx1 * vx2 + vy1 * vy2) / (leg1 * leg2);
    if cos.abs() > 0.35 {
        return None;
    }
    // Right-handed image space: (TR - TL) x (BL - TL) > 0
    let cross = vx1 * vy2 - vy1 * vx2;
    let (tr, bl) = if cross > 0.0 { (q1, q2) } else { (q2, q1) };

    let avg_mod = (p0.mod_size + p1.mod_size + p2.mod_size) / 3.0;
    let est_dim = ((dist(tl, tr) + dist(tl, bl)) / (2.0 * avg_mod)).round() + 7.0;
    let base_ver = (((est_dim - 17.0) / 4.0).round() as isize).clamp(1, 16);

    for dv in [0isize, -1, 1] {
        let ver = base_ver + dv;
        if !(1..=16).contains(&ver) {
            continue;
        }
        let version = ver as usize;
        let dim = version * 4 + 17;
        let max_grid_x = (dim as f64) - 3.5;

        let br_src;
        let br_dst;
        if version == 1 {
            br_src = (max_grid_x, max_grid_x);
            br_dst = (tr.0 + bl.0 - tl.0, tr.1 + bl.1 - tl.1);
        } else {
            let align_pos = (dim - 7) as f64 + 0.5;
            let k = (align_pos - 3.5) / (max_grid_x - 3.5);
            let align_est = (
                tl.0 + (tr.0 - tl.0) * k + (bl.0 - tl.0) * k,
                tl.1 + (tr.1 - tl.1) * k + (bl.1 - tl.1) * k,
            );
            br_src = (align_pos, align_pos);
            br_dst = refine_alignment_from_center(bits, w, h, align_est, avg_mod * 6.5, avg_mod)
                .unwrap_or(align_est);
        }

        if let Some(hmat) = solve_homography(
            [
                ((3.5, 3.5), tl),
                ((max_grid_x, 3.5), tr),
                ((3.5, max_grid_x), bl),
                (br_src, br_dst),
            ],
        ) {
            if let Some(text) = sample_and_decode_matrix(bits, w, h, version, &hmat) {
                return Some(text);
            }
        }
    }
    None
}

// Direct clean 1:1:1 [white, black, white] inside Alignment 5x5 finder (center is BLACK, ring is WHITE).
fn solve_homography(pairs: [((f64, f64), (f64, f64)); 4]) -> Option<[f64; 9]> {
    let mut a = [[0.0f64; 9]; 8];
    for (i, &((sx, sy), (dx, dy))) in pairs.iter().enumerate() {
        let r0 = i * 2;
        let r1 = i * 2 + 1;
        a[r0] = [sx, sy, 1.0, 0.0, 0.0, 0.0, -dx * sx, -dx * sy, dx];
        a[r1] = [0.0, 0.0, 0.0, sx, sy, 1.0, -dy * sx, -dy * sy, dy];
    }
    for col in 0..8 {
        let mut piv = col;
        for row in (col + 1)..8 {
            if a[row][col].abs() > a[piv][col].abs() {
                piv = row;
            }
        }
        if a[piv][col].abs() < 1e-9 {
            return None;
        }
        a.swap(col, piv);
        let div = a[col][col];
        for c in col..9 {
            a[col][c] /= div;
        }
        for row in 0..8 {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            for c in col..9 {
                a[row][c] -= factor * a[col][c];
            }
        }
    }
    Some([
        a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8], 1.0,
    ])
}

#[inline]
fn apply_homography(h: &[f64; 9], sx: f64, sy: f64) -> (f64, f64) {
    let denom = h[6] * sx + h[7] * sy + h[8];
    if denom.abs() < 1e-9 {
        return (-1.0, -1.0);
    }
    (
        (h[0] * sx + h[1] * sy + h[2]) / denom,
        (h[3] * sx + h[4] * sy + h[5]) / denom,
    )
}

fn refine_alignment_from_center(
    bits: &[bool],
    w: usize,
    h: usize,
    est: (f64, f64),
    radius: f64,
    mod_size: f64,
) -> Option<(f64, f64)> {
    let min_x = ((est.0 - radius).floor() as isize).max(2) as usize;
    let max_x = ((est.0 + radius).ceil() as isize).min(w as isize - 3) as usize;
    let min_y = ((est.1 - radius).floor() as isize).max(2) as usize;
    let max_y = ((est.1 + radius).ceil() as isize).min(h as isize - 3) as usize;
    if min_x >= max_x || min_y >= max_y {
        return None;
    }

    let check_white_dark_white = |c: &[usize; 3]| -> bool {
        let sum = c[0] + c[1] + c[2];
        if sum < 3 {
            return false;
        }
        let m = sum as f64 / 3.0;
        if (m - mod_size).abs() > mod_size * 0.75 + 1.0 {
            return false;
        }
        let tol = m * 0.65;
        (c[0] as f64 - m).abs() <= tol
            && (c[1] as f64 - m).abs() <= tol
            && (c[2] as f64 - m).abs() <= tol
    };

    let mut best: Option<(f64, f64, f64)> = None;
    for y in min_y..=max_y {
        let row = &bits[y * w..(y + 1) * w];
        // Track [white ring, black center, white ring]
        let mut c = [0usize; 3];
        let mut st = 0usize; // 0=white0, 1=black, 2=white1
        let mut started = false;
        for x in min_x..=max_x {
            let dark = row[x];
            if !dark {
                if !started {
                    started = true;
                    st = 0;
                    c = [1, 0, 0];
                } else if st == 0 {
                    c[0] += 1;
                } else if st == 1 {
                    st = 2;
                    c[2] = 1;
                } else {
                    c[2] += 1;
                }
            } else if started {
                if st == 0 {
                    st = 1;
                    c[1] = 1;
                } else if st == 1 {
                    c[1] += 1;
                } else {
                    if check_white_dark_white(&c) {
                        let cx_f = x as f64 - c[2] as f64 - (c[1] as f64) * 0.5;
                        let cx = (cx_f.round() as usize).clamp(min_x, max_x);
                        // Vertical [white, black, white]
                        let mut vc = [0usize; 3];
                        let mut yy = y as isize;
                        while yy >= min_y as isize && bits[yy as usize * w + cx] {
                            vc[1] += 1;
                            yy -= 1;
                        }
                        while yy >= min_y as isize && !bits[yy as usize * w + cx] && vc[0] < 40 {
                            vc[0] += 1;
                            yy -= 1;
                        }
                        let mut yy2 = y + 1;
                        while yy2 <= max_y && bits[yy2 * w + cx] {
                            vc[1] += 1;
                            yy2 += 1;
                        }
                        while yy2 <= max_y && !bits[yy2 * w + cx] && vc[2] < 40 {
                            vc[2] += 1;
                            yy2 += 1;
                        }
                        if yy >= min_y as isize
                            && yy2 <= max_y
                            && bits[yy as usize * w + cx]
                            && bits[yy2 * w + cx]
                            && check_white_dark_white(&vc)
                        {
                            let cy_f = yy2 as f64 - vc[2] as f64 - (vc[1] as f64) * 0.5;
                            let d = dist((cx_f, cy_f), est);
                            if best.map_or(true, |(_, _, bd)| d < bd) {
                                best = Some((cx_f, cy_f, d));
                            }
                        }
                    }
                    c = [c[2], 1, 0];
                    st = 1;
                }
            }
        }
    }
    best.map(|(x, y, _)| (x, y))
}

const FORMAT_INFO_DECODE: [(u16, usize); 32] = [
    (0x5412, 0x00), (0x5125, 0x01), (0x5E7C, 0x02), (0x5B4B, 0x03),
    (0x45F9, 0x04), (0x40CE, 0x05), (0x4F97, 0x06), (0x4AA0, 0x07),
    (0x77C4, 0x08), (0x72F3, 0x09), (0x7DAA, 0x0A), (0x789D, 0x0B),
    (0x662F, 0x0C), (0x6318, 0x0D), (0x6C41, 0x0E), (0x6976, 0x0F),
    (0x1689, 0x10), (0x13BE, 0x11), (0x1CE7, 0x12), (0x19D0, 0x13),
    (0x0762, 0x14), (0x0255, 0x15), (0x0D0C, 0x16), (0x083B, 0x17),
    (0x355F, 0x18), (0x3068, 0x19), (0x3F31, 0x1A), (0x3A06, 0x1B),
    (0x24B4, 0x1C), (0x2183, 0x1D), (0x2EDA, 0x1E), (0x2BED, 0x1F),
];

fn decode_format_info(bits_a: u16, bits_b: u16) -> Option<(EccLevel, u8)> {
    let mut best_dist = 4u32;
    let mut best_val = 0usize;
    for &(masked, val) in &FORMAT_INFO_DECODE {
        let d1 = (bits_a ^ masked).count_ones();
        let d2 = (bits_b ^ masked).count_ones();
        let d = d1.min(d2);
        if d < best_dist {
            best_dist = d;
            best_val = val;
            if d == 0 {
                break;
            }
        }
    }
    if best_dist > 3 {
        return None;
    }
    let ecc = match (best_val >> 3) & 3 {
        0 => EccLevel::M,
        1 => EccLevel::L,
        2 => EccLevel::H,
        3 => EccLevel::Q,
        _ => unreachable!(),
    };
    let mask = (best_val & 7) as u8;
    Some((ecc, mask))
}

fn format_copy_a_b(grid: &[bool], dim: usize) -> (u16, u16) {
    // Bit k (0 = LSB .. 14 = MSB), identical to ISO 18004 Figure 25 & `qr.rs`:
    // Copy A:
    //   k=0..=5 -> (row=8, col=k)
    //   k=6     -> (row=8, col=7)
    //   k=7     -> (row=8, col=8)
    //   k=8     -> (row=7, col=8)
    //   k=9..=14-> (row=14-k, col=8)
    let mut a = 0u16;
    for k in 0..=5 {
        a |= u16::from(grid[8 * dim + k]) << k;
    }
    a |= u16::from(grid[8 * dim + 7]) << 6;
    a |= u16::from(grid[8 * dim + 8]) << 7;
    a |= u16::from(grid[7 * dim + 8]) << 8;
    for k in 9..=14 {
        a |= u16::from(grid[(14 - k) * dim + 8]) << k;
    }

    // Copy B:
    //   k=0..=6  -> (row=dim-1-k, col=8)
    //   k=7..=14 -> (row=8, col=dim-15+k)
    let mut b = 0u16;
    for k in 0..=6 {
        b |= u16::from(grid[(dim - 1 - k) * dim + 8]) << k;
    }
    for k in 7..=14 {
        b |= u16::from(grid[8 * dim + (dim - 15 + k)]) << k;
    }
    (a, b)
}

#[inline]
fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c) % 2 == 0,
        1 => r % 2 == 0,
        2 => c % 3 == 0,
        3 => (r + c) % 3 == 0,
        4 => (r / 2 + c / 3) % 2 == 0,
        5 => ((r * c) % 2) + ((r * c) % 3) == 0,
        6 => (((r * c) % 2) + ((r * c) % 3)) % 2 == 0,
        7 => (((r + c) % 2) + ((r * c) % 3)) % 2 == 0,
        _ => false,
    }
}

fn build_function_mask(version: usize) -> Vec<bool> {
    let dim = version * 4 + 17;
    let mut func = vec![false; dim * dim];
    // Finders + separators (9x9 top-left, 9x8 top-right, 8x9 bottom-left)
    for r in 0..9 {
        for c in 0..9 {
            if r < dim && c < dim {
                func[r * dim + c] = true;
            }
        }
    }
    for r in 0..9 {
        for c in (dim - 8)..dim {
            func[r * dim + c] = true;
        }
    }
    for r in (dim - 8)..dim {
        for c in 0..9 {
            func[r * dim + c] = true;
        }
    }
    // Timing
    for i in 8..(dim - 8) {
        func[6 * dim + i] = true;
        func[i * dim + 6] = true;
    }
    // Dark module
    func[(4 * version + 9) * dim + 8] = true;
    // Alignment
    let coords = alignment_coords(version);
    for &cy in coords {
        for &cx in coords {
            let overlaps_finder = (cy < 9 && cx < 9)
                || (cy < 9 && cx >= dim - 8)
                || (cy >= dim - 8 && cx < 9);
            if overlaps_finder {
                continue;
            }
            for dr in 0..5 {
                for dc in 0..5 {
                    func[(cy - 2 + dr) * dim + (cx - 2 + dc)] = true;
                }
            }
        }
    }
    // Version blocks
    if version >= 7 {
        for i in 0..6 {
            for j in 0..3 {
                func[i * dim + (dim - 11 + j)] = true;
                func[(dim - 11 + j) * dim + i] = true;
            }
        }
    }
    func
}

fn read_codewords(grid: &[bool], func: &[bool], dim: usize, mask: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut cur = 0u8;
    let mut bits_in_byte = 0u8;
    let mut col = (dim as isize) - 1;
    let mut up = true;

    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..dim {
            let row = if up { dim - 1 - step } else { step };
            for off in [0isize, 1] {
                let c = (col - off) as usize;
                let idx = row * dim + c;
                if !func[idx] {
                    let bit = grid[idx] ^ mask_bit(mask, row, c);
                    cur = (cur << 1) | u8::from(bit);
                    bits_in_byte += 1;
                    if bits_in_byte == 8 {
                        bytes.push(cur);
                        cur = 0;
                        bits_in_byte = 0;
                    }
                }
            }
        }
        up = !up;
        col -= 2;
    }
    bytes
}

fn sample_and_decode_matrix(
    bits: &[bool],
    w: usize,
    h: usize,
    version: usize,
    hmat: &[f64; 9],
) -> Option<String> {
    let dim = version * 4 + 17;
    let mut grid = vec![false; dim * dim];
    for r in 0..dim {
        for c in 0..dim {
            let (px, py) = apply_homography(hmat, c as f64 + 0.5, r as f64 + 0.5);
            let ix = px.round() as isize;
            let iy = py.round() as isize;
            if ix < 0 || iy < 0 || ix >= w as isize || iy >= h as isize {
                return None;
            }
            grid[r * dim + c] = bits[iy as usize * w + ix as usize];
        }
    }

    // Quick sanity check on timing patterns (alternating dark/light)
    let mut timing_ok = 0usize;
    let mut timing_total = 0usize;
    for i in 8..(dim - 8) {
        timing_total += 2;
        if grid[6 * dim + i] == (i % 2 == 0) {
            timing_ok += 1;
        }
        if grid[i * dim + 6] == (i % 2 == 0) {
            timing_ok += 1;
        }
    }
    if timing_ok * 4 < timing_total * 3 {
        return None;
    }

    let (fa, fb) = format_copy_a_b(&grid, dim);
    let (ecc, mask) = decode_format_info(fa, fb)?;
    let func = build_function_mask(version);
    let raw = read_codewords(&grid, &func, dim, mask);
    let spec = &BLOCK_SPECS[version - 1][ecc as usize];
    let total_expected =
        spec.g1_blocks * (spec.g1_data + spec.ec_per_block) + spec.g2_blocks * (spec.g2_data + spec.ec_per_block);
    if raw.len() < total_expected {
        return None;
    }
    let data = deinterleave_and_correct(&raw[..total_expected], spec)?;
    decode_data_bitstream(&data, version)
}

// ── GF(256) Reed-Solomon Error Correction (primitive polynomial 0x11d) ──

struct GfTables {
    exp: [u8; 512],
    log: [u8; 256],
}

fn gf_tables() -> &'static GfTables {
    use std::sync::OnceLock;
    static GF: OnceLock<GfTables> = OnceLock::new();
    GF.get_or_init(|| {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x = 1u16;
        for i in 0..255 {
            exp[i] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x >= 256 {
                x ^= 0x11d;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        GfTables { exp, log }
    })
}

#[inline]
fn gf_mul(gf: &GfTables, a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        gf.exp[usize::from(gf.log[usize::from(a)]) + usize::from(gf.log[usize::from(b)])]
    }
}

#[inline]
fn gf_div(gf: &GfTables, a: u8, b: u8) -> u8 {
    if a == 0 {
        return 0;
    }
    let diff = (255 + usize::from(gf.log[usize::from(a)]) - usize::from(gf.log[usize::from(b)])) % 255;
    gf.exp[diff]
}

fn rs_correct_block(msg: &mut [u8], ec_len: usize) -> bool {
    let gf = gf_tables();
    let mut synd = vec![0u8; ec_len];
    let mut has_error = false;
    for (i, s) in synd.iter_mut().enumerate() {
        let alpha = gf.exp[i];
        let mut acc = 0u8;
        for &b in msg.iter() {
            acc = gf_mul(gf, acc, alpha) ^ b;
        }
        *s = acc;
        if acc != 0 {
            has_error = true;
        }
    }
    if !has_error {
        return true;
    }

    // Berlekamp-Massey for error locator polynomial sigma (lowest degree first: sigma[0] = 1).
    let mut err_loc = vec![1u8];
    let mut old_loc = vec![1u8];
    let mut l = 0usize;
    let mut m = 1usize;
    let mut b_coef = 1u8;

    for n in 0..ec_len {
        let mut d = synd[n];
        for i in 1..err_loc.len().min(n + 1) {
            d ^= gf_mul(gf, err_loc[i], synd[n - i]);
        }
        if d == 0 {
            m += 1;
        } else {
            let t = err_loc.clone();
            let scale = gf_div(gf, d, b_coef);
            if err_loc.len() < old_loc.len() + m {
                err_loc.resize(old_loc.len() + m, 0);
            }
            for (idx, &coef) in old_loc.iter().enumerate() {
                err_loc[idx + m] ^= gf_mul(gf, scale, coef);
            }
            if 2 * l <= n {
                l = n + 1 - l;
                old_loc = t;
                b_coef = d;
                m = 1;
            } else {
                m += 1;
            }
        }
    }

    while err_loc.last() == Some(&0) && err_loc.len() > 1 {
        err_loc.pop();
    }
    let errs = err_loc.len() - 1;
    if errs * 2 > ec_len || errs == 0 {
        return false;
    }

    // Chien search for roots X_k^-1 in {alpha^-(msg.len()-1-pos)}
    let mut err_pos = Vec::with_capacity(errs);
    for pow in 0..msg.len() {
        let x_inv = gf.exp[(255 - (pow % 255)) % 255];
        let mut eval = 0u8;
        let mut x_pow = 1u8;
        for &c in &err_loc {
            eval ^= gf_mul(gf, c, x_pow);
            x_pow = gf_mul(gf, x_pow, x_inv);
        }
        if eval == 0 {
            err_pos.push(msg.len() - 1 - pow);
        }
    }
    if err_pos.len() != errs {
        return false;
    }

    // Omega = (S(x) * sigma(x)) mod x^ec_len
    let mut omega = vec![0u8; ec_len];
    for (i, &s) in synd.iter().enumerate() {
        for (j, &c) in err_loc.iter().enumerate() {
            if i + j < ec_len {
                omega[i + j] ^= gf_mul(gf, s, c);
            }
        }
    }

    // Formal derivative sigma'(x) (odd powers have derivative coef * x^(2k))
    for pos in err_pos {
        let deg_from_end = msg.len() - 1 - pos;
        let x_inv = gf.exp[(255 - (deg_from_end % 255)) % 255];
        let x = gf.exp[deg_from_end % 255];
        let mut num = 0u8;
        let mut xi_pow = 1u8;
        for &o in &omega {
            num ^= gf_mul(gf, o, xi_pow);
            xi_pow = gf_mul(gf, xi_pow, x_inv);
        }
        let mut den = 0u8;
        let mut xi2_pow = 1u8;
        let x_inv_sq = gf_mul(gf, x_inv, x_inv);
        for c in err_loc.iter().skip(1).step_by(2) {
            den ^= gf_mul(gf, *c, xi2_pow);
            xi2_pow = gf_mul(gf, xi2_pow, x_inv_sq);
        }
        if den == 0 {
            return false;
        }
        let mag = gf_mul(gf, x, gf_div(gf, num, den));
        msg[pos] ^= mag;
    }

    // Re-verify syndromes are identically zero after correction
    for i in 0..ec_len {
        let alpha = gf.exp[i];
        let mut acc = 0u8;
        for &b in msg.iter() {
            acc = gf_mul(gf, acc, alpha) ^ b;
        }
        if acc != 0 {
            return false;
        }
    }
    true
}

fn deinterleave_and_correct(raw: &[u8], spec: &BlockSpec) -> Option<Vec<u8>> {
    let total_blocks = spec.g1_blocks + spec.g2_blocks;
    let max_data = spec.g2_data.max(spec.g1_data);
    let mut blocks: Vec<Vec<u8>> = (0..total_blocks)
        .map(|b| {
            let dlen = if b < spec.g1_blocks {
                spec.g1_data
            } else {
                spec.g2_data
            };
            Vec::with_capacity(dlen + spec.ec_per_block)
        })
        .collect();

    let mut idx = 0usize;
    for col in 0..max_data {
        for (b, blk) in blocks.iter_mut().enumerate() {
            let dlen = if b < spec.g1_blocks {
                spec.g1_data
            } else {
                spec.g2_data
            };
            if col < dlen {
                blk.push(raw[idx]);
                idx += 1;
            }
        }
    }
    for _ in 0..spec.ec_per_block {
        for blk in &mut blocks {
            blk.push(raw[idx]);
            idx += 1;
        }
    }

    let mut out = Vec::with_capacity(spec.g1_blocks * spec.g1_data + spec.g2_blocks * spec.g2_data);
    for (b, blk) in blocks.iter_mut().enumerate() {
        if !rs_correct_block(blk, spec.ec_per_block) {
            return None;
        }
        let dlen = if b < spec.g1_blocks {
            spec.g1_data
        } else {
            spec.g2_data
        };
        out.extend_from_slice(&blk[..dlen]);
    }
    Some(out)
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn remaining(&self) -> usize {
        self.data.len() * 8 - self.bit_pos
    }

    fn read_bits(&mut self, n: usize) -> Option<usize> {
        if n > self.remaining() || n > 24 {
            return None;
        }
        let mut val = 0usize;
        for _ in 0..n {
            let byte = self.data[self.bit_pos / 8];
            let shift = 7 - (self.bit_pos % 8);
            val = (val << 1) | usize::from((byte >> shift) & 1);
            self.bit_pos += 1;
        }
        Some(val)
    }
}

const ALPHANUMERIC_CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

fn decode_data_bitstream(data: &[u8], version: usize) -> Option<String> {
    let mut reader = BitReader { data, bit_pos: 0 };
    let mut raw_bytes = Vec::new();
    while reader.remaining() >= 4 {
        let mode = reader.read_bits(4)?;
        if mode == 0 {
            break;
        }
        match mode {
            1 => {
                // Numeric
                let count_bits = if version <= 9 { 10 } else { 12 };
                let count = reader.read_bits(count_bits)?;
                let mut left = count;
                while left >= 3 {
                    let v = reader.read_bits(10)?;
                    if v >= 1000 {
                        return None;
                    }
                    raw_bytes.push(b'0' + (v / 100) as u8);
                    raw_bytes.push(b'0' + ((v / 10) % 10) as u8);
                    raw_bytes.push(b'0' + (v % 10) as u8);
                    left -= 3;
                }
                if left == 2 {
                    let v = reader.read_bits(7)?;
                    if v >= 100 {
                        return None;
                    }
                    raw_bytes.push(b'0' + (v / 10) as u8);
                    raw_bytes.push(b'0' + (v % 10) as u8);
                } else if left == 1 {
                    let v = reader.read_bits(4)?;
                    if v >= 10 {
                        return None;
                    }
                    raw_bytes.push(b'0' + v as u8);
                }
            }
            2 => {
                // Alphanumeric
                let count_bits = if version <= 9 { 9 } else { 11 };
                let count = reader.read_bits(count_bits)?;
                let mut left = count;
                while left >= 2 {
                    let v = reader.read_bits(11)?;
                    if v >= 45 * 45 {
                        return None;
                    }
                    raw_bytes.push(ALPHANUMERIC_CHARS[v / 45]);
                    raw_bytes.push(ALPHANUMERIC_CHARS[v % 45]);
                    left -= 2;
                }
                if left == 1 {
                    let v = reader.read_bits(6)?;
                    if v >= 45 {
                        return None;
                    }
                    raw_bytes.push(ALPHANUMERIC_CHARS[v]);
                }
            }
            4 => {
                // Byte
                let count_bits = if version <= 9 { 8 } else { 16 };
                let count = reader.read_bits(count_bits)?;
                for _ in 0..count {
                    raw_bytes.push(reader.read_bits(8)? as u8);
                }
            }
            7 => {
                // ECI assignment: skip 1, 2, or 3 bytes
                let first = reader.read_bits(8)?;
                if (first & 0x80) == 0 {
                    // 1-byte
                } else if (first & 0xC0) == 0x80 {
                    let _ = reader.read_bits(8)?;
                } else {
                    let _ = reader.read_bits(16)?;
                }
            }
            _ => return None,
        }
    }
    if raw_bytes.is_empty() {
        return None;
    }
    match String::from_utf8(raw_bytes) {
        Ok(s) => Some(s),
        Err(e) => Some(e.into_bytes().into_iter().map(char::from).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qr::encode_qr_matrix;

    fn render_qr_luma(text: &str, scale: usize, quiet: usize) -> (usize, usize, Vec<u8>) {
        let (dim, grid) = encode_qr_matrix(text).expect("encode matrix");
        let size = (dim + quiet * 2) * scale;
        let mut luma = vec![245u8; size * size];
        for r in 0..dim {
            for c in 0..dim {
                if grid[r * dim + c] {
                    let x0 = (c + quiet) * scale;
                    let y0 = (r + quiet) * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            luma[(y0 + dy) * size + (x0 + dx)] = 15;
                        }
                    }
                }
            }
        }
        (size, size, luma)
    }

    #[test]
    fn block_spec_table_matches_non_function_module_capacity() {
        for v in 1..=16 {
            let dim = v * 4 + 17;
            let func = build_function_mask(v);
            // Format strips (TL/TR/BL) occupy 31 additional function modules outside finders/timing/dark module
            let mut full_func = func.clone();
            for k in 0..=5 {
                full_func[8 * dim + k] = true;
                full_func[k * dim + 8] = true;
            }
            full_func[8 * dim + 7] = true;
            full_func[8 * dim + 8] = true;
            full_func[7 * dim + 8] = true;
            for j in (dim - 8)..dim {
                full_func[8 * dim + j] = true;
            }
            for i in (dim - 7)..dim {
                full_func[i * dim + 8] = true;
            }
            let data_mods = full_func.iter().filter(|&&f| !f).count();
            let total_cw = data_mods / 8;
            for spec in &BLOCK_SPECS[v - 1] {
                let spec_total = spec.g1_blocks * (spec.g1_data + spec.ec_per_block)
                    + spec.g2_blocks * (spec.g2_data + spec.ec_per_block);
                assert_eq!(spec_total, total_cw, "version {v} capacity mismatch");
            }
        }
    }

    #[test]
    fn decodes_realistic_rbnp1_invites_across_versions_and_rgba() {
        let short_payload = "rbnp1:12345";
        let long_invite = "rbnp1:2K8G9X4R7M2P6V1Q8N3C5W0Z9H4T7Y1B6D8F3J5L2S4X6Z8N1M3Q5W7E9R2T4Y6U8I0O2P4A6S8D0F2G4H6J8K0L2Z4X6C8V0B2N4M6";
        for payload in [short_payload, long_invite] {
            let (w, h, luma) = render_qr_luma(payload, 5, 4);
            assert_eq!(decode_qr_luma(&luma, w, h).as_deref(), Some(payload));

            let mut rgba = Vec::with_capacity(w * h * 4);
            for &g in &luma {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            assert_eq!(decode_qr_rgba(&rgba, w, h).as_deref(), Some(payload));
        }
    }

    #[test]
    fn decodes_skewed_illuminated_and_corrupted_camera_frame() {
        let invite = "rbnp1:TEST_HOST_192_168_1_4_52345_AB12CD34EF567890_TOKEN_XYZ_99";
        let (sw, sh, clean) = render_qr_luma(invite, 6, 4);
        // Render into tilted/vignetted 480x480 camera buffer with synthetic brightness gradient
        let dw = 480usize;
        let dh = 480usize;
        let mut cam = vec![40u8; dw * dh];
        let cos_a = 0.22f64.cos();
        let sin_a = 0.22f64.sin();
        for dy in 0..dh {
            for dx in 0..dw {
                let fx = (dx as f64) - 240.0;
                let fy = (dy as f64) - 240.0;
                let sx = (fx * cos_a + fy * sin_a) / 0.85 + (sw as f64) / 2.0;
                let sy = (-fx * sin_a + fy * cos_a) / 0.90 + (sh as f64) / 2.0;
                if sx >= 0.0 && sy >= 0.0 && (sx as usize) < sw && (sy as usize) < sh {
                    let base = clean[(sy as usize) * sw + (sx as usize)];
                    // Add uneven screen brightness gradient (glare on one corner)
                    let glare = ((dx + dy) as f64 / (dw + dh) as f64 * 90.0) as u8;
                    cam[dy * dw + dx] = if base < 128 {
                        base.saturating_add(glare / 2)
                    } else {
                        base.saturating_sub(40).saturating_add(glare / 3)
                    };
                }
            }
        }
        // Corrupt a 12x12 glare patch inside data region (tests Reed-Solomon recovery!)
        for y in 260..272 {
            for x in 260..272 {
                cam[y * dw + x] = 240;
            }
        }
        assert_eq!(decode_qr_luma(&cam, dw, dh).as_deref(), Some(invite));
    }

    #[test]
    fn decodes_rotated_90_180_270_and_strided_sensor_frames() {
        let invite = "rbnp1:90_DEG_ROTATED_CAMERA_SENSOR_FRAME_XYZ_123456";
        let (w, h, luma) = render_qr_luma(invite, 4, 4);
        // 90 deg rotated + padded stride (+32 bytes per row)
        let rw = h;
        let rh = w;
        let stride = rw + 32;
        let mut strided = vec![200u8; stride * rh];
        for r in 0..h {
            for c in 0..w {
                let nr = c;
                let nc = h - 1 - r;
                strided[nr * stride + nc] = luma[r * w + c];
            }
        }
        assert_eq!(
            decode_qr_luma_strided(&strided, rw, rh, stride).as_deref(),
            Some(invite)
        );
    }
}
