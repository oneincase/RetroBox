// 通用画质增强 WGSL Compute 着色器：
// - main_sr:
//     mode = 0: 双线性缩放 + RCAS + GPU 复古掩膜 (SuperRes Off 基线)
//     mode = 1: 2D 像素边缘感知超分 (PixelArt) + 锐化 + GPU 复古掩膜
//     mode = 2: 边缘自适应空间超分 (EASU-style 12-tap + RCAS) + GPU 复古掩膜
//     mode = 4: 高画质 16-tap 空间超分 / 降采样抗混叠 + 强 RCAS + GPU 复古掩膜
// - main_flow_coarse / main_flow_smooth / main_warp_present:
//     分级降采样块匹配光流 + 3×3 一致性平滑 + 双线性遮挡感知 Warp + GPU 复古掩膜

struct EnhanceParams {
    src: vec2<u32>,
    dst: vec2<u32>,
    mode: u32,
    sharpness: u32,
    alpha_q16: u32,
    split_y_px: u32,
    retro_effect: u32,
    retro_strength: u32,
    retro_vis: vec2<u32>,
    flow_dims: vec2<u32>,
    flow_start_y: u32,
    pad1: u32,
}

@group(0) @binding(0) var<storage, read> src_curr: array<u32>;
@group(0) @binding(1) var<storage, read> src_prev: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst_pixels: array<u32>;
@group(0) @binding(3) var<uniform> p: EnhanceParams;
@group(0) @binding(4) var<storage, read_write> flow_buf0: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> flow_buf1: array<vec4<f32>>;

fn fetch_curr(pos: vec2<i32>) -> vec3<f32> {
    let q = vec2<u32>(clamp(pos, vec2<i32>(0), vec2<i32>(p.src) - 1));
    return unpack4x8unorm(src_curr[q.y * p.src.x + q.x]).rgb;
}

fn fetch_prev_clamped(pos: vec2<i32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let q = vec2<u32>(
        u32(clamp(pos.x, 0, i32(p.src.x) - 1)),
        u32(clamp(pos.y, min_y, max_y)),
    );
    return unpack4x8unorm(src_prev[q.y * p.src.x + q.x]).rgb;
}

fn fetch_curr_clamped(pos: vec2<i32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let q = vec2<u32>(
        u32(clamp(pos.x, 0, i32(p.src.x) - 1)),
        u32(clamp(pos.y, min_y, max_y)),
    );
    return unpack4x8unorm(src_curr[q.y * p.src.x + q.x]).rgb;
}

