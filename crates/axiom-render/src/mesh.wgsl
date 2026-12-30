struct LocalLight {
    position_range: vec4<f32>,
    color_intensity: vec4<f32>,
    direction_inner: vec4<f32>,
    cone: vec4<f32>,
}
struct Camera {
    view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    light_direction_intensity: vec4<f32>,
    light_color: vec4<f32>,
    shadow_projections: array<mat4x4<f32>, 4>,
    shadow_biases: vec4<f32>,
    shadow_params: vec4<f32>,
    local_count: vec4<u32>,
    local_lights: array<LocalLight, 8>,
    environment: vec4<f32>,
    environment_params: vec4<f32>,
    // Cells across, down and in depth, and how many lamps there are.
    lamp_grid: vec4<u32>,
    lamp_layers: vec4<f32>,
    // Numbers of the game for custom shaders (`ctx.game_values`).
    game_values: array<vec4<f32>, 4>,
    // For what is drawn over the world: its own angle, all of it nearer.
    front_projection: mat4x4<f32>,
    // The fog: its colour and kind, then density, start and end.
    fog: vec4<f32>,
    fog_shape: vec4<f32>,
    // Suns after the first (local_count.y): the way there with the
    // intensity, then the colour.
    suns: array<vec4<f32>, 6>,
    // Where the camera looks; w: 1 when it is orthographic.
    ahead: vec4<f32>,
    // Where the camera was in the last picture; x: 1 when there is one, y: how
    // many of its pixels a metre is a metre away, z: the last of its levels.
    former: mat4x4<f32>,
    former_shape: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var shadow_depth: texture_depth_2d_array;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var env_specular: texture_cube<f32>;
@group(0) @binding(4) var env_diffuse: texture_cube<f32>;
@group(0) @binding(5) var env_sampler: sampler;
// All lamps of the view; `camera.local_lights` has the first eight.
@group(0) @binding(6) var<storage, read> lamps: array<LocalLight>;
// For each cell the place of its first lamp here and their number.
@group(0) @binding(7) var<storage, read> lamp_cells: array<u32>;
// Maps of the lamps with shadows, and what each is seen with.
@group(0) @binding(8) var lamp_depth: texture_depth_2d_array;
@group(0) @binding(9) var<storage, read> lamp_views: array<mat4x4<f32>>;
// How much of the surroundings a surface sends to the eye (reflection_table in
// environment.rs).
@group(0) @binding(10) var env_table: texture_2d<f32>;
// What a view shows, first the world, then what is drawn over it: how far
// away it is (gpu3d/view_depth.rs).
@group(0) @binding(11) var view_depth: texture_depth_2d_array;
// What the view showed last, each level half as large; alpha: how much of it
// is the world (history.wgsl).
@group(0) @binding(12) var last_picture: texture_2d<f32>;
// What very bright places have above others there; alpha: how bright that is
// times one over how far ahead it is.
@group(0) @binding(13) var last_glare: texture_2d<f32>;
@group(1) @binding(0) var base_color: texture_2d<f32>;
@group(1) @binding(1) var base_sampler: sampler;
struct Material {
    parameters: vec4<f32>,
    emissive: vec4<f32>,
    // x: 1 when both sides show, y: 1 when it lets through what is behind
    // it, z: the alpha of its colour.
    sides: vec4<f32>,
    // Its own numbers for custom shaders.
    values: vec4<f32>,
    // How often its pictures are there, then how far they are shifted.
    uv: vec4<f32>,
    // x: 1 when one picture has how metallic (blue) and how rough (green);
    // y, z, w: 1 when there is one of these, of its own light, of the corners.
    maps: vec4<f32>,
    // x: how matte the surface is made, whatever its picture says.
    surface: vec4<f32>,
}
@group(1) @binding(2) var<uniform> material: Material;
@group(1) @binding(3) var normal_texture: texture_2d<f32>;
@group(1) @binding(4) var metallic_texture: texture_2d<f32>;
@group(1) @binding(5) var roughness_texture: texture_2d<f32>;
@group(1) @binding(6) var emissive_texture: texture_2d<f32>;
@group(1) @binding(7) var occlusion_texture: texture_2d<f32>;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    // How opaque the object is, and the vertex.
    @location(4) alpha: vec2<f32>,
    // The object's numbers (ctx.shader_values).
    @location(5) values: vec4<f32>,
    // How the object glows instead of its material, if the last is 1.
    @location(6) @interpolate(flat) glow: vec4<f32>,
    // 1: drawn over the world.
    @location(7) @interpolate(flat) front: f32,
}

// The numbers scripts gave all shaders: one of 16, or four in a row.
fn game_value(at: u32) -> f32 {
    return camera.game_values[min(at / 4u, 3u)][at % 4u];
}

fn game_vector(at: u32) -> vec4<f32> {
    return camera.game_values[min(at, 3u)];
}

