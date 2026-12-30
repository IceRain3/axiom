// The last picture of a view for the reflections in the next one: half as
// large, light without an upper end, and smaller and smaller ones of it.
struct Taking {
    // Where the view begins on the picture; 1 when it has a tone curve.
    corner: vec4<f32>,
}
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> taking: Taking;
@group(0) @binding(3) var view_depth: texture_depth_2d_array;

@vertex
fn vs_all(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

// Alpha: how much of it is the world. What is drawn over the world is left
// out: it hides there what others reflect.
@fragment
fn fs_take(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(view_depth));
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < 4; i += 1) {
        let own = min(vec2<i32>(at.xy) * 2 + vec2<i32>(i % 2, i / 2), size - 1);
        if textureLoad(view_depth, own, 1, 0) < 1.0 {
            continue;
        }
        var color = textureLoad(source, own + vec2<i32>(taking.corner.xy), 0).rgb;
        // Behind everything is the sky, which has no curve.
        if taking.corner.z > 0.5 && textureLoad(view_depth, own, 0, 0) < 1.0 {
            color = color / max(vec3<f32>(1.0) - color, vec3<f32>(0.06));
        }
        // One very bright point would flicker in all it is mixed into.
        sum += vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(16.0)), 1.0);
    }
    return sum * 0.25;
}

@fragment
fn fs_shrink(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let middle = at.xy * 2.0 * texel;
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < 4; i += 1) {
        let side = vec2<f32>(f32(i % 2), f32(i / 2)) * 2.0 - 1.0;
        sum += textureSampleLevel(source, linear_sampler, middle + side * texel, 0.0);
    }
    return sum * 0.25;
}
