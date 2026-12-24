// 通用画质增强 WGSL Compute 着色器：
// mode = 0: 双线性 + RCAS 锐化
// mode = 1: 2D 像素边缘感知超分 (PixelArt)
// mode = 2: 边缘自适应空间超分 (EASU-style 12-tap + RCAS 抗振铃锐化)
// mode = 3: 双向块匹配光流插帧 (MCFI，带双屏 split_y 防越界)

struct EnhanceParams {
    src: vec2<u32>,
    dst: vec2<u32>,
    mode: u32,
    sharpness: u32,
    alpha_q16: u32,
    split_y_px: u32,
}

@group(0) @binding(0) var<storage, read> src_curr: array<u32>;
@group(0) @binding(1) var<storage, read> src_prev: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst_pixels: array<u32>;
@group(0) @binding(3) var<uniform> p: EnhanceParams;

fn fetch_curr(pos: vec2<i32>) -> vec3<f32> {
    let q = vec2<u32>(clamp(pos, vec2<i32>(0), vec2<i32>(p.src) - 1));
    return unpack4x8unorm(src_curr[q.y * p.src.x + q.x]).rgb;
}

fn fetch_prev_clamped(pos: vec2<i32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let q = vec2<u32>(
        clamp(pos.x, 0, i32(p.src.x) - 1),
        clamp(pos.y, min_y, max_y),
    );
    return unpack4x8unorm(src_prev[q.y * p.src.x + q.x]).rgb;
}

fn fetch_curr_clamped(pos: vec2<i32>, min_y: i32, max_y: i32) -> vec3<f32> {
    let q = vec2<u32>(
        clamp(pos.x, 0, i32(p.src.x) - 1),
        clamp(pos.y, min_y, max_y),
    );
    return unpack4x8unorm(src_curr[q.y * p.src.x + q.x]).rgb;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

fn color_dist(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = abs(a - b);
    return max(d.r, max(d.g, d.b));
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

    // Scale2x/EPX 规则 + RGB 色距判定：仅对真正 45° 台阶角部做抗锯齿，保护 1px 细笔画、棋盘格与同亮度异色边界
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

fn easu_spatial(xy: vec2<f32>) -> vec3<f32> {
    let base = vec2<i32>(floor(xy - 0.5));
    let f = fract(xy - 0.5);

    // 4 近邻包围盒用于防振铃钳位
    let c00 = fetch_curr(base);
    let c10 = fetch_curr(base + vec2<i32>(1, 0));
    let c01 = fetch_curr(base + vec2<i32>(0, 1));
    let c11 = fetch_curr(base + vec2<i32>(1, 1));
    let min4 = min(min(c00, c10), min(c01, c11));
    let max4 = max(max(c00, c10), max(c01, c11));

    // 估算局部方向梯度，沿边缘拉长采样核
    let gx = (luma(c10) - luma(c00)) + (luma(c11) - luma(c01));
    let gy = (luma(c01) - luma(c00)) + (luma(c11) - luma(c10));
    let glen = sqrt(gx * gx + gy * gy) + 1e-4;
    let dir = vec2<f32>(-gy / glen, gx / glen);
    let edge_strength = clamp(glen * 1.8, 0.0, 1.0);

    // 12-tap 十字+对角加权核
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var oy: i32 = -1; oy <= 2; oy = oy + 1) {
        for (var ox: i32 = -1; ox <= 2; ox = ox + 1) {
            if (ox == -1 || ox == 2) && (oy == -1 || oy == 2) {
                continue;
            }
            let dp = vec2<f32>(f32(ox) - f.x, f32(oy) - f.y);
            let proj = dot(dp, dir);
            let perp = dot(dp, vec2<f32>(-dir.y, dir.x));
            let stretch = 1.0 + edge_strength * 0.65;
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

fn mcfi_interpolate(id: vec2<i32>) -> vec3<f32> {
    let alpha = f32(p.alpha_q16) / 65536.0;
    let min_y = select(0, i32(p.split_y_px), p.split_y_px > 0u && u32(id.y) >= p.split_y_px);
    let max_y = select(i32(p.src.y) - 1, i32(p.split_y_px) - 1, p.split_y_px > 0u && u32(id.y) < p.split_y_px);

    let step = select(1, 2, p.src.x > 640u);
    var best_v = vec2<i32>(0, 0);
    var best_sad = 1e9;
    var zero_sad = 0.0;

    for (var sy: i32 = -1; sy <= 1; sy = sy + 1) {
        for (var sx: i32 = -1; sx <= 1; sx = sx + 1) {
            let a = fetch_prev_clamped(id + vec2<i32>(sx, sy), min_y, max_y);
            let b = fetch_curr_clamped(id + vec2<i32>(sx, sy), min_y, max_y);
            zero_sad += abs(luma(a) - luma(b));
        }
    }
    best_sad = zero_sad;

    if zero_sad > 0.04 {
        for (var vy: i32 = -4; vy <= 4; vy = vy + 1) {
            for (var vx: i32 = -4; vx <= 4; vx = vx + 1) {
                if vx == 0 && vy == 0 {
                    continue;
                }
                let dv = vec2<i32>(vx * step, vy * step);
                var sad = 0.008 * f32(abs(vx) + abs(vy));
                for (var sy: i32 = -1; sy <= 1; sy = sy + 1) {
                    for (var sx: i32 = -1; sx <= 1; sx = sx + 1) {
                        let p0 = id + vec2<i32>(sx, sy) - vec2<i32>(round(vec2<f32>(dv) * alpha));
                        let p1 = id + vec2<i32>(sx, sy) + vec2<i32>(round(vec2<f32>(dv) * (1.0 - alpha)));
                        let a = fetch_prev_clamped(p0, min_y, max_y);
                        let b = fetch_curr_clamped(p1, min_y, max_y);
                        sad += abs(luma(a) - luma(b));
                    }
                }
                if sad < best_sad {
                    best_sad = sad;
                    best_v = dv;
                }
            }
        }
    }

    let p_prev = vec2<f32>(id) - vec2<f32>(best_v) * alpha;
    let p_curr = vec2<f32>(id) + vec2<f32>(best_v) * (1.0 - alpha);
    let c_prev = fetch_prev_clamped(vec2<i32>(round(p_prev)), min_y, max_y);
    let c_curr = fetch_curr_clamped(vec2<i32>(round(p_curr)), min_y, max_y);
    let warped = mix(c_prev, c_curr, alpha);

    // 残差过大时抑制伪影，退回静态位置稳健混合
    let conf = 1.0 - smoothstep(0.35, 1.45, best_sad / 9.0);
    let fallback = mix(fetch_prev_clamped(id, min_y, max_y), fetch_curr_clamped(id, min_y, max_y), alpha);
    return mix(fallback, warped, conf);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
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
        c = apply_rcas(easu_spatial(xy), xy, sharp);
    } else if p.mode == 3u {
        c = mcfi_interpolate(vec2<i32>(id.xy));
    } else {
        c = apply_rcas(sample_bilinear(xy), xy, sharp);
    }

    dst_pixels[id.y * p.dst.x + id.x] = pack4x8unorm(vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
