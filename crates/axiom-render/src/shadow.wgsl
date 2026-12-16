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
    // Unlit effects (alpha 2, UNLIT in scene3d.rs) and renderers that cast
    // no shadow (3 and 5) go outside the clip volume.
    let flag = round(color.a);
    if flag == 2.0 || flag == 3.0 || flag == 5.0 {
        return vec4<f32>(0.0, 0.0, -2.0, 1.0);
    }
    return light.view_projection * mat4x4<f32>(a, b, c, d) * vec4<f32>(position, 1.0);
}
