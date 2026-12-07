struct Camera {
    view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    light_direction_intensity: vec4<f32>,
    light_color: vec4<f32>,
    shadow_projection: mat4x4<f32>,
    shadow_params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var shadow_depth: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(0) var base_color: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;
struct Material {
    parameters: vec4<f32>,
    emissive: vec4<f32>,
}
@group(1) @binding(2) var<uniform> material: Material;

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

// Cook-Torrance microfacet BRDF: GGX, Schlick-GGX and Schlick Fresnel.
fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-12));
}

fn geometry_schlick(ndot: f32, k: f32) -> f32 {
    return ndot / max(ndot * (1.0 - k) + k, 1e-6);
}

// A 3x3 percentage-closer filter. Outside the fixed shadow volume stays lit.
fn shadow_visibility(world: vec3<f32>, nl: f32) -> f32 {
    if camera.shadow_params.x < 0.5 || nl <= 0.0 {
        return 1.0;
    }
    let clip = camera.shadow_projection * vec4<f32>(world, 1.0);
    let p = clip.xyz / clip.w;
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    if p.z < 0.0 || p.z > 1.0 || any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 1.0;
    }
    let texel = 1.0 / vec2<f32>(textureDimensions(shadow_depth));
    let bias = camera.shadow_params.y * (2.0 - nl);
    var visibility = 0.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let sample_uv = uv + vec2<f32>(f32(x), f32(y)) * texel;
            visibility += textureSampleCompareLevel(shadow_depth, shadow_sampler, sample_uv, p.z - bias);
        }
    }
    return visibility / 9.0;
}

fn pbr_direct(albedo: vec3<f32>, n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, visibility: f32) -> vec3<f32> {
    let pi = 3.14159265;
    let metallic = material.parameters.y;
    let roughness = material.parameters.z;
    let h = safe_normalize(l + v);
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 0.0);
    let nh = max(dot(n, h), 0.0);
    let vh = clamp(dot(v, h), 0.0, 1.0);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vh, 5.0);
    let alpha = roughness * roughness;
    let alpha2 = alpha * alpha;
    let d = nh * nh * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 / max(pi * d * d, 1e-10);
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let geometry = geometry_schlick(nv, k) * geometry_schlick(nl, k);
    let specular = distribution * geometry * fresnel / max(4.0 * nv * nl, 1e-5);
    let diffuse = (vec3<f32>(1.0) - fresnel) * (1.0 - metallic) * albedo / pi;
    let radiance = camera.light_color.rgb * camera.light_direction_intensity.w;
    // Constant ambient approximation only; no environment reflection or IBL yet.
    let ambient = albedo * (1.0 - metallic) * 0.15 + f0 * 0.06;
    let linear = ambient + (diffuse + specular) * radiance * nl * visibility + material.emissive.rgb;
    // Per-fragment Reinhard tone mapping to the existing LDR target.
    return linear / (vec3<f32>(1.0) + linear);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = safe_normalize(in.normal);
    let light = safe_normalize(camera.light_direction_intensity.xyz);
    let view = safe_normalize(camera.eye.xyz - in.world);
    let albedo = textureSample(base_color, base_sampler, in.uv).rgb * in.color.rgb;
    let visibility = shadow_visibility(in.world, max(dot(n, light), 0.0));
    var linear: vec3<f32>;
    if material.parameters.x > 0.5 {
        linear = pbr_direct(albedo, n, light, view, visibility);
    } else {
        let halfway = safe_normalize(light + view);
        let diffuse = max(dot(n, light), 0.0);
        let intensity = camera.light_direction_intensity.w / 3.0;
        let specular = pow(max(dot(n, halfway), 0.0), 40.0) * 0.22 * diffuse * intensity;
        let ambient = vec3<f32>(0.19, 0.23, 0.33);
        linear = albedo * (ambient + diffuse * camera.light_color.rgb * intensity * visibility)
               + vec3<f32>(specular * visibility);
    }
    let fog = 1.0 - exp(-length(camera.eye.xyz - in.world) * 0.014);
    return vec4<f32>(mix(linear, vec3<f32>(0.012, 0.018, 0.032), fog), 1.0);
}
