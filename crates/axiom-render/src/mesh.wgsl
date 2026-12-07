struct Camera {
    view_projection: mat4x4<f32>,
    eye: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var base_color: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) a: vec4<f32>,
    @location(3) b: vec4<f32>,
    @location(4) c: vec4<f32>,
    @location(5) d: vec4<f32>,
    @location(6) color: vec4<f32>,
    @location(7) uv: vec2<f32>,
) -> VertexOut {
    let model = mat4x4<f32>(a, b, c, d);
    let world = model * vec4<f32>(position, 1.0);
    // For rotation + positive scale, inverse-transpose columns are axis / scale squared.
    let n = a.xyz * normal.x / dot(a.xyz, a.xyz)
          + b.xyz * normal.y / dot(b.xyz, b.xyz)
          + c.xyz * normal.z / dot(c.xyz, c.xyz);
    var out: VertexOut;
    out.clip = camera.view_projection * world;
    out.world = world.xyz;
    out.normal = normalize(n);
    out.color = color;
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let light = normalize(vec3<f32>(0.6, 1.0, 0.4));
    let view = normalize(camera.eye.xyz - in.world);
    let halfway = normalize(light + view);
    let diffuse = max(dot(n, light), 0.0);
    let specular = pow(max(dot(n, halfway), 0.0), 40.0) * 0.22 * diffuse;
    let ambient = vec3<f32>(0.19, 0.23, 0.33);
    let linear = textureSample(base_color, base_sampler, in.uv).rgb * in.color.rgb * (ambient + diffuse * vec3<f32>(0.9, 0.82, 0.72))
               + vec3<f32>(specular);
    let fog = 1.0 - exp(-length(camera.eye.xyz - in.world) * 0.014);
    return vec4<f32>(mix(linear, vec3<f32>(0.012, 0.018, 0.032), fog), 1.0);
}
