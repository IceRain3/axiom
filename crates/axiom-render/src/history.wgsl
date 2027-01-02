// The last picture of a view for the reflections in the next one: half as
// large, light without an upper end, and smaller and smaller ones of it.
struct Taking {
    // Where the view begins on the picture; 1 when it has a tone curve.
    corner: vec4<f32>,
    // How large the view is.
    size: vec4<f32>,
    // How the depth goes with the way ahead (reflect.wgsl); 1 when the camera is orthographic.
    depth: vec4<f32>,
}
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> taking: Taking;
@group(0) @binding(3) var view_depth: texture_depth_2d;

@vertex
fn vs_all(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

struct Taken {
    @location(0) light: vec4<f32>,
    // What very bright places have above others, and how bright that is times
    // one over how far ahead it is.
    @location(1) glare: vec4<f32>,
}

// The smallest level of the picture before.
@group(0) @binding(5) var before: texture_2d<f32>;

// Brighter than this is glare: some times as bright as the picture is on the
// whole, as an eye would find it.
fn glare_from() -> f32 {
    let size = min(vec2<i32>(textureDimensions(before)), vec2<i32>(4));
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < size.x * size.y; i += 1) {
        sum += textureLoad(before, vec2<i32>(i % size.x, i / size.x), 0);
    }
    if sum.a < 1e-3 {
        return 2.0;
    }
    return clamp(dot(sum.rgb / sum.a, vec3<f32>(1.0)) * 1.5, 0.1, 4.0);
}

// Alpha: how much of it is the world. What is drawn over the world is left
// out: it hides there what others reflect.
@fragment
fn fs_take(@builtin(position) at: vec4<f32>) -> Taken {
    let size = vec2<i32>(taking.size.xy);
    var sum = vec4<f32>(0.0);
    var glare = vec4<f32>(0.0);
    let usual = glare_from();
    for (var i = 0; i < 4; i += 1) {
        let own = min(vec2<i32>(at.xy) * 2 + vec2<i32>(i % 2, i / 2), size - 1);
        let place = own + vec2<i32>(taking.corner.xy);
        let depth = textureLoad(view_depth, place, 0);
        if depth >= 0.99 {
            continue;
        }
        var color = textureLoad(source, place, 0).rgb;
        // Behind everything is the sky, which has no curve.
        if taking.corner.z > 0.5 && depth > 0.0 {
            color = color / max(vec3<f32>(1.0) - color, vec3<f32>(0.06));
        }
        // One very bright point would flicker in all it is mixed into.
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(64.0));
        sum += vec4<f32>(color, 1.0);
        let peak = max(color.r, max(color.g, color.b));
        if peak > usual && depth > 0.0 && taking.depth.z < 0.5 {
            let more = color * (peak - usual) / peak;
            let ahead = max(taking.depth.y / max(depth - taking.depth.x, 1e-9), 0.05);
            glare += vec4<f32>(more, dot(more, vec3<f32>(1.0)) / ahead);
        }
    }
    return Taken(sum * 0.25, glare * 0.25);
}

@group(0) @binding(4) var source_glare: texture_2d<f32>;

@fragment
fn fs_shrink(@builtin(position) at: vec4<f32>) -> Taken {
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    let middle = at.xy * 2.0 * texel;
    var sum = vec4<f32>(0.0);
    var glare = vec4<f32>(0.0);
    for (var i = 0; i < 4; i += 1) {
        let side = vec2<f32>(f32(i % 2), f32(i / 2)) * 2.0 - 1.0;
        sum += textureSampleLevel(source, linear_sampler, middle + side * texel, 0.0);
        glare += textureSampleLevel(source_glare, linear_sampler, middle + side * texel, 0.0);
    }
    return Taken(sum * 0.25, glare * 0.25);
}