// Seconds of the game, for custom shaders.
fn game_time() -> f32 {
    return camera.environment_params.w;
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
    @location(8) tint: vec4<f32>,
    @location(9) values: vec4<f32>,
    @location(10) glow: vec4<f32>,
) -> VertexOut {
    let model = mat4x4<f32>(a, b, c, d);
    let world = model * vec4<f32>(position, 1.0);
    // For rotation + positive scale, inverse-transpose columns are axis / scale squared.
    let n = a.xyz * normal.x / dot(a.xyz, a.xyz)
          + b.xyz * normal.y / dot(b.xyz, b.xyz)
          + c.xyz * normal.z / dot(c.xyz, c.xyz);
    var out: VertexOut;
    // IN_FRONT and `faded` in scene3d.rs.
    var flag = round(color.a);
    let opacity = clamp(1.0 - (flag - color.a) / 0.49, 0.0, 1.0);
    out.front = 0.0;
    if flag >= 10.0 {
        flag -= 10.0;
        out.front = 1.0;
        out.clip = camera.front_projection * world;
    } else {
        out.clip = camera.view_projection * world;
    }
    // Alpha 6 (SHADOWS_ONLY in scene3d.rs): only in the shadow map.
    if flag == 6.0 {
        out.clip = vec4<f32>(0.0, 0.0, -2.0, 1.0);
    }
    out.world = world.xyz;
    out.normal = normalize(n);
    out.color = vec4<f32>(color.rgb * tint.rgb, flag);
    out.alpha = vec2<f32>(opacity, tint.a);
    out.values = values;
    out.glow = glow;
    out.uv = uv * material.uv.xy + material.uv.zw;
    return out;
}

// Cook-Torrance microfacet BRDF: GGX, Schlick-GGX and Schlick Fresnel.
fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-12));
}

fn geometry_schlick(ndot: f32, k: f32) -> f32 {
    return ndot / max(ndot * (1.0 - k) + k, 1e-6);
}

// How much sun reaches a point: a 3x3 percentage-closer filter in the
// sharpest shadow map that has the point (see shadows.rs). Shadows fade out
// toward their distance from the camera; beyond it everything is lit.
fn shadow_visibility(world: vec3<f32>, nl: f32) -> f32 {
    if camera.shadow_params.x < 0.5 || nl <= 0.0 {
        return 1.0;
    }
    let reach = camera.shadow_params.y;
    let lit = smoothstep(reach * 0.9, reach, how_far(world));
    if lit >= 1.0 {
        return 1.0;
    }
    let texel = 1.0 / vec2<f32>(textureDimensions(shadow_depth));
    // The steeper the sun falls, the more depth a texel spans.
    let slope = min(sqrt(max(1.0 - nl * nl, 0.0)) / max(nl, 1e-3), 6.0);
    for (var layer = 0; layer < 4; layer += 1) {
        let p = (camera.shadow_projections[layer] * vec4<f32>(world, 1.0)).xyz;
        let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
        if p.z < 0.0 || p.z > 1.0 || any(uv < texel * 2.0) || any(uv > vec2<f32>(1.0) - texel * 2.0) {
            continue;
        }
        let depth = p.z - camera.shadow_biases[layer] * (1.0 + slope);
        var visibility = 0.0;
        for (var y = -1; y <= 1; y += 1) {
            for (var x = -1; x <= 1; x += 1) {
                let sample_uv = uv + vec2<f32>(f32(x), f32(y)) * texel;
                visibility += textureSampleCompareLevel(shadow_depth, shadow_sampler, sample_uv, layer, depth);
            }
        }
        return mix(visibility / 9.0, 1.0, lit);
    }
    return 1.0;
}

// How much of a lamp's light comes to a place; `way` leads from the lamp to it
// (axiom_render::lamp_shadows).
fn lamp_visibility(source: LocalLight, world: vec3<f32>, normal: vec3<f32>, way: vec3<f32>) -> f32 {
    if source.cone.z < 0.5 {
        return 1.0;
    }
    var map = i32(source.cone.z) - 1;
    // What a texel covers there; at the edge of a wide cone more.
    var spread = 1.0;
    if source.cone.x < 0.5 {
        let long = abs(way);
        if long.x >= long.y && long.x >= long.z {
            map += select(0, 1, way.x < 0.0);
        } else if long.y >= long.z {
            map += 2 + select(0, 1, way.y < 0.0);
        } else {
            map += 4 + select(0, 1, way.z < 0.0);
        }
    } else {
        let outer = max(source.cone.y, 0.05);
        spread = sqrt(1.0 - outer * outer) / outer;
    }
    let texel = 1.0 / f32(textureDimensions(lamp_depth).x);
    let far = length(way);
    let lean = 1.0 - max(dot(normal, -way / max(far, 1e-4)), 0.0);
    // A place on a surface is asked for a little above it.
    let above = world + normal * far * spread * texel * (3.0 + 5.0 * lean);
    let clip = lamp_views[map] * vec4<f32>(above, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let p = clip.xyz / clip.w;
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    if p.z > 1.0 || any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 1.0;
    }
    var visibility = 0.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let place = uv + vec2<f32>(f32(x), f32(y)) * texel;
            visibility += textureSampleCompareLevel(lamp_depth, shadow_sampler, place, map, p.z);
        }
    }
    return visibility / 9.0;
}

