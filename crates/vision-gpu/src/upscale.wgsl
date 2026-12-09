// 104Vision SR — GPU compute çekirdeği.
// Catmull-Rom yeniden örnekleme + yerel min/max sınırlı adaptif kenar iyileştirme.
// Tüm örneklemeler textureLoad ile yapılır (Rgba32Float filtrelenebilir değildir).

struct Params {
    size: vec4<f32>,   // dst_w, dst_h, src_w, src_h
    extra: vec4<f32>,  // scale_x, scale_y, amount, tolerance
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba32float, write>;
@group(0) @binding(2) var<uniform> params: Params;

fn catmull_rom(x: f32) -> f32 {
    let a = abs(x);
    if (a < 1.0) {
        return 1.5 * a * a * a - 2.5 * a * a + 1.0;
    } else if (a < 2.0) {
        return -0.5 * a * a * a + 2.5 * a * a - 4.0 * a + 2.0;
    }
    return 0.0;
}

fn load_px(x: i32, y: i32, w: i32, h: i32) -> vec4<f32> {
    let cx = clamp(x, 0, w - 1);
    let cy = clamp(y, 0, h - 1);
    return textureLoad(src, vec2<i32>(cx, cy), 0);
}

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dw = u32(params.size.x);
    let dh = u32(params.size.y);
    if (gid.x >= dw || gid.y >= dh) {
        return;
    }
    let sw = i32(params.size.z);
    let sh = i32(params.size.w);

    // Catmull-Rom örnekleme merkezi ve ağırlıkları
    let scale = vec2<f32>(params.extra.x, params.extra.y);
    let center = (vec2<f32>(f32(gid.x), f32(gid.y)) + 0.5) * scale - 0.5;
    let base = floor(center);

    var acc = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var j: i32 = -1; j <= 2; j = j + 1) {
        for (var i: i32 = -1; i <= 2; i = i + 1) {
            let p = vec2<i32>(i32(base.x) + i, i32(base.y) + j);
            let w = catmull_rom(center.x - f32(p.x)) * catmull_rom(center.y - f32(p.y));
            acc = acc + load_px(p.x, p.y, sw, sh) * w;
            wsum = wsum + w;
        }
    }
    let bicubic = acc / max(wsum, 0.0001);

    let amount = params.extra.z;
    if (amount <= 0.0) {
        textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), bicubic);
        return;
    }

    // Adaptif iyileştirme: yerel 3x3 min/max aralığına sınırla
    let tol = params.extra.w;
    var lo = vec3<f32>(1.0e9);
    var hi = vec3<f32>(-1.0e9);
    var sum = vec3<f32>(0.0);
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            // Neighborhood lives in the source texture. Using destination pixel
            // coordinates here reads out of bounds for any upscale ratio > 1.
            let p = load_px(i32(base.x) + dx, i32(base.y) + dy, sw, sh);
            lo = min(lo, p.xyz);
            hi = max(hi, p.xyz);
            sum = sum + p.xyz;
        }
    }
    let blur = sum / 9.0;
    let detail = bicubic.xyz - blur;
    let contrast = clamp(hi - lo, vec3<f32>(0.0), vec3<f32>(1.0));
    let mask = contrast / (vec3<f32>(0.02) + contrast * 4.0);
    let gain = amount * (0.15 + 0.85 * mask);
    var rgb = bicubic.xyz + detail * gain;
    rgb = clamp(rgb, clamp(lo - tol, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(hi + tol, vec3<f32>(0.0), vec3<f32>(1.0)));

    textureStore(dst, vec2<i32>(i32(gid.x), i32(gid.y)), vec4<f32>(rgb, bicubic.w));
}
