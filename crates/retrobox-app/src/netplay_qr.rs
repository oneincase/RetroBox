//! 无第三方依赖的紧凑 ISO 18004 字节模式 QR（纠错等级 L，Version 1..12）生成 RGBA 像素缓冲。

/// ISO 18004 Version 1..12 纠错等级 L 参数表：
/// `(version, total_codewords, ec_per_block, group1_blocks, group1_data, group2_blocks, group2_data, align_coords)`
struct QrSpec {
    version: usize,
    size: usize,
    data_codewords: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

const SPECS: &[QrSpec] = &[
    QrSpec { version: 1, size: 21, data_codewords: 19, ec_per_block: 7, g1_blocks: 1, g1_data: 19, g2_blocks: 0, g2_data: 0, align: &[] },
    QrSpec { version: 2, size: 25, data_codewords: 34, ec_per_block: 10, g1_blocks: 1, g1_data: 34, g2_blocks: 0, g2_data: 0, align: &[6, 18] },
    QrSpec { version: 3, size: 29, data_codewords: 55, ec_per_block: 15, g1_blocks: 1, g1_data: 55, g2_blocks: 0, g2_data: 0, align: &[6, 22] },
    QrSpec { version: 4, size: 33, data_codewords: 80, ec_per_block: 20, g1_blocks: 1, g1_data: 80, g2_blocks: 0, g2_data: 0, align: &[6, 26] },
    QrSpec { version: 5, size: 37, data_codewords: 108, ec_per_block: 26, g1_blocks: 1, g1_data: 108, g2_blocks: 0, g2_data: 0, align: &[6, 30] },
    QrSpec { version: 6, size: 41, data_codewords: 136, ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 0, g2_data: 0, align: &[6, 34] },
    QrSpec { version: 7, size: 45, data_codewords: 156, ec_per_block: 20, g1_blocks: 2, g1_data: 78, g2_blocks: 0, g2_data: 0, align: &[6, 22, 38] },
    QrSpec { version: 8, size: 49, data_codewords: 194, ec_per_block: 24, g1_blocks: 2, g1_data: 97, g2_blocks: 0, g2_data: 0, align: &[6, 24, 42] },
    QrSpec { version: 9, size: 53, data_codewords: 232, ec_per_block: 30, g1_blocks: 2, g1_data: 116, g2_blocks: 0, g2_data: 0, align: &[6, 26, 46] },
    QrSpec { version: 10, size: 57, data_codewords: 274, ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 2, g2_data: 69, align: &[6, 28, 50] },
    QrSpec { version: 11, size: 61, data_codewords: 324, ec_per_block: 20, g1_blocks: 4, g1_data: 81, g2_blocks: 0, g2_data: 0, align: &[6, 30, 54] },
    QrSpec { version: 12, size: 65, data_codewords: 370, ec_per_block: 24, g1_blocks: 2, g1_data: 92, g2_blocks: 2, g2_data: 93, align: &[6, 32, 58] },
];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            r ^= a;
        }
        let carry = (a & 0x80) != 0;
        a <<= 1;
        if carry {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    r
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut exp = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, exp);
        }
        poly = next;
        exp = gf_mul(exp, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator(ec_len);
    let mut work = vec![0u8; data.len() + ec_len];
    work[..data.len()].copy_from_slice(data);
    for i in 0..data.len() {
        let coef = work[i];
        if coef != 0 {
            for (j, &g) in gen.iter().enumerate().skip(1) {
                work[i + j] ^= gf_mul(g, coef);
            }
        }
    }
    work[data.len()..].to_vec()
}