fn pbr_direct(albedo: vec3<f32>, n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    return pbr_direct_surface(albedo, n, l, v, radiance, material.parameters.y, material.parameters.z);
}

fn pbr_direct_surface(albedo: vec3<f32>, n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, radiance: vec3<f32>, metallic: f32, roughness: f32) -> vec3<f32> {
    let pi = 3.14159265;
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
    return (diffuse + specular) * radiance * nl;
}

fn legacy_direct(albedo: vec3<f32>, n: vec3<f32>, l: vec3<f32>, v: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    let halfway = safe_normalize(l + v);
    let diffuse = max(dot(n, l), 0.0);
    let specular = pow(max(dot(n, halfway), 0.0), 40.0) * 0.22 * diffuse;
    return (albedo * diffuse + vec3<f32>(specular)) * radiance / 3.0;
}

fn local_radiance(source: LocalLight, l: vec3<f32>, distance_squared: f32) -> vec3<f32> {
    let range = source.position_range.w;
    let fraction = distance_squared / (range * range);
    let cutoff = max(1.0 - fraction, 0.0);
    var attenuation = cutoff * cutoff / max(distance_squared, 0.25);
    if source.cone.x > 0.5 {
        let angle_cos = dot(-l, source.direction_inner.xyz);
        attenuation *= smoothstep(source.cone.y, source.direction_inner.w, angle_cos);
    }
    return source.color_intensity.rgb * source.color_intensity.w * attenuation;
}

// Where in lamp_cells the lamps that may reach a point are, and how many.
fn lamps_near(world: vec3<f32>) -> vec2<u32> {
    let grid = camera.lamp_grid;
    if grid.w == 0u {
        return vec2<u32>(0u);
    }
    let clip = camera.view_projection * vec4<f32>(world, 1.0);
    let depth = max(dot(world - camera.eye.xyz, camera.ahead.xyz), 0.0001);
    let place = clamp(clip.xy / max(clip.w, 0.0001) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let side = min(vec2<u32>(place * vec2<f32>(grid.xy)), grid.xy - 1u);
    let layer = clamp(log2(depth) * camera.lamp_layers.x + camera.lamp_layers.y, 0.0, f32(grid.z - 1u));
    let cell = (u32(layer) * grid.y + side.y) * grid.x + side.x;
    return vec2<u32>(lamp_cells[cell * 2u], lamp_cells[cell * 2u + 1u]);
}

fn rotate_environment(d: vec3<f32>) -> vec3<f32> {
    let s = camera.environment.z;
    let c = camera.environment.w;
    return vec3<f32>(c * d.x - s * d.z, d.y, s * d.x + c * d.z);
}

fn ambient_pbr(albedo: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return ambient_pbr_surface(albedo, n, v, material.parameters.y, material.parameters.z);
}

fn ambient_pbr_surface(albedo: vec3<f32>, n: vec3<f32>, v: vec3<f32>, metallic: f32, roughness: f32) -> vec3<f32> {
    return ambient_pbr_among(albedo, n, v, metallic, roughness, vec4<f32>(0.0));
}

// `near`: the light of what it reflects instead of the sky, and how much of
// the reflection that is (reflected_near).
fn ambient_pbr_among(albedo: vec3<f32>, n: vec3<f32>, v: vec3<f32>, metallic: f32, roughness: f32, near: vec4<f32>) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    if camera.environment.x < 0.5 {
        return albedo * (1.0 - metallic) * 0.15 + f0 * 0.06;
    }
    let nv = clamp(dot(n, v), 0.0, 1.0);
    // What the light does between the bumps of a rough surface is not lost: a
    // mirror of any roughness sends back all it gets.
    let place = (vec2<f32>(sqrt(nv), roughness) * 31.0 + 0.5) / 32.0;
    let table = textureSampleLevel(env_table, env_sampler, place, 0.0).xy;
    let f = (f0 * table.x + table.y) * (1.0 + f0 * (1.0 / max(table.x + table.y, 0.01) - 1.0));
    let scale = camera.environment_params.x;
    let diffuse = textureSampleLevel(env_diffuse, env_sampler, rotate_environment(n), 0.0).rgb * scale;
    let r = rotate_environment(reflect(-v, n));
    let sky = textureSampleLevel(env_specular, env_sampler, r, roughness * camera.environment_params.y).rgb * scale;
    return ((vec3<f32>(1.0) - f) * (1.0 - metallic) * albedo * diffuse + f * sky * (1.0 - near.a))
        * camera.environment.y + f * near.rgb;
}

