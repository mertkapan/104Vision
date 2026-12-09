// GPU counterpart of vision-dr's radius-2 triangle blur and bounded luma detail boost.
struct Params { size: vec2<f32>, amount: f32, radius: f32 };
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba32float, write>;
@group(0) @binding(2) var<uniform> params: Params;

fn luma(p: vec4<f32>) -> f32 { return 0.2126 * p.r + 0.7152 * p.g + 0.0722 * p.b; }
fn sample_luma(x: i32, y: i32) -> f32 {
    let px = clamp(x, 0, i32(params.size.x) - 1);
    let py = clamp(y, 0, i32(params.size.y) - 1);
    return luma(textureLoad(src, vec2<i32>(px, py), 0));
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u32(params.size.x) || gid.y >= u32(params.size.y)) { return; }
    let x = i32(gid.x); let y = i32(gid.y);
    let p = textureLoad(src, vec2<i32>(x, y), 0);
    let l = luma(p);
    var blur = 0.0;
    for (var dy = -2; dy <= 2; dy++) {
        let wy = f32(3 - abs(dy));
        for (var dx = -2; dx <= 2; dx++) {
            let wx = f32(3 - abs(dx));
            blur += sample_luma(x + dx, y + dy) * wx * wy;
        }
    }
    blur /= 81.0;
    var lo = 1.0e9; var hi = -1.0e9;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let value = sample_luma(x + dx, y + dy);
            lo = min(lo, value); hi = max(hi, value);
        }
    }
    let contrast = clamp(hi - lo, 0.0, 1.0);
    let mask = contrast / (0.03 + 4.0 * contrast);
    let output_luma = clamp(l + (l - blur) * params.amount * (0.25 + 0.75 * mask), lo, hi);
    var ratio = 1.0;
    if (l > 1.0e-4) { ratio = clamp(output_luma / l, 0.5, 2.0); }
    textureStore(dst, vec2<i32>(x, y), vec4<f32>(clamp(p.rgb * ratio, vec3<f32>(0.0), vec3<f32>(1.0)), p.a));
}
