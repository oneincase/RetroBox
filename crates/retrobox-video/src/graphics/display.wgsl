// Source pixels have already been rotated. Coordinates here refer to the visible image.
struct Params {
    src: vec2<u32>, dst: vec2<u32>,
    mode: u32, strength: u32, linear: u32, crop: u32,
}
@group(0) @binding(0) var<storage, read> pixels: array<u32>;
@group(0) @binding(1) var<storage, read_write> output_pixels: array<u32>;
@group(0) @binding(2) var<uniform> p: Params;

fn sample_at(pos: vec2<i32>) -> vec3<f32> {
    let q = vec2<u32>(clamp(pos, vec2<i32>(0), vec2<i32>(p.src) - 1));
    return unpack4x8unorm(pixels[q.y * p.src.x + q.x]).rgb;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= p.dst) { return; }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(p.dst);
    let visible = vec2<f32>(p.src - 2u * p.crop);
    let xy = uv * visible + f32(p.crop);
    var c = sample_at(vec2<i32>(xy));
    if p.linear != 0u {
        let base = vec2<i32>(floor(xy - 0.5));
        let f = fract(xy - 0.5);
        c = mix(mix(sample_at(base), sample_at(base + vec2<i32>(1,0)), f.x),
                mix(sample_at(base + vec2<i32>(0,1)), sample_at(base + vec2<i32>(1,1)), f.x), f.y);
    }
    let scale = vec2<f32>(p.dst) / visible;
    let amount = f32(p.strength) * 0.01 * smoothstep(1.0, 2.0, scale.y);
    let edge = abs(fract(xy) * 2.0 - 1.0);
    if p.mode == 1u {
        c *= 1.0 - amount * smoothstep(0.48, 1.0, fract(xy.y));
    } else if p.mode == 2u {
        let beam = 0.5 + 0.5 * cos(6.2831853 * xy.y);
        let corner = dot(uv - 0.5, uv - 0.5);
        let mask = 0.5 + 0.5 * cos(2.094395 * (vec3<f32>(f32(id.x)) - vec3<f32>(0,1,2)));
        c *= (1.0 - amount * (0.55 * beam + 0.45 * corner)) * (1.0 - 0.20 * amount * (1.0 - mask));
    } else if p.mode == 3u {
        c *= 1.0 - amount * smoothstep(0.55, 1.0, max(edge.x,edge.y)) * smoothstep(1.5,3.0,min(scale.x,scale.y));
    } else if p.mode >= 4u && p.mode <= 7u {
        c = display_effect(c, id.xy, p.dst, vec2<u32>(visible), p.mode, p.strength);
    } else if p.mode == 99u {
        c = 1.0 - c;
    }
    output_pixels[id.y * p.dst.x + id.x] = pack4x8unorm(vec4<f32>(c, 1.0));
}