// A picture of the material where it is seen; the sampler looks along surfaces
// at flat angles as the texture quality says.
fn picture(image: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(image, base_sampler, uv);
}

// Derivative tangent frame, including mirrored UV handedness.
fn mapped_normal(in: VertexOut, n: vec3<f32>) -> vec3<f32> {
    if material.parameters.w <= 0.0 || camera.environment_params.z < 0.5 {
        return n;
    }
    let px = dpdx(in.world);
    let py = dpdy(in.world);
    let ux = dpdx(in.uv);
    let uy = dpdy(in.uv);
    let det = ux.x * uy.y - ux.y * uy.x;
    if abs(det) < 1e-12 {
        return n;
    }
    let handed = sign(det);
    let raw_t = (px * uy.y - py * ux.y) * handed;
    let raw_b = (py * ux.x - px * uy.x) * handed;
    let tangent = raw_t - n * dot(n, raw_t);
    let len2 = dot(tangent, tangent);
    if len2 < 1e-20 {
        return n;
    }
    let t = tangent * inverseSqrt(len2);
    let cross_b = cross(n, t);
    let b = cross_b * select(-1.0, 1.0, dot(cross_b, raw_b) >= 0.0);
    let texel = textureSampleGrad(normal_texture, base_sampler, in.uv, ux, uy).rgb * 2.0 - 1.0;
    let strength = material.parameters.w;
    let result = t * texel.x * strength + b * texel.y * strength * material.emissive.w + n * max(texel.z, 0.0);
    if dot(result, result) < 1e-8 {
        return n;
    }
    return normalize(result);
}

// The surface's normal on the side that is seen: the back of a material
// that shows both sides has it the other way round.
fn surface_normal(in: VertexOut) -> vec3<f32> {
    let n = safe_normalize(in.normal);
    if material.sides.x < 0.5 {
        return n;
    }
    let face = cross(dpdx(in.world), dpdy(in.world));
    let toward = dot(face, to_eye(in.world));
    return select(n, -n, dot(face, n) * toward < 0.0);
}

// How much of the surface is there: 1 unless the material is transparent.
// Of the object itself (ctx.alpha) the entry points take care.
fn surface_alpha(in: VertexOut) -> f32 {
    let alpha = picture(base_color, in.uv).a;
    return select(1.0, alpha * material.sides.z * in.alpha.y, material.sides.y > 0.5);
}

// This point is not drawn. The entry points discard it, once and at the end:
// the compiler of Direct3D 12 gives up on shaders that discard in several
// places.
var<private> axiom_dropped: bool = false;

// The holes of a cutout material.
fn hole(alpha: f32) -> bool {
    return material.sides.w > 0.0 && alpha < material.sides.w;
}

// The colour of the surface; an opaque material has no holes.
fn covered(in: VertexOut, color: vec4<f32>) -> vec4<f32> {
    if axiom_dropped || hole(color.a) {
        discard;
    }
    let alpha = select(1.0, clamp(color.a, 0.0, 1.0), material.sides.y > 0.5);
    return vec4<f32>(color.rgb, alpha * in.alpha.x);
}

fn shade(in: VertexOut, hdr: bool) -> vec4<f32> {
    let texel = picture(base_color, in.uv);
    let color = lit(in, hdr, texel);
    if hole(texel.a * material.sides.z * in.alpha.y) {
        axiom_dropped = true;
    }
    return color;
}

// The way from a place to whoever looks.
fn to_eye(world: vec3<f32>) -> vec3<f32> {
    if camera.ahead.w > 0.5 {
        return -camera.ahead.xyz;
    }
    return safe_normalize(camera.eye.xyz - world);
}

// How far a place is: from the eye, or from the plane of an orthographic camera.
fn how_far(world: vec3<f32>) -> f32 {
    let way = world - camera.eye.xyz;
    return select(length(way), max(dot(way, camera.ahead.xyz), 0.0), camera.ahead.w > 0.5);
}

// How much of the fog's colour there is so far away (axiom_core::fog).
fn fog_share(distance: f32) -> f32 {
    let thick = distance * camera.fog_shape.x;
    if camera.fog.a < 0.5 {
        return 0.0;
    } else if camera.fog.a < 1.5 {
        let room = max(camera.fog_shape.z - camera.fog_shape.y, 1e-3);
        return clamp((distance - camera.fog_shape.y) / room, 0.0, 1.0);
    } else if camera.fog.a < 2.5 {
        return 1.0 - exp(-thick);
    }
    return 1.0 - exp(-thick * thick);
}

// A colour at a place in the world, in the fog there is up to it. For custom
// shaders that do not call shade(), which has it already.
fn in_fog(world: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    return mix(color, camera.fog.rgb, fog_share(how_far(world)));
}

fn shaded(in: VertexOut, hdr: bool) -> vec4<f32> {
    return lit(in, hdr, picture(base_color, in.uv));
}

