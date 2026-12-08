// Axiom mesh shading extension. The engine provides VertexOut, camera,
// material, base_color, base_sampler and its standard shading helpers.
fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let n = safe_normalize(in.normal);
    let light = safe_normalize(camera.light_direction_intensity.xyz);
    let diffuse = max(dot(n, light), 0.0);
    let band = floor(diffuse * 4.0) / 4.0;
    let cool = vec3<f32>(0.04, 0.18, 0.45);
    let warm = vec3<f32>(1.0, 0.48, 0.12);
    let albedo = textureSample(base_color, base_sampler, in.uv).rgb * in.color.rgb;
    let lit = mix(cool, warm, band) * (vec3<f32>(0.45) + 0.55 * albedo);
    let rim = pow(1.0 - max(dot(n, safe_normalize(camera.eye.xyz - in.world)), 0.0), 3.0);
    let color = lit + vec3<f32>(0.10, 0.5, 0.75) * rim * 0.55;
    if hdr {
        return vec4<f32>(color * 1.5, 1.0);
    }
    return vec4<f32>(color, 1.0);
}