fn sample_prev_bilinear(xy: vec2<f32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let base = vec2<i32>(floor(xy));
    let f = fract(xy);
    let c00 = fetch_prev_clamped(base, min_y, max_y);
    let c10 = fetch_prev_clamped(base + vec2<i32>(1, 0), min_y, max_y);
    let c01 = fetch_prev_clamped(base + vec2<i32>(0, 1), min_y, max_y);
    let c11 = fetch_prev_clamped(base + vec2<i32>(1, 1), min_y, max_y);
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

fn sample_curr_bilinear(xy: vec2<f32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let base = vec2<i32>(floor(xy));
    let f = fract(xy);
    let c00 = fetch_curr_clamped(base, min_y, max_y);
    let c10 = fetch_curr_clamped(base + vec2<i32>(1, 0), min_y, max_y);
    let c01 = fetch_curr_clamped(base + vec2<i32>(0, 1), min_y, max_y);
    let c11 = fetch_curr_clamped(base + vec2<i32>(1, 1), min_y, max_y);
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

fn color_dist(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = abs(a - b);
    return max(d.r, max(d.g, d.b));
}

fn apply_retro_mask_wgsl(rgb: vec3<f32>, gid: vec2<u32>, dst: vec2<u32>) -> vec3<f32> {
    if p.retro_effect == 0u || p.retro_strength == 0u || p.retro_vis.x == 0u || p.retro_vis.y == 0u || dst.x == 0u || dst.y == 0u {
        return rgb;
    }
    if p.retro_effect >= 4u && p.retro_effect <= 7u {
        return display_effect(rgb, gid, dst, p.retro_vis, p.retro_effect, p.retro_strength);
    }
    let scale = vec2<f32>(dst) / vec2<f32>(p.retro_vis);
    let amount = f32(min(p.retro_strength, 100u)) * 0.01 * smoothstep(1.0, 2.0, scale.y);
    if amount <= 0.0001 {
        return rgb;
    }
    let uv = (vec2<f32>(gid) + 0.5) / vec2<f32>(dst);
    let xy = uv * vec2<f32>(p.retro_vis);
    if p.retro_effect == 1u {
        let f = 1.0 - amount * smoothstep(0.48, 1.0, fract(xy.y));
        return rgb * f;
    } else if p.retro_effect == 2u {
        let beam = 0.5 + 0.5 * cos(6.2831853 * xy.y);
        let duv = uv - 0.5;
        let corner = dot(duv, duv);
        let mask = 0.5 + 0.5 * cos(2.094395 * (vec3<f32>(f32(gid.x)) - vec3<f32>(0.0, 1.0, 2.0)));
        return rgb * (1.0 - amount * (0.55 * beam + 0.45 * corner)) * (1.0 - 0.20 * amount * (1.0 - mask));
    } else if p.retro_effect == 3u {
        let edge = abs(fract(xy) * 2.0 - 1.0);
        let gate = smoothstep(1.5, 3.0, min(scale.x, scale.y));
        let f = 1.0 - amount * smoothstep(0.55, 1.0, max(edge.x, edge.y)) * gate;
        return rgb * f;
    }
    return rgb;
}

fn sample_bilinear(xy: vec2<f32>) -> vec3<f32> {
    let base = vec2<i32>(floor(xy - 0.5));
    let f = fract(xy - 0.5);
    let c00 = fetch_curr(base);
    let c10 = fetch_curr(base + vec2<i32>(1, 0));
    let c01 = fetch_curr(base + vec2<i32>(0, 1));
    let c11 = fetch_curr(base + vec2<i32>(1, 1));
    return mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
}

fn apply_rcas(center: vec3<f32>, pos: vec2<f32>, sharp: f32) -> vec3<f32> {
    if sharp <= 0.001 {
        return center;
    }
    let ip = vec2<i32>(floor(pos));
    let n = fetch_curr(ip + vec2<i32>(0, -1));
    let s = fetch_curr(ip + vec2<i32>(0, 1));
    let w = fetch_curr(ip + vec2<i32>(-1, 0));
    let e = fetch_curr(ip + vec2<i32>(1, 0));
    let mn = min(center, min(min(n, s), min(w, e)));
    let mx = max(center, max(max(n, s), max(w, e)));
    let blur = (n + s + w + e) * 0.25;
    let boosted = center + (center - blur) * (sharp * 0.85);
    return clamp(boosted, mn, mx);
}

fn pixel_art_sample(xy: vec2<f32>) -> vec3<f32> {
    let ip = vec2<i32>(floor(xy));
    let f = fract(xy);
    let c = fetch_curr(ip);
    if p.dst.x <= p.src.x && p.dst.y <= p.src.y {
        return c;
    }
    let n = fetch_curr(ip + vec2<i32>(0, -1));
    let s = fetch_curr(ip + vec2<i32>(0, 1));
    let w = fetch_curr(ip + vec2<i32>(-1, 0));
    let e = fetch_curr(ip + vec2<i32>(1, 0));

    var out = c;
    let same_eps = 0.08;
    let diff_eps = 0.12;
    if color_dist(n, s) > diff_eps && color_dist(w, e) > diff_eps {
        if f.x < 0.5 && f.y < 0.5 && color_dist(n, w) < same_eps && color_dist(n, c) > diff_eps {
            let diag = (1.0 - (f.x + f.y)) * 0.5;
            out = mix(c, (n + w) * 0.5, clamp(diag, 0.0, 0.5));
        } else if f.x >= 0.5 && f.y < 0.5 && color_dist(n, e) < same_eps && color_dist(n, c) > diff_eps {
            let diag = (f.x - 0.5 + (0.5 - f.y)) * 0.5;
            out = mix(c, (n + e) * 0.5, clamp(diag, 0.0, 0.5));
        } else if f.x < 0.5 && f.y >= 0.5 && color_dist(s, w) < same_eps && color_dist(s, c) > diff_eps {
            let diag = ((0.5 - f.x) + (f.y - 0.5)) * 0.5;
            out = mix(c, (s + w) * 0.5, clamp(diag, 0.0, 0.5));
        } else if f.x >= 0.5 && f.y >= 0.5 && color_dist(s, e) < same_eps && color_dist(s, c) > diff_eps {
            let diag = ((f.x - 0.5) + (f.y - 0.5)) * 0.5;
            out = mix(c, (s + e) * 0.5, clamp(diag, 0.0, 0.5));
        }
    }
    return out;
}

fn easu_spatial(xy: vec2<f32>, quality_mode: bool) -> vec3<f32> {
    if p.dst.x < p.src.x || p.dst.y < p.src.y {
        let footprint = vec2<f32>(p.src) / vec2<f32>(p.dst);
        var sum = vec3<f32>(0.0);
        for (var sy: i32 = -1; sy <= 1; sy = sy + 1) {
            for (var sx: i32 = -1; sx <= 1; sx = sx + 1) {
                let sp = vec2<i32>(floor(xy + vec2<f32>(f32(sx), f32(sy)) * (footprint * 0.35)));
                sum += fetch_curr(sp);
            }
        }
        return sum / 9.0;
    }

    let base = vec2<i32>(floor(xy - 0.5));
    let f = fract(xy - 0.5);
    let c00 = fetch_curr(base);
    let c10 = fetch_curr(base + vec2<i32>(1, 0));
    let c01 = fetch_curr(base + vec2<i32>(0, 1));
    let c11 = fetch_curr(base + vec2<i32>(1, 1));
    let min4 = min(min(c00, c10), min(c01, c11));
    let max4 = max(max(c00, c10), max(c01, c11));

    let gx = (luma(c10) - luma(c00)) + (luma(c11) - luma(c01));
    let gy = (luma(c01) - luma(c00)) + (luma(c11) - luma(c10));
    let glen = sqrt(gx * gx + gy * gy) + 1e-4;
    let dir = vec2<f32>(-gy / glen, gx / glen);
    let edge_strength = clamp(glen * 1.8, 0.0, 1.0);
    let stretch = 1.0 + edge_strength * select(0.65, 0.85, quality_mode);

    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var oy: i32 = -1; oy <= 2; oy = oy + 1) {
        for (var ox: i32 = -1; ox <= 2; ox = ox + 1) {
            if !quality_mode && (ox == -1 || ox == 2) && (oy == -1 || oy == 2) {
                continue;
            }
            let dp = vec2<f32>(f32(ox) - f.x, f32(oy) - f.y);
            let proj = dot(dp, dir);
            let perp = dot(dp, vec2<f32>(-dir.y, dir.x));
            let d2 = (proj / stretch) * (proj / stretch) + (perp * stretch) * (perp * stretch);
            let w = max(0.0, 1.0 - d2 * 0.42);
            let wt = w * w;
            acc += fetch_curr(base + vec2<i32>(ox, oy)) * wt;
            wsum += wt;
        }
    }
    let filtered = acc / max(wsum, 1e-5);
    return clamp(filtered, min4, max4);
}

@compute @workgroup_size(8, 8)
fn main_sr(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= p.dst) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(p.dst);
    let xy = uv * vec2<f32>(p.src);
    let sharp = f32(p.sharpness) * 0.01;
    var c = vec3<f32>(0.0);

    if p.mode == 1u {
        c = apply_rcas(pixel_art_sample(xy), xy, sharp * 0.5);
    } else if p.mode == 2u {
        c = apply_rcas(easu_spatial(xy, false), xy, sharp);
    } else if p.mode == 4u {
        c = apply_rcas(easu_spatial(xy, true), xy, sharp * 1.2);
    } else {
        c = apply_rcas(sample_bilinear(xy), xy, sharp);
    }

    c = apply_retro_mask_wgsl(c, id.xy, p.dst);
    dst_pixels[id.y * p.dst.x + id.x] = pack4x8unorm(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}

fn sample_luma_prev(pos_full: vec2<i32>, min_y: i32, max_y: i32) -> f32 {
    return luma(fetch_prev_clamped(pos_full, min_y, max_y));
}

fn sample_luma_curr(pos_full: vec2<i32>, min_y: i32, max_y: i32) -> f32 {
    return luma(fetch_curr_clamped(pos_full, min_y, max_y));
}

@compute @workgroup_size(8, 8)
fn main_flow_coarse(@builtin(global_invocation_id) local_id: vec3<u32>) {
    let id = local_id + vec3<u32>(0u, p.flow_start_y, 0u);
    if any(id.xy >= p.flow_dims) {
        return;
    }
    let scale = vec2<f32>(p.src) / vec2<f32>(p.flow_dims);
    let center = vec2<i32>(floor((vec2<f32>(id.xy) + 0.5) * scale));
    let min_y = select(0, i32(p.split_y_px), p.split_y_px > 0u && u32(center.y) >= p.split_y_px);
    let max_y = select(i32(p.src.y) - 1, i32(p.split_y_px) - 1, p.split_y_px > 0u && u32(center.y) < p.split_y_px);
    let stride = max(vec2<i32>(1, 1), vec2<i32>(round(scale)));

    var zero_sad = 0.0;
    for (var sy: i32 = -1; sy <= 1; sy = sy + 1) {
        for (var sx: i32 = -1; sx <= 1; sx = sx + 1) {
            let off = vec2<i32>(sx, sy) * stride;
            zero_sad += abs(sample_luma_prev(center + off, min_y, max_y) - sample_luma_curr(center + off, min_y, max_y));
        }
    }

    var best_v = vec2<i32>(0, 0);
    var best_sad = zero_sad;
    if zero_sad > 0.025 {
        for (var vy: i32 = -5; vy <= 5; vy = vy + 1) {
            for (var vx: i32 = -5; vx <= 5; vx = vx + 1) {
                if vx == 0 && vy == 0 {
                    continue;
                }
                let dv = vec2<i32>(vx, vy) * stride;
                let half_dv = dv / 2;
                let rem_dv = dv - half_dv;
                var sad = 0.004 * f32(abs(vx) + abs(vy));
                for (var sy: i32 = -1; sy <= 1; sy = sy + 1) {
                    for (var sx: i32 = -1; sx <= 1; sx = sx + 1) {
                        let off = vec2<i32>(sx, sy) * stride;
                        let a = sample_luma_prev(center + off - half_dv, min_y, max_y);
                        let b = sample_luma_curr(center + off + rem_dv, min_y, max_y);
                        sad += abs(a - b);
                    }
                }
                if sad < best_sad {
                    best_sad = sad;
                    best_v = dv;
                }
            }
        }
    }
    flow_buf0[id.y * p.flow_dims.x + id.x] = vec4<f32>(f32(best_v.x), f32(best_v.y), best_sad / 9.0, zero_sad);
}

@compute @workgroup_size(8, 8)
fn main_flow_smooth(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= p.flow_dims) {
        return;
    }
    let scale_y = f32(p.src.y) / f32(p.flow_dims.y);
    let split_flow_y = select(0, i32(round(f32(p.split_y_px) / scale_y)), p.split_y_px > 0u);
    let min_y = select(0, split_flow_y, split_flow_y > 0 && i32(id.y) >= split_flow_y);
    let max_y = select(i32(p.flow_dims.y) - 1, split_flow_y - 1, split_flow_y > 0 && i32(id.y) < split_flow_y);

    let center = flow_buf0[id.y * p.flow_dims.x + id.x];
    var sum_v = vec2<f32>(0.0);
    var sum_sad = 0.0;
    var w_sum = 0.0;
    for (var oy: i32 = -1; oy <= 1; oy = oy + 1) {
        for (var ox: i32 = -1; ox <= 1; ox = ox + 1) {
            let nx = clamp(i32(id.x) + ox, 0, i32(p.flow_dims.x) - 1);
            let ny = clamp(i32(id.y) + oy, min_y, max_y);
            let nb = flow_buf0[u32(ny) * p.flow_dims.x + u32(nx)];
            let w = select(1.0, 2.0, ox == 0 && oy == 0) / (1.0 + nb.z * 12.0);
            sum_v += nb.xy * w;
            sum_sad += nb.z * w;
            w_sum += w;
        }
    }
    flow_buf1[id.y * p.flow_dims.x + id.x] = vec4<f32>(sum_v / max(w_sum, 1e-4), sum_sad / max(w_sum, 1e-4), center.w);
}

