struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex: u32,
    @location(0) center: vec2<f32>,
    @location(1) half_extent: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> VertexOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0)
    );
    let local = corners[vertex];
    var out: VertexOut;
    out.position = vec4<f32>(center + local * half_extent, 0.0, 1.0);
    out.local = local;
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let distance = length(in.local);
    let coverage = 1.0 - smoothstep(0.82, 1.0, distance);
    let core = 1.0 - smoothstep(0.0, 0.82, distance);
    let color = mix(in.color.rgb * 0.45, in.color.rgb, core);
    return vec4<f32>(color, coverage * in.color.a);
}
