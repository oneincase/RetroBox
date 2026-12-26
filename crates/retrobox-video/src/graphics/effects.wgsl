// Shared by the display and enhancement pipelines, before final packing.
fn display_effect(rgb: vec3<f32>, gid: vec2<u32>, dst: vec2<u32>, vis: vec2<u32>, effect: u32, strength: u32) -> vec3<f32> {
    let a = f32(min(strength, 100u)) * 0.01;
    if effect == 4u || effect == 5u {
        let c = floor(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0 + 0.5);
        let y = dot(c, vec3<f32>(299.0, 587.0, 114.0));
        var tint = vec3<f32>(1.0, 0.72, 0.30) * (y / 1000.0);
        if effect == 4u {
            tint = vec3<f32>(15.0, 56.0, 15.0);
            if y >= 191250.0 { tint = vec3<f32>(155.0, 188.0, 15.0); }
            else if y >= 127500.0 { tint = vec3<f32>(139.0, 172.0, 15.0); }
            else if y >= 63750.0 { tint = vec3<f32>(48.0, 98.0, 48.0); }
        }
        return mix(rgb, tint / 255.0, a);
    }
    let scale = vec2<f32>(dst) / vec2<f32>(vis);
    let amount = a * smoothstep(2.0, 3.0, min(scale.x, scale.y));
    var channel = (gid.x + gid.y % 2u) % 3u;
    var gap = 0.0;
    if effect == 7u {
        channel = ((2u * gid.x + 1u) * vis.x * 3u / (2u * dst.x)) % 3u;
        let fy = fract((f32(gid.y) + 0.5) * f32(vis.y) / f32(dst.y));
        gap = smoothstep(0.65, 1.0, fy);
    }
    let mask = select(vec3<f32>(0.55), vec3<f32>(0.0), vec3<u32>(channel) == vec3<u32>(0u, 1u, 2u));
    return rgb * (1.0 - amount * (mask + 0.35 * gap));
}
