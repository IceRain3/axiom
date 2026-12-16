// Textured sprites (Billboard and Sprite Shape Renderers) clipped by
// Sprite Masks. effects_common.wgsl is prepended. A vertex's `shape` is the
// mask interaction (0 none, 1 visible inside, 2 visible outside), plus 4
// when its uv repeats.
struct SpriteOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) shape: f32,
    @location(3) world: vec3<f32>,
}

struct Mask {
    world_to_mask: mat4x4<f32>,
    // x: 1 for an ellipse.
    params: vec4<f32>,
}

struct Masks {
    count: vec4<u32>,
    masks: array<Mask, 8>,
}

@group(1) @binding(0) var sprite_texture: texture_2d<f32>;
@group(1) @binding(1) var sprite_sampler: sampler;
@group(2) @binding(0) var<uniform> masks: Masks;

@vertex
fn vs_sprite(
    @location(0) position: vec3<f32>,
    @location(1) shape: f32,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
) -> SpriteOut {
    var out: SpriteOut;
    out.clip = camera.view_projection * vec4<f32>(position, 1.0);
    out.color = color;
    out.uv = uv;
    out.shape = shape;
    out.world = position;
    return out;
}

fn inside_masks(world: vec3<f32>) -> bool {
    for (var i = 0u; i < min(masks.count.x, 8u); i += 1u) {
        let local = (masks.masks[i].world_to_mask * vec4<f32>(world, 1.0)).xy;
        if masks.masks[i].params.x > 0.5 {
            if length(local * 2.0) <= 1.0 {
                return true;
            }
        } else if all(abs(local) <= vec2<f32>(0.5)) {
            return true;
        }
    }
    return false;
}

@fragment
fn fs_sprite(input: SpriteOut) -> @location(0) vec4<f32> {
    var shape = input.shape;
    var uv = input.uv;
    if shape > 3.5 {
        shape -= 4.0;
        uv = fract(uv);
    }
    let mode = round(shape);
    let inside = inside_masks(input.world);
    if (mode == 1.0 && !inside) || (mode == 2.0 && inside) {
        discard;
    }
    let color = textureSampleLevel(sprite_texture, sprite_sampler, uv, 0.0) * input.color;
    if color.a <= 0.002 {
        discard;
    }
    return color;
}
