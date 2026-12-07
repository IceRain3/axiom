struct Settings {
    // exposure multiplier, scene-linear bloom threshold, strength, manual sRGB encoding
    params: vec4<f32>,
}
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var glow: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> settings: Settings;

struct ScreenVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_screen(@builtin(vertex_index) index: u32) -> ScreenVertex {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: ScreenVertex;
    out.uv = uv;
    out.clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return out;
}

fn sample_source(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
}

fn bright(uv: vec2<f32>) -> vec3<f32> {
    let rgb = max(sample_source(uv), vec3<f32>(0.0));
    let peak = max(rgb.r, max(rgb.g, rgb.b));
    return rgb * max(peak - settings.params.y, 0.0) / max(peak, 1e-5);
}

@fragment
fn fs_bright(in: ScreenVertex) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let value = (
        bright(in.uv + texel * vec2<f32>(-1.0, -1.0)) +
        bright(in.uv + texel * vec2<f32>( 1.0, -1.0)) +
        bright(in.uv + texel * vec2<f32>(-1.0,  1.0)) +
        bright(in.uv + texel * vec2<f32>( 1.0,  1.0))
    ) * 0.25;
    return vec4<f32>(value, 1.0);
}

fn blur(uv: vec2<f32>, axis: vec2<f32>) -> vec3<f32> {
    let step = axis / vec2<f32>(textureDimensions(source));
    var value = sample_source(uv) * 0.227027;
    value += (sample_source(uv + step) + sample_source(uv - step)) * 0.1945946;
    value += (sample_source(uv + step * 2.0) + sample_source(uv - step * 2.0)) * 0.1216216;
    value += (sample_source(uv + step * 3.0) + sample_source(uv - step * 3.0)) * 0.054054;
    value += (sample_source(uv + step * 4.0) + sample_source(uv - step * 4.0)) * 0.016216;
    return value;
}

@fragment
fn fs_blur_x(in: ScreenVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(blur(in.uv, vec2<f32>(1.0, 0.0)), 1.0);
}

@fragment
fn fs_blur_y(in: ScreenVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(blur(in.uv, vec2<f32>(0.0, 1.0)), 1.0);
}

@fragment
fn fs_composite(in: ScreenVertex) -> @location(0) vec4<f32> {
    var rgb = max(sample_source(in.uv), vec3<f32>(0.0));
    if settings.params.z > 0.0 {
        rgb += textureSampleLevel(glow, linear_sampler, in.uv, 0.0).rgb * settings.params.z;
    }
    rgb *= settings.params.x;
    var mapped = rgb / (vec3<f32>(1.0) + rgb);
    if settings.params.w > 0.5 {
        mapped = select(
            1.055 * pow(mapped, vec3<f32>(1.0 / 2.4)) - 0.055,
            mapped * 12.92,
            mapped <= vec3<f32>(0.0031308)
        );
    }
    return vec4<f32>(mapped, 1.0);
}