fn encode_byte_payload(payload: &[u8], spec: &QrSpec) -> Vec<u8> {
    let mut bits = Vec::<u8>::with_capacity(spec.data_codewords * 8);
    let push_bits = |bits: &mut Vec<u8>, val: u32, count: usize| {
        for shift in (0..count).rev() {
            bits.push(((val >> shift) & 1) as u8);
        }
    };
    push_bits(&mut bits, 0b0100, 4); // Byte mode indicator
    let len_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, payload.len() as u32, len_bits);
    for &b in payload {
        push_bits(&mut bits, u32::from(b), 8);
    }
    let cap_bits = spec.data_codewords * 8;
    let term = (cap_bits - bits.len()).min(4);
    for _ in 0..term {
        bits.push(0);
    }
    while bits.len() % 8 != 0 {
        bits.push(0);
    }
    let mut codewords = Vec::with_capacity(spec.data_codewords);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | bit;
        }
        codewords.push(byte);
    }
    let mut pad_toggle = false;
    while codewords.len() < spec.data_codewords {
        codewords.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }

    let mut data_blocks = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut ec_blocks = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut pos = 0usize;
    for _ in 0..spec.g1_blocks {
        let blk = &codewords[pos..pos + spec.g1_data];
        pos += spec.g1_data;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk.to_vec());
    }
    for _ in 0..spec.g2_blocks {
        let blk = &codewords[pos..pos + spec.g2_data];
        pos += spec.g2_data;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk.to_vec());
    }

    let mut interleaved = Vec::with_capacity(spec.data_codewords + ec_blocks.len() * spec.ec_per_block);
    let max_data = spec.g1_data.max(spec.g2_data);
    for col in 0..max_data {
        for blk in &data_blocks {
            if let Some(&b) = blk.get(col) {
                interleaved.push(b);
            }
        }
    }
    for col in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            interleaved.push(ec[col]);
        }
    }
    interleaved
}

fn format_info_bits(mask: u8) -> u16 {
    // EC level L = 0b01; data = (0b01 << 3) | (mask & 7)
    let data = u32::from((0b01 << 3) | (mask & 7));
    let mut v = data << 10;
    for i in (10..=14).rev() {
        if ((v >> i) & 1) != 0 {
            v ^= 0x537 << (i - 10);
        }
    }
    let raw = ((data << 10) | v) ^ 0x5412;
    raw as u16
}

fn version_info_bits(version: usize) -> u32 {
    let mut v = (version as u32) << 12;
    for i in (12..=17).rev() {
        if ((v >> i) & 1) != 0 {
            v ^= 0x1F25 << (i - 12);
        }
    }
    ((version as u32) << 12) | v
}