// The roughness where the surface bends within a pixel: a small bright spot
// there would be hit in one pixel and missed in the next, as lines of dots
// along thin edges. It is as wide as the pixel sees it instead (Kaplanyan
// and others, "Filtering Distributions of Normals", 2016).
fn pixel_roughness(roughness: f32, bend: f32) -> f32 {
    let alpha = roughness * roughness;
    return sqrt(sqrt(clamp(alpha * alpha + min(0.5 * bend, 0.18), 0.0, 1.0)));
}

// How far ahead of the camera what is seen at a pixel is.
fn seen_ahead(pixel: vec2<i32>, layer: i32) -> f32 {
    let depth = textureLoad(view_depth, pixel, layer, 0) - camera.shadow_params.z;
    if camera.ahead.w > 0.5 {
        return depth / camera.shadow_params.w;
    }
    return camera.shadow_params.w / min(depth, -1e-9);
}

// The pixel of the depths where a place on the picture is seen.
fn depth_pixel(clip: vec4<f32>) -> vec2<i32> {
    let size = vec2<f32>(textureDimensions(view_depth));
    let at = clip.xy / max(clip.w, 1e-6);
    return vec2<i32>(vec2<f32>(at.x + 1.0, 1.0 - at.y) * 0.5 * size);
}

// The light of a place in the last picture, blurred over `wide` metres;
// alpha: 0 when it was not there. `without`: how much of the glare is left out.
fn seen_last(place: vec3<f32>, wide: f32, without: f32) -> vec4<f32> {
    let clip = camera.former * vec4<f32>(place, 1.0);
    if camera.former_shape.x < 0.5 || clip.w <= 1e-4 {
        return vec4<f32>(0.0);
    }
    let uv = vec2<f32>(clip.x, -clip.y) / clip.w * 0.5 + 0.5;
    let level = log2(max(wide * camera.former_shape.y / clip.w, 1.0));
    // Where something was before it, it is taken from around that.
    let at = min(level, camera.former_shape.z);
    // Two levels up from the last: about a sixtieth of the picture is wide enough.
    let last = min(5.0, camera.former_shape.z);
    var both = textureSampleLevel(last_picture, env_sampler, uv, at)
        + textureSampleLevel(last_picture, env_sampler, uv, last) * 0.05;
    if without > 0.0 {
        let glare = textureSampleLevel(last_glare, env_sampler, uv, at).rgb
            + textureSampleLevel(last_glare, env_sampler, uv, last).rgb * 0.05;
        both = vec4<f32>(max(both.rgb - glare * without, vec3<f32>(0.0)), both.a);
    }
    if both.a < 1e-3 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(both.rgb / both.a, 1.0);
}

