// Shared by effects.wgsl and vfx.wgsl (concatenated in front of them).
struct EffectCamera {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // x, y, width, height of the viewport in pixels.
    viewport: vec4<f32>,
    // The fog: its colour and kind, then density, start and end.
    fog: vec4<f32>,
    fog_shape: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: EffectCamera;

// How much of the fog's colour there is so far away (axiom_core::fog).
fn fog_share(distance: f32) -> f32 {
    let thick = distance * camera.fog_shape.x;
    if camera.fog.a < 0.5 {
        return 0.0;
    } else if camera.fog.a < 1.5 {
        let room = max(camera.fog_shape.z - camera.fog_shape.y, 1e-3);
        return clamp((distance - camera.fog_shape.y) / room, 0.0, 1.0);
    } else if camera.fog.a < 2.5 {
        return 1.0 - exp(-thick);
    }
    return 1.0 - exp(-thick * thick);
}

struct EffectOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) shape: f32,
}

// Coverage of a fragment by shape (see axiom_render::effects::shape).
fn shape_alpha(shape: f32, uv: vec2<f32>) -> f32 {
    let p = uv * 2.0 - vec2<f32>(1.0);
    let r = length(p);
    if shape < 0.5 {
        return 1.0;
    }
    if shape < 1.5 {
        // Glow: a bright core with a long soft tail.
        let g = clamp(1.0 - r, 0.0, 1.0);
        return g * g * (0.35 + 0.65 * g);
    }
    if shape < 2.5 {
        let edge = 1.0 - abs(uv.y * 2.0 - 1.0);
        return smoothstep(0.0, 0.7, edge);
    }
    if shape < 3.5 {
        return clamp(1.0 - abs(r - 0.82) / 0.1, 0.0, 1.0);
    }
    return (1.0 - smoothstep(0.7, 1.0, r)) * (0.55 + 0.45 * r);
}

@fragment
fn fs_effect(input: EffectOut) -> @location(0) vec4<f32> {
    let alpha = shape_alpha(input.shape, input.uv) * input.color.a;
    if alpha <= 0.002 {
        discard;
    }
    return vec4<f32>(input.color.rgb, alpha);
}