/// 生成布尔模块矩阵（`true = 深色模块`），包含固定 quiet zone 之外的纯 `size x size` 矩阵。
pub fn encode_qr_matrix(text: &str) -> Option<(usize, Vec<bool>)> {
    let bytes = text.as_bytes();
    let spec = SPECS.iter().find(|s| {
        let overhead_bits = 4 + if s.version <= 9 { 8 } else { 16 };
        (overhead_bits + bytes.len() * 8) <= s.data_codewords * 8
    })?;
    let stream = encode_byte_payload(bytes, spec);
    let n = spec.size;
    let mut modules = vec![false; n * n];
    let mut reserved = vec![false; n * n];

    let set_fn = |modules: &mut [bool], reserved: &mut [bool], x: isize, y: isize, dark: bool| {
        if x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n {
            let idx = (y as usize) * n + (x as usize);
            modules[idx] = dark;
            reserved[idx] = true;
        }
    };

    // Finder patterns + 1-cell separators
    for &(fx, fy) in &[(0isize, 0isize), (n as isize - 7, 0), (0, n as isize - 7)] {
        for dy in -1..=7 {
            for dx in -1..=7 {
                let in_finder = (0..=6).contains(&dx) && (0..=6).contains(&dy);
                let dark = in_finder
                    && (dx == 0
                        || dx == 6
                        || dy == 0
                        || dy == 6
                        || ((2..=4).contains(&dx) && (2..=4).contains(&dy)));
                set_fn(&mut modules, &mut reserved, fx + dx, fy + dy, dark);
            }
        }
    }
    // Timing patterns
    for i in 8..(n - 8) {
        let dark = (i % 2) == 0;
        set_fn(&mut modules, &mut reserved, i as isize, 6, dark);
        set_fn(&mut modules, &mut reserved, 6, i as isize, dark);
    }
    // Alignment patterns
    for &ay in spec.align {
        for &ax in spec.align {
            let overlaps_finder =
                (ax <= 8 && ay <= 8) || (ax >= n - 9 && ay <= 8) || (ax <= 8 && ay >= n - 9);
            if overlaps_finder {
                continue;
            }
            for dy in -2..=2isize {
                for dx in -2..=2isize {
                    let dist = dx.abs().max(dy.abs());
                    set_fn(
                        &mut modules,
                        &mut reserved,
                        ax as isize + dx,
                        ay as isize + dy,
                        dist == 2 || dist == 0,
                    );
                }
            }
        }
    }
    // Reserve format info + dark module
    set_fn(&mut modules, &mut reserved, 8, (n - 8) as isize, true);
    for i in 0..9 {
        if i != 6 {
            reserved[8 * n + i] = true;
            reserved[i * n + 8] = true;
        }
    }
    for i in 0..8 {
        reserved[8 * n + (n - 1 - i)] = true;
    }
    for i in 0..7 {
        reserved[(n - 1 - i) * n + 8] = true;
    }
    // Reserve & place version info (>= 7)
    if spec.version >= 7 {
        let vbits = version_info_bits(spec.version);
        for i in 0..18 {
            let dark = ((vbits >> i) & 1) != 0;
            let row = i / 3;
            let col = i % 3;
            set_fn(&mut modules, &mut reserved, (n - 11 + col) as isize, row as isize, dark);
            set_fn(&mut modules, &mut reserved, row as isize, (n - 11 + col) as isize, dark);
        }
    }

    // Place data bits (mask 0 initially)
    let mut bit_idx = 0usize;
    let total_bits = stream.len() * 8;
    let mut right = n as isize - 1;
    let mut upward = true;
    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..n {
            let y = if upward { n - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * n + x;
                if !reserved[idx] {
                    let dark = if bit_idx < total_bits {
                        let byte = stream[bit_idx / 8];
                        ((byte >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    bit_idx += 1;
                    modules[idx] = dark;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    // Evaluate all 8 masks and apply lowest penalty
    let apply_mask = |mask: u8| -> Vec<bool> {
        let mut candidate = modules.clone();
        for y in 0..n {
            for x in 0..n {
                let idx = y * n + x;
                if reserved[idx] {
                    continue;
                }
                let flip = match mask {
                    0 => (y + x) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (y + x) % 3 == 0,
                    4 => (y / 2 + x / 3) % 2 == 0,
                    5 => ((y * x) % 2 + (y * x) % 3) == 0,
                    6 => (((y * x) % 2) + ((y * x) % 3)) % 2 == 0,
                    _ => (((y + x) % 2) + ((y * x) % 3)) % 2 == 0,
                };
                if flip {
                    candidate[idx] = !candidate[idx];
                }
            }
        }
        // Write format info
        let fbits = format_info_bits(mask);
        for i in 0..15 {
            let dark = ((fbits >> i) & 1) != 0;
            // Around top-left
            if i < 6 {
                candidate[8 * n + i] = dark;
            } else if i < 8 {
                candidate[8 * n + i + 1] = dark;
            } else if i == 8 {
                candidate[7 * n + 8] = dark;
            } else {
                candidate[(14 - i) * n + 8] = dark;
            }
            // Mirror copy
            if i < 8 {
                candidate[8 * n + (n - 1 - i)] = dark;
            } else {
                candidate[(n - 15 + i) * n + 8] = dark;
            }
        }
        candidate
    };

    let penalty = |grid: &[bool]| -> usize {
        let mut score = 0usize;
        for y in 0..n {
            let mut run_len = 1usize;
            for x in 1..n {
                if grid[y * n + x] == grid[y * n + x - 1] {
                    run_len += 1;
                } else {
                    if run_len >= 5 {
                        score += 3 + (run_len - 5);
                    }
                    run_len = 1;
                }
            }
            if run_len >= 5 {
                score += 3 + (run_len - 5);
            }
        }
        for x in 0..n {
            let mut run_len = 1usize;
            for y in 1..n {
                if grid[y * n + x] == grid[(y - 1) * n + x] {
                    run_len += 1;
                } else {
                    if run_len >= 5 {
                        score += 3 + (run_len - 5);
                    }
                    run_len = 1;
                }
            }
            if run_len >= 5 {
                score += 3 + (run_len - 5);
            }
        }
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = grid[y * n + x];
                if grid[y * n + x + 1] == c && grid[(y + 1) * n + x] == c && grid[(y + 1) * n + x + 1] == c {
                    score += 3;
                }
            }
        }
        score
    };

    let mut best_grid = apply_mask(0);
    let mut best_score = penalty(&best_grid);
    for m in 1..8u8 {
        let cand = apply_mask(m);
        let sc = penalty(&cand);
        if sc < best_score {
            best_score = sc;
            best_grid = cand;
        }
    }
    Some((n, best_grid))
}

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