fn sample_flow_bilinear(uv: vec2<f32>) -> vec4<f32> {
    let fxy = uv * vec2<f32>(p.flow_dims) - 0.5;
    let base = vec2<i32>(floor(fxy));
    let f = fract(fxy);
    let mx = i32(p.flow_dims.x) - 1;
    let my = i32(p.flow_dims.y) - 1;
    let p00 = clamp(base, vec2<i32>(0), vec2<i32>(mx, my));
    let p10 = clamp(base + vec2<i32>(1, 0), vec2<i32>(0), vec2<i32>(mx, my));
    let p01 = clamp(base + vec2<i32>(0, 1), vec2<i32>(0), vec2<i32>(mx, my));
    let p11 = clamp(base + vec2<i32>(1, 1), vec2<i32>(0), vec2<i32>(mx, my));
    let v00 = flow_buf1[u32(p00.y) * p.flow_dims.x + u32(p00.x)];
    let v10 = flow_buf1[u32(p10.y) * p.flow_dims.x + u32(p10.x)];
    let v01 = flow_buf1[u32(p01.y) * p.flow_dims.x + u32(p01.x)];
    let v11 = flow_buf1[u32(p11.y) * p.flow_dims.x + u32(p11.x)];
    return mix(mix(v00, v10, f.x), mix(v01, v11, f.x), f.y);
}