// How far a place is behind the glare around it in the last picture, and its
// light there; `wide`: how large the place is, `looks`: four, that the pixels
// of the small levels are not seen, or one.
fn glare_at(place: vec3<f32>, wide: f32, looks: i32) -> vec4<f32> {
    let clip = camera.former * vec4<f32>(place, 1.0);
    if clip.w <= 1e-3 {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    let uv = vec2<f32>(clip.x, -clip.y) / clip.w * 0.5 + 0.5;
    let level = clamp(log2(max(wide * camera.former_shape.y / clip.w, 1e-3)), 0.0, camera.former_shape.z);
    let texel = exp2(level) / vec2<f32>(textureDimensions(last_glare));
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < looks; i += 1) {
        let side = select(vec2<f32>(0.0), vec2<f32>(f32(i % 2), f32(i / 2)) - 0.5, looks > 1);
        sum += textureSampleLevel(last_glare, env_sampler, uv + side * texel, level) / f32(looks);
    }
    let bright = dot(sum.rgb, vec3<f32>(1.0));
    // Off the picture nobody knows.
    let side = max(abs(uv.x - 0.5), abs(uv.y - 0.5)) * 2.0;
    if bright < 1e-4 || side > 1.0 {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    return vec4<f32>(sum.rgb * (1.0 - smoothstep(0.8, 1.0, side)), clip.w - bright / max(sum.a, 1e-6));
}

// The reflection of lamps and other very bright places on a rough surface.
// Single looks would show as many lamps; this is one that is as wide as the
// reflection, and glare knows by itself how far away it is.
fn glare_near(world: vec3<f32>, r: vec3<f32>, spread: f32, first: f32, far: f32) -> vec3<f32> {
    // Nothing shines anywhere: most pictures of a day.
    let all = textureSampleLevel(last_glare, env_sampler, vec2<f32>(0.5), camera.former_shape.z);
    if camera.former_shape.x < 0.5 || dot(all.rgb, vec3<f32>(1.0)) < 1e-4 {
        return vec3<f32>(0.0);
    }
    const STEPS = 20;
    let begin = max(first, far * 0.002);
    let growth = pow(far / begin, 1.0 / f32(STEPS - 1));
    var before = begin;
    var way = begin * growth;
    var past = glare_at(world + r * begin, begin * spread, 1).a;
    for (var i = 1; i < STEPS; i += 1) {
        let own = glare_at(world + r * way, way * spread, 1);
        if past <= 0.0 && own.a > 0.0 {
            // It has reached it between these: where, by halves.
            var from_way = before;
            var to_way = way;
            for (var j = 0; j < 4; j += 1) {
                let half = (from_way + to_way) * 0.5;
                if glare_at(world + r * half, half * spread, 1).a > 0.0 {
                    to_way = half;
                } else {
                    from_way = half;
                }
            }
            let met = glare_at(world + r * to_way, to_way * spread, 4);
            // Not what it passes far behind.
            let room = to_way - from_way + to_way * spread;
            let fits = 1.0 - smoothstep(room * 0.5, room * 1.5, met.a);
            if fits > 0.0 {
                return met.rgb * fits;
            }
        }
        past = own.a;
        before = way;
        way *= growth;
    }
    return vec3<f32>(0.0);
}

// What meets the way of a reflection in a layer of the depths: its light
// times how much it is in the way, and that. `spread`: how wide the reflection
// is a metre away; `shift`: 0 to 1, where between two steps to look. Light
// that is not known is `else_light`.
fn on_the_way(origin: vec3<f32>, n: vec3<f32>, r: vec3<f32>, ahead: f32, first: f32, spread: f32, shift: f32, layer: i32, without: f32, else_light: vec3<f32>) -> vec4<f32> {
    var view = camera.view_projection;
    if layer == 1 {
        view = camera.front_projection;
    }
    // Where the way leaves the picture: on it both go evenly.
    let from_clip = view * vec4<f32>(origin, 1.0);
    let to_clip = view * vec4<f32>(r, 0.0);
    let room = from_clip.w * 0.98 - abs(from_clip.xy);
    if min(room.x, room.y) <= 0.0 {
        return vec4<f32>(0.0);
    }
    let far = ahead * 4.0 + 30.0;
    var end = far;
    for (var side = -1.0; side < 2.0; side += 2.0) {
        let there = from_clip.w * 0.98 - side * from_clip.xy;
        let less = side * to_clip.xy - to_clip.w * 0.98;
        end = min(end, select(far, there.x / less.x, less.x > 1e-9));
        end = min(end, select(far, there.y / less.y, less.y > 1e-9));
    }
    const STEPS = 12;
    let begin = min(first, end);
    let growth = pow(end / begin, 1.0 / f32(STEPS));
    let onward = dot(r, camera.ahead.xyz);
    var way = begin * pow(growth, shift);
    var before = 0.0;
    var above = -1.0;
    var hidden = 0.0;
    var light = vec3<f32>(0.0);
    for (var i = 0; i < STEPS; i += 1) {
        let stride = way - before;
        let there = seen_ahead(depth_pixel(from_clip + to_clip * way), layer);
        let deep = ahead + onward * way - there - first * 0.5;
        // Soft where the reflection is wide. Not what is far behind a thing:
        // the reflection may pass there.
        let wide = way * spread;
        let near = smoothstep(-0.5 * wide, stride * 0.5 + wide, deep)
            * (1.0 - smoothstep(stride * 2.0, stride * 4.0 + wide, deep));
        if near > hidden {
            // Between the steps where it went in.
            let met = mix(before, way, clamp(above / min(above - deep, -1e-6), 0.0, 1.0));
            var own = vec4<f32>(0.0);
            if layer == 0 {
                own = seen_last(origin + r * met, met * spread, without);
            }
            light += mix(else_light, own.rgb, own.a) * (near - hidden);
            hidden = near;
            if hidden > 0.98 {
                return vec4<f32>(light, hidden);
            }
        }
        above = min(deep, 0.0);
        before = way;
        way *= growth;
    }
    // Off the picture: things go on there as they are at its edge, but for
    // what is above.
    if end < far && layer == 0 {
        let place = origin + r * end;
        let there = seen_ahead(depth_pixel(from_clip + to_clip * end), 0);
        let onto = ahead + onward * end;
        var ground = camera.eye.xyz + (place - camera.eye.xyz) * there / max(onto, 1e-4);
        if camera.ahead.w > 0.5 {
            ground = place + camera.ahead.xyz * (there - onto);
        }
        let own = seen_last(ground, there * 0.3, without);
        var rest = 1.0 - smoothstep(-0.2, 0.4, r.y);
        if own.a < 0.5 {
            rest = smoothstep(0.0, 0.2, -r.y) * select(0.0, 1.0, ground.y < place.y + before * 0.3);
        }
        // Not the surface itself, nor what is behind it; but a floor goes on
        // to below it.
        let above_it = dot(ground - origin, n) + first * 0.5;
        // As exactly as pixels tell.
        let over = sign(above_it) * max(abs(above_it) - first, 0.0) / max(length(ground - origin), 1e-6);
        let sky = textureLoad(view_depth, depth_pixel(from_clip + to_clip * end), 0, 0) >= 1.0;
        let below = smoothstep(0.0, 0.2, -r.y) * select(0.0, 1.0, !sky && ground.y < place.y + before * 0.3);
        let there_is = max(smoothstep(0.0, 0.1, over), below * smoothstep(0.0, 0.1, -over));
        rest *= (1.0 - hidden) * there_is;
        light += mix(else_light, own.rgb, own.a) * rest;
        hidden += rest;
    }
    return vec4<f32>(light, hidden);
}

// The mean over the four pixels that are drawn together.
fn mean_of_four(value: vec4<f32>, at: vec2<f32>) -> vec4<f32> {
    let side = 0.5 - vec2<f32>(vec2<i32>(at) % 2);
    let row = value + side.x * dpdxFine(value);
    return row + side.y * dpdyFine(row);
}

// What a shiny place reflects that is not the sky but something in the
// picture, a floor, a wall, the thing itself: its light times how much of the
// reflection it is, and that. `pixel` is as far as the surface goes within a
// pixel, `at` the pixel.
fn reflected_near(world: vec3<f32>, n: vec3<f32>, v: vec3<f32>, albedo: vec3<f32>, metallic: f32, roughness: f32, pixel: f32, front: bool, at: vec2<f32>) -> vec4<f32> {
    // A rough surface reflects as much from everywhere.
    var share = (1.0 - smoothstep(0.5, 0.95, roughness)) * camera.light_color.w;
    // Nor is it seen on what is much brighter by itself than its shine: walls
    // looked at from the front need not look around.
    let flat = pow(1.0 - clamp(dot(n, v), 0.0, 1.0), 5.0) * (1.0 - roughness);
    let shine = mix(0.04 + 0.96 * flat, 1.0, metallic);
    let bright = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722)) * (1.0 - metallic);
    share *= smoothstep(0.08, 0.2, shine / max(bright, 1e-3));
    var sum = vec4<f32>(0.0);
    if share > 0.0 {
        let r = reflect(-v, n);
        let ahead = max(dot(world - camera.eye.xyz, camera.ahead.xyz), 0.01);
        let first = clamp(pixel * 1.5, ahead * 0.002, ahead * 0.05);
        let origin = world + n * first * 0.5;
        let alpha = roughness * roughness;
        // What is taken for light that is not known: neither dark nor bright;
        // a thing that shows itself has its own colour.
        let around = textureSampleLevel(env_diffuse, env_sampler, -rotate_environment(r), 0.0).rgb
            * camera.environment_params.x * camera.environment.y;
        let across = safe_normalize(cross(r, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(r.y) > 0.9)));
        let up = cross(r, across);
        // Each of four neighbours looks three other ways, twelve in all.
        let corner = vec2<i32>(at) % 2;
        let own = f32(corner.x + 2 * corner.y);
        // On bright things their shine is a small part: one way will do.
        let ways = select(1, 3, shine > bright * 0.6);
        let layers = select(1, 2, front);
        // Lamps would be seen as often as there are ways.
        let without = smoothstep(0.1, 0.25, roughness);
        var shown = vec4<f32>(0.0);
        for (var i = 0; i < ways * layers; i += 1) {
            let one = i / layers;
            let layer = i % layers;
            let turn = 6.2831853 * (f32(one) / 3.0 + own / 12.0);
            let part = (f32(one) * 4.0 + own * 2.6 % 4.0 + 0.5) / 12.0 * 0.75;
            let wide = 2.0 * alpha * sqrt(part / (1.0 - part));
            var way = safe_normalize(r + (across * cos(turn) + up * sin(turn)) * wide);
            // None goes into the surface.
            way -= n * min(dot(way, n), 0.0) * 2.0;
            let shift = (f32(one) + own * 0.75) / 3.0;
            let light = select(around * 0.3, around * (albedo * 0.5 + 0.08), layer == 1);
            let met = on_the_way(origin, n, way, ahead, first, alpha * 0.5, shift, layer, without, light);
            shown = select(met, met * (1.0 - shown.a), layer == 1);
            sum += shown;
        }
        sum /= f32(ways);
        if without > 0.0 {
            sum += vec4<f32>(glare_near(origin, r, alpha * 2.0, first, ahead * 4.0 + 30.0) * without, 0.0);
        }
        sum *= share;
    }
    return mean_of_four(sum, at);
}

