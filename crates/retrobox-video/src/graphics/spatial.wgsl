// Final-output pass. The clean input may be either a scaled keyframe or an interpolated frame.
struct Params { size: vec2<u32>, mode: u32, strength: u32, visible: vec2<u32>, step_us: u32, phase_us: u32, rects: array<vec4<u32>,3> }
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

var<private> rect: vec4<u32>;
var<private> center: vec2<u32>;
fn inside(r: vec4<u32>, q: vec2<u32>) -> bool {
    return all(q >= r.xy) && all(q < r.zw);
}
fn fetch(pos: vec2<i32>) -> vec3<f32> {
    var q = vec2<u32>(clamp(pos, vec2<i32>(rect.xy), vec2<i32>(rect.zw) - 1));
    if any(rect != p.rects[0]) && inside(p.rects[0], q) { q = center; }
    return unpack4x8unorm(src[q.y * p.size.x + q.x]).rgb;
}
fn luma(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.299, 0.587, 0.114)); }

fn noise_hash(n: u32) -> u32 {
    let a = (n ^ (n >> 16u)) * 0x7feb352du;
    let b = (a ^ (a >> 15u)) * 0x846ca68bu;
    return b ^ (b >> 16u);
}

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if any(gid.xy >= p.size) { return; }
    center = gid.xy;
    for (var i=0u; i<3u; i++) {
        if inside(p.rects[i], center) { rect = p.rects[i]; break; }
    }
    if rect.z == 0u {
        let index = gid.y*p.size.x+gid.x;
        dst[index] = src[index];
        return;
    }
    let pos = vec2<i32>(gid.xy);
    let size = vec2<f32>(p.size);
    let uv = (vec2<f32>(gid.xy) + 0.5) / size;
    let a = f32(min(p.strength,100u)) * 0.01;
    let c = fetch(pos);
    var out = c;
    if p.mode == 13u {
        let seed = noise_hash(p.phase_us / 16667u ^ ((gid.y / 3u) * 131u));
        let shift = i32(seed % 5u) - 2;
        let grain = (f32(noise_hash(seed ^ gid.x ^ (gid.y * 719u)) & 255u) - 127.5) * (0.16/255.0);
        let q = pos + vec2<i32>(shift, 0);
        let tape = vec3<f32>(fetch(q - vec2<i32>(1,0)).r, fetch(q).g, fetch(q + vec2<i32>(1,0)).b);
        out = mix(c, tape + grain, a);
    } else if p.mode == 11u || p.mode == 12u {
        // Each invocation only reads its own previous output pixel.
        if p.step_us > 0u {
            let h = unpack4x8unorm(dst[gid.y * p.size.x + gid.x]).rgb;
            let dt = f32(p.step_us - 1u) / a;
            if p.step_us == 1u {
                out = h;
            } else if p.mode == 11u {
                let tau = select(vec3<f32>(48000.0), vec3<f32>(92000.0), c < h);
                let diff = abs(c-h);
                out = h + sign(c-h) * min(diff, max(vec3<f32>(1.0/255.0), diff * (1.0-exp(-dt/tau))));
            } else {
                let decay = exp(-dt / vec3<f32>(75000.0,115000.0,55000.0));
                out = max(c,min(h * decay,h - 1.0/255.0));
            }
        }
    } else if p.mode == 8u {
        var glow = vec3<f32>(0.0);
        for (var j = -1; j <= 1; j++) {
            for (var i = -1; i <= 1; i++) {
                let v = fetch(pos + vec2<i32>(i,j));
                let weight = f32((2-abs(i)) * (2-abs(j))) / 16.0;
                glow += weight * v * smoothstep(0.45, 0.9, luma(v));
            }
        }
        let gate = smoothstep(1.0, 2.0, size.y / f32(p.visible.y));
        let scan = gate * smoothstep(0.45, 1.0, fract(uv.y * f32(p.visible.y)));
        out = c * (1.0 - 0.36 * a * scan) + (1.0 - c) * glow * (0.95 * a);
    } else if p.mode == 9u {
        var chroma = vec3<f32>(0.0);
        for (var i = -2; i <= 2; i++) {
            let v = fetch(pos + vec2<i32>(i,0));
            let weight = f32(3-abs(i)-min(i,0)) / 12.0;
            chroma += weight * (v - luma(v));
        }
        out = mix(c, luma(c) + chroma, a);
    } else {
        let extent = vec2<f32>(rect.zw - rect.xy);
        let q = (vec2<f32>(center - rect.xy)+0.5)/extent * 2.0 - 1.0;
        let r2 = dot(q,q);
        let warped = 0.5 + q * (0.5 + 0.045 * a * r2);
        if any(warped < vec2<f32>(0.0)) || any(warped > vec2<f32>(1.0)) {
            out = vec3<f32>(0.0);
        } else {
            let xy = vec2<f32>(rect.xy) + warped * extent - 0.5;
            let b = vec2<i32>(floor(xy));
            let f = fract(xy);
            let top = mix(fetch(b), fetch(b + vec2<i32>(1,0)), f.x);
            let bottom = mix(fetch(b + vec2<i32>(0,1)), fetch(b + vec2<i32>(1,1)), f.x);
            out = mix(top, bottom, f.y) * (1.0 - 0.2 * a * r2);
        }
    }
    dst[gid.y * p.size.x + gid.x] = pack4x8unorm(vec4<f32>(out,1.0));
}