@compute @workgroup_size(8, 8)
fn main_warp_present(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= p.dst) {
        return;
    }
    let alpha = f32(p.alpha_q16) / 65536.0;
    let pos = vec2<i32>(id.xy);
    let min_y = select(0, i32(p.split_y_px), p.split_y_px > 0u && id.y >= p.split_y_px);
    let max_y = select(i32(p.src.y) - 1, i32(p.split_y_px) - 1, p.split_y_px > 0u && id.y < p.split_y_px);

    if alpha >= 0.999 {
        var c = fetch_curr_clamped(pos, min_y, max_y);
        c = apply_retro_mask_wgsl(c, id.xy, p.dst);
        dst_pixels[id.y * p.dst.x + id.x] = pack4x8unorm(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
        return;
    }

    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(p.dst);
    let mv = sample_flow_bilinear(uv);
    let p_prev = vec2<f32>(id.xy) - mv.xy * alpha;
    let p_curr = vec2<f32>(id.xy) + mv.xy * (1.0 - alpha);
    let c_prev = sample_prev_bilinear(p_prev, min_y, max_y);
    let c_curr = sample_curr_bilinear(p_curr, min_y, max_y);
    let warped = mix(c_prev, c_curr, alpha);

    let occ = length(c_prev - c_curr);
    var out_rgb = warped;
    if occ > 0.28 && dot(mv.xy, mv.xy) >= 2.25 {
        let fail_mix = smoothstep(0.28, 0.50, occ);
        let crisp = select(fetch_prev_clamped(pos, min_y, max_y), fetch_curr_clamped(pos, min_y, max_y), alpha >= 0.5);
        out_rgb = mix(out_rgb, crisp, fail_mix);
    }
    out_rgb = apply_retro_mask_wgsl(out_rgb, id.xy, p.dst);
    dst_pixels[id.y * p.dst.x + id.x] = pack4x8unorm(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
