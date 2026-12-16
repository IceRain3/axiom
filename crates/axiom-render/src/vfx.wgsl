// Visual Effects drawn as camera-facing quads. effects_common.wgsl and
// vfx_types.wgsl are prepended.
@group(1) @binding(0) var<uniform> params: Params;
@group(1) @binding(1) var<storage, read> drawn: array<Particle>;

@vertex
fn vs_particle(@builtin(vertex_index) vertex: u32) -> EffectOut {
    var out: EffectOut;
    let particle = drawn[vertex / 6u];
    if particle.age >= particle.lifetime {
        out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0);
        out.color = vec4<f32>(0.0);
        return out;
    }
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vertex % 6u];
    let t = clamp(particle.age / max(particle.lifetime, 1e-4), 0.0, 1.0);
    var world = particle.position;
    if params.size.w < 0.5 {
        world = (params.emitter * vec4<f32>(world, 1.0)).xyz;
    }
    let size = mix(params.size.x, params.size.y, t) * 0.5;
    let position = world + (camera.right.xyz * corner.x + camera.up.xyz * corner.y) * size;
    out.clip = camera.view_projection * vec4<f32>(position, 1.0);
    out.color = mix(params.color_start, params.color_end, t);
    out.uv = corner * 0.5 + vec2<f32>(0.5);
    out.shape = params.shape.w;
    return out;
}
