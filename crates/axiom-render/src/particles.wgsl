// Particles: quads with their own axes, blended back to front.
// effects_common.wgsl is prepended.
struct ParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) shape: f32,
    @location(3) additive: f32,
    @location(4) world: vec3<f32>,
}

@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

@vertex
fn vs_particle_quad(
    @builtin(vertex_index) index: u32,
    @location(0) center: vec3<f32>,
    @location(1) shape: f32,
    @location(2) right: vec3<f32>,
    @location(3) additive: f32,
    @location(4) up: vec3<f32>,
    @location(5) color: vec4<f32>,
) -> ParticleOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0)
    );
    let corner = corners[index];
    var out: ParticleOut;
    out.world = center + right * corner.x + up * corner.y;
    out.clip = camera.view_projection * vec4<f32>(out.world, 1.0);
    out.color = color;
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    out.shape = shape;
    out.additive = additive;
    return out;
}

@fragment
fn fs_particle_quad(in: ParticleOut) -> @location(0) vec4<f32> {
    let texel = textureSample(image, image_sampler, in.uv);
    let r = length(in.uv * 2.0 - vec2<f32>(1.0));
    let step = max(fwidth(r), 1e-4);
    var alpha = in.color.a * texel.a;
    if in.shape > 2.5 {
        // A sphere without light: a disc with a clean edge.
        alpha *= 1.0 - smoothstep(1.0 - step, 1.0, r);
    } else if in.shape > 1.5 {
        // A soft point of light.
        alpha *= shape_alpha(1.0, in.uv);
    } else if in.shape > 0.5 {
        // A soft point.
        alpha *= 1.0 - smoothstep(0.2, 1.0, r);
    }
    if alpha <= 0.002 {
        discard;
    }
    // The haze of the scene (mesh.wgsl); light fades out in it.
    let fog = 1.0 - exp(-length(camera.eye.xyz - in.world) * 0.014);
    let haze = vec3<f32>(0.012, 0.018, 0.032) * (1.0 - in.additive);
    let rgb = mix(in.color.rgb * texel.rgb, haze, fog);
    // Premultiplied: without its alpha the colour is only added.
    return vec4<f32>(rgb * alpha, alpha * (1.0 - in.additive));
}