// The light a place sends to the eye; `texel` is of its picture.
fn lit(in: VertexOut, hdr: bool, texel: vec4<f32>) -> vec4<f32> {
    let alpha = select(1.0, texel.a * material.sides.z * in.alpha.y, material.sides.y > 0.5);
    let geometric_normal = surface_normal(in);
    let n = mapped_normal(in, geometric_normal);
    let across = dpdx(n);
    let down = dpdy(n);
    let pixel = max(length(dpdx(in.world)), length(dpdy(in.world)));
    let light = safe_normalize(camera.light_direction_intensity.xyz);
    let view = to_eye(in.world);
    let albedo = texel.rgb * in.color.rgb;
    var fog = 0.0;
    if camera.fog.a > 0.5 {
        fog = fog_share(how_far(in.world));
    }
    // Alpha 2 (UNLIT in scene3d.rs): effects such as particles.
    let flag = round(in.color.a);
    if flag == 2.0 {
        return vec4<f32>(mix(albedo, camera.fog.rgb, fog), alpha);
    }
    // Alphas 4 and 5: a Mesh Renderer that receives no shadows.
    var visibility = 1.0;
    if flag != 4.0 && flag != 5.0 {
        visibility = shadow_visibility(in.world, max(dot(geometric_normal, light), 0.0));
    }
    let pbr = material.parameters.x > 0.5;
    // Pictures that are not there are not looked at.
    var metallic = material.parameters.y;
    var roughness = material.parameters.z;
    if material.maps.y > 0.5 {
        let packed = material.maps.x > 0.5;
        let metals = picture(metallic_texture, in.uv);
        let roughs = picture(roughness_texture, in.uv);
        metallic *= select(metals.r, metals.b, packed);
        roughness *= select(roughs.r, roughs.g, packed);
    }
    metallic = clamp(metallic, 0.0, 1.0);
    roughness = clamp(mix(roughness, 1.0, material.surface.x), 0.045, 1.0);
    roughness = pixel_roughness(roughness, dot(across, across) + dot(down, down));
    var glowing = vec3<f32>(1.0);
    if material.maps.z > 0.5 {
        glowing = picture(emissive_texture, in.uv).rgb;
    }
    var open = 1.0;
    if material.maps.w > 0.5 {
        open = picture(occlusion_texture, in.uv).r;
    }
    let directional = camera.light_color.rgb * camera.light_direction_intensity.w;
    var linear: vec3<f32>;
    if pbr {
        var near = vec4<f32>(0.0);
        if camera.light_color.w > 0.0 {
            near = reflected_near(in.world, n, view, albedo, metallic, roughness, pixel, in.front > 0.5, in.clip.xy);
        }
        linear = ambient_pbr_among(albedo, n, view, metallic, roughness, near) * open
               + pbr_direct_surface(albedo, n, light, view, directional, metallic, roughness) * visibility
               + select(material.emissive.rgb, in.glow.rgb, in.glow.a > 0.5) * glowing;
    } else {
        // Preserve the original untinted directional specular highlight.
        let halfway = safe_normalize(light + view);
        let diffuse = max(dot(n, light), 0.0);
        let intensity = camera.light_direction_intensity.w / 3.0;
        let specular = pow(max(dot(n, halfway), 0.0), 40.0) * 0.22 * diffuse * intensity;
        let ambient = vec3<f32>(0.19, 0.23, 0.33);
        linear = albedo * (ambient + diffuse * camera.light_color.rgb * intensity * visibility)
               + vec3<f32>(specular * visibility);
        if in.glow.a > 0.5 {
            linear += in.glow.rgb;
        }
    }
    for (var i = 0u; i < min(camera.local_count.y, 3u); i += 1u) {
        let l = camera.suns[i * 2u].xyz;
        let radiance = camera.suns[i * 2u + 1u].rgb * camera.suns[i * 2u].w;
        if pbr {
            linear += pbr_direct_surface(albedo, n, l, view, radiance, metallic, roughness);
        } else {
            linear += legacy_direct(albedo, n, l, view, radiance / 3.0);
        }
    }
    let near = lamps_near(in.world);
    for (var i = 0u; i < near.y; i += 1u) {
        let source = lamps[lamp_cells[near.x + i]];
        let delta = source.position_range.xyz - in.world;
        let distance_squared = dot(delta, delta);
        if distance_squared < source.position_range.w * source.position_range.w {
            let l = safe_normalize(delta);
            var radiance = local_radiance(source, l, distance_squared);
            if flag != 4.0 && flag != 5.0 {
                radiance *= lamp_visibility(source, in.world, geometric_normal, -delta);
            }
            if pbr {
                linear += pbr_direct_surface(albedo, n, l, view, radiance, metallic, roughness);
            } else {
                linear += legacy_direct(albedo, n, l, view, radiance);
            }
        }
    }
    if pbr && !hdr {
        linear = linear / (vec3<f32>(1.0) + linear);
    }
    return vec4<f32>(mix(linear, camera.fog.rgb, fog), alpha);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return covered(in, shade(in, false));
}

@fragment
fn fs_hdr(in: VertexOut) -> @location(0) vec4<f32> {
    let color = covered(in, shade(in, true));
    return vec4<f32>(clamp(color.rgb, vec3<f32>(0.0), vec3<f32>(65000.0)), color.a);
}
