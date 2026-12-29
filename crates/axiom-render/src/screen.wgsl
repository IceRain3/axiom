// Screen-space UI over the finished (post-processed) image.
struct Screen {
    // viewport width, height, 1 when the target encodes sRGB itself
    params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> screen: Screen;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;
// Only where this one is; white when there is none.
@group(2) @binding(0) var mask: texture_2d<f32>;
@group(2) @binding(1) var mask_sampler: sampler;

struct VertexIn {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mask: vec2<f32>,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) mask: vec2<f32>,
}

@vertex
fn vs_screen(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let ndc = in.position / screen.params.xy * 2.0 - vec2<f32>(1.0, 1.0);
    out.clip = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.mask = in.mask;
    return out;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs_screen(in: VertexOut) -> @location(0) vec4<f32> {
    // Effect textures sample as linear colour.
    let texel = textureSample(image, image_sampler, in.uv);
    let rgb = to_linear(clamp(in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0))) * texel.rgb;
    let there = textureSample(mask, mask_sampler, in.mask).a;
    let inside = all(in.mask >= vec2<f32>(0.0)) && all(in.mask <= vec2<f32>(1.0));
    let alpha = clamp(in.color.a * texel.a, 0.0, 1.0) * select(0.0, there, inside);
    if screen.params.z > 0.5 {
        return vec4<f32>(rgb, alpha);
    }
    return vec4<f32>(to_srgb(rgb), alpha);
}
