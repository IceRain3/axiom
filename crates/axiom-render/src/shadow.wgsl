struct ShadowCamera {
    view_projection: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> light: ShadowCamera;

@vertex
fn vs_shadow(
    @location(0) position: vec3<f32>,
    @location(2) a: vec4<f32>,
    @location(3) b: vec4<f32>,
    @location(4) c: vec4<f32>,
    @location(5) d: vec4<f32>,
    @location(6) color: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    return light.view_projection * mat4x4<f32>(a, b, c, d) * vec4<f32>(position, 1.0);
}

// Materials with holes let the light through them.
struct Material {
    parameters: vec4<f32>,
    emissive: vec4<f32>,
    sides: vec4<f32>,
    values: vec4<f32>,
    uv: vec4<f32>,
    maps: vec4<f32>,
}
@group(1) @binding(0) var base_color: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;

struct CutoutOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_cutout(
    @location(0) position: vec3<f32>,
    @location(7) uv: vec2<f32>,
    @location(2) a: vec4<f32>,
    @location(3) b: vec4<f32>,
    @location(4) c: vec4<f32>,
    @location(5) d: vec4<f32>,
) -> CutoutOut {
    var out: CutoutOut;
    out.position = light.view_projection * mat4x4<f32>(a, b, c, d) * vec4<f32>(position, 1.0);
    out.uv = uv * material.uv.xy + material.uv.zw;
    return out;
}

@fragment
fn fs_cutout(in: CutoutOut) {
    let alpha = textureSample(base_color, base_sampler, in.uv).a * material.sides.z;
    if alpha < material.sides.w {
        discard;
    }
}
