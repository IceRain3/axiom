struct View {
    projection: mat4x4<f32>,
    // 1: of what is drawn over the world, 0: of the world.
    front: vec4<f32>,
}
@group(0) @binding(0) var<uniform> view: View;

struct Material {
    parameters: vec4<f32>,
    emissive: vec4<f32>,
    sides: vec4<f32>,
    values: vec4<f32>,
    uv: vec4<f32>,
    maps: vec4<f32>,
    surface: vec4<f32>,
}
@group(1) @binding(0) var base_color: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;

fn seen(position: vec3<f32>, a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>, alpha: f32) -> vec4<f32> {
    // IN_FRONT and SHADOWS_ONLY in scene3d.rs.
    var flag = round(alpha);
    let front = flag >= 10.0;
    flag = select(flag, flag - 10.0, front);
    if front != (view.front.x > 0.5) || flag == 6.0 {
        return vec4<f32>(0.0, 0.0, -2.0, 1.0);
    }
    return view.projection * mat4x4<f32>(a, b, c, d) * vec4<f32>(position, 1.0);
}

@vertex
fn vs_seen(
    @location(0) position: vec3<f32>,
    @location(2) a: vec4<f32>,
    @location(3) b: vec4<f32>,
    @location(4) c: vec4<f32>,
    @location(5) d: vec4<f32>,
    @location(6) color: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    return seen(position, a, b, c, d, color.a);
}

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
    @location(6) color: vec4<f32>,
) -> CutoutOut {
    var out: CutoutOut;
    out.position = seen(position, a, b, c, d, color.a);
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
