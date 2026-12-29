// Effect triangles (halos, lines, trails), lens flares and projectors.
// effects_common.wgsl is prepended.
// Depth bound as an unfilterable float texture (works on every backend).
@group(0) @binding(1) var scene_depth: texture_2d<f32>;

@vertex
fn vs_effect(
    @location(0) position: vec3<f32>,
    @location(1) shape: f32,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
) -> EffectOut {
    var out: EffectOut;
    out.clip = camera.view_projection * vec4<f32>(position, 1.0);
    out.color = color;
    out.uv = uv;
    out.shape = shape;
    return out;
}

// Lens flares: positions are already in clip space; `source` is the
// light's (x, y, depth) in NDC and whether it is directional. Visibility
// is the share of nine depth samples around the source that it is in
// front of.
@vertex
fn vs_flare(
    @location(0) position: vec3<f32>,
    @location(1) shape: f32,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) source: vec4<f32>,
) -> EffectOut {
    let size = vec2<f32>(textureDimensions(scene_depth));
    let pixel = camera.viewport.xy
        + vec2<f32>(source.x * 0.5 + 0.5, 0.5 - source.y * 0.5) * camera.viewport.zw;
    var visible = 0.0;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let sample = clamp(pixel + vec2<f32>(f32(x), f32(y)) * 3.0, vec2<f32>(0.0), size - vec2<f32>(1.0));
            let depth = textureLoad(scene_depth, vec2<i32>(sample), 0).x;
            if source.w > 0.5 {
                visible += select(0.0, 1.0, depth <= 1e-6);
            } else {
                visible += select(0.0, 1.0, depth <= source.z);
            }
        }
    }
    var out: EffectOut;
    out.clip = vec4<f32>(position.xy, 0.0, 1.0);
    out.color = vec4<f32>(color.rgb, color.a * visible / 9.0);
    out.uv = uv;
    out.shape = shape;
    return out;
}

struct Projector {
    view_projection: mat4x4<f32>,
    color: vec4<f32>,
    // shape (0 disc, 1 square, 2 texture), falloff, blend (0 multiply,
    // 1 additive, 2 alpha), orthographic.
    params: vec4<f32>,
    // near, far.
    range: vec4<f32>,
    // tiling xy, offset zw.
    uv: vec4<f32>,
}
@group(1) @binding(0) var<uniform> projector: Projector;
@group(2) @binding(0) var cookie: texture_2d<f32>;
@group(2) @binding(1) var cookie_sampler: sampler;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment
fn fs_projector(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_depth, vec2<i32>(frag.xy), 0).x;
    // 0 is as far as can be.
    if depth <= 0.0 {
        discard;
    }
    let local = (frag.xy - camera.viewport.xy) / camera.viewport.zw;
    let ndc = vec4<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0, depth, 1.0);
    let world = camera.inverse_view_projection * ndc;
    let clip = projector.view_projection * vec4<f32>(world.xyz / world.w, 1.0);
    if clip.w <= 0.0 {
        discard;
    }
    let p = clip.xyz / clip.w;
    if abs(p.x) > 1.0 || abs(p.y) > 1.0 || p.z < 0.0 || p.z > 1.0 {
        discard;
    }
    var mask = 1.0;
    var tint = projector.color;
    let shape = projector.params.x;
    if shape < 0.5 {
        mask = 1.0 - smoothstep(0.45, 1.0, length(p.xy));
    } else if shape < 1.5 {
        mask = 1.0 - smoothstep(0.85, 1.0, max(abs(p.x), abs(p.y)));
    } else {
        let texel = textureSampleLevel(cookie, cookie_sampler, fract(vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5) * projector.uv.xy + projector.uv.zw), 0.0);
        mask = texel.a;
        tint = vec4<f32>(tint.rgb * texel.rgb, tint.a);
    }
    // Linear depth inside the projector: 0 at near, 1 at far.
    var linear = p.z;
    if projector.params.w < 0.5 {
        linear = (clip.w - projector.range.x) / max(projector.range.y - projector.range.x, 1e-4);
    }
    let falloff = projector.params.y;
    if falloff > 0.0 {
        mask *= 1.0 - smoothstep(1.0 - falloff, 1.0, clamp(linear, 0.0, 1.0));
    }
    let amount = mask * tint.a;
    if amount <= 0.002 {
        discard;
    }
    let blend = projector.params.z;
    if blend < 0.5 {
        return vec4<f32>(mix(vec3<f32>(1.0), tint.rgb, amount), 1.0);
    }
    if blend < 1.5 {
        return vec4<f32>(tint.rgb * amount, 1.0);
    }
    return vec4<f32>(tint.rgb, amount);
}

// The sky where nothing was drawn. The projector uniform carries it:
// view_projection columns are the top, horizon and ground colours (w:
// exposure, rotation, panorama flag); color is the tint.
// As far as can be: only where there is nothing else.
@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment
fn fs_sky(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let local = (frag.xy - camera.viewport.xy) / camera.viewport.zw;
    let far = camera.inverse_view_projection * vec4<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0, 0.0, 1.0);
    let d = normalize(far.xyz / far.w - camera.eye.xyz);
    let sky = projector.view_projection;
    var rgb: vec3<f32>;
    if sky[2].w > 0.5 {
        let c = cos(sky[1].w);
        let s = sin(sky[1].w);
        let r = vec3<f32>(c * d.x - s * d.z, d.y, s * d.x + c * d.z);
        let u = atan2(r.x, -r.z) / 6.2831853 + 0.5;
        let v = acos(clamp(r.y, -1.0, 1.0)) / 3.14159265;
        rgb = textureSampleLevel(cookie, cookie_sampler, vec2<f32>(u, v), 0.0).rgb;
    } else if d.y >= 0.0 {
        rgb = mix(sky[1].rgb, sky[0].rgb, pow(d.y, 0.6));
    } else {
        rgb = mix(sky[1].rgb, sky[2].rgb, pow(-d.y, 0.4));
    }
    // Less than a display step of noise, so the gradient has no bands.
    let noise = fract(52.9829189 * fract(dot(floor(frag.xy), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    return vec4<f32>(max(rgb * projector.color.rgb * sky[0].w + vec3<f32>(noise / 200.0), vec3<f32>(0.0)), 1.0);
}

// Coverage of grid lines `cell` apart at ground point `p`; `w` is how far
// `p` moves per pixel. Lines are about a pixel wide; where a cell shrinks
// to a few pixels they fade out instead of turning into noise.
fn grid_lines(p: vec2<f32>, w: vec2<f32>, cell: f32) -> f32 {
    let step = max(w / cell, vec2<f32>(1e-6));
    let nearest = abs(fract(p / cell - 0.5) - 0.5) / step;
    let line = 1.0 - smoothstep(vec2<f32>(0.4), vec2<f32>(1.2), nearest);
    let fade = 1.0 - smoothstep(vec2<f32>(0.07), vec2<f32>(0.22), step);
    return max(line.x * fade.x, line.y * fade.y);
}

// The endless ground grid (see GridDraw). The projector uniform carries
// it: view_projection columns are the minor, major, X and Z axis colours;
// params.x is the cell.
@fragment
fn fs_grid(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let local = (frag.xy - camera.viewport.xy) / camera.viewport.zw;
    let ndc = vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
    let far = camera.inverse_view_projection * vec4<f32>(ndc, 0.0, 1.0);
    let d = normalize(far.xyz / far.w - camera.eye.xyz);
    // Derivatives of the view ray are smooth across the horizon; those of
    // the ground point follow from them.
    let dx = dpdx(d);
    let dy = dpdy(d);
    let depth = textureLoad(scene_depth, vec2<i32>(frag.xy), 0).x;
    let height = camera.eye.y;
    let t = -height / d.y;
    if abs(d.y) < 1e-5 || t <= 0.0 {
        discard;
    }
    if depth > 0.0 {
        // On a surface at the same height the surface wins.
        let point = camera.inverse_view_projection * vec4<f32>(ndc, depth, 1.0);
        if distance(point.xyz / point.w, camera.eye.xyz) < t * 1.001 + 0.02 {
            discard;
        }
    }
    let p = camera.eye.xz + d.xz * t;
    let scale = abs(height) / (d.y * d.y);
    let px = abs(dx.xz * d.y - d.xz * dx.y) * scale;
    let py = abs(dy.xz * d.y - d.xz * dy.y) * scale;
    let w = sqrt(px * px + py * py);
    // Cells of at least ten pixels across the view: 1, 10, 100… metres,
    // each level fading into the next.
    let pixel = t * max(length(dx), length(dy));
    let level = max(log2(pixel * 10.0 / projector.params.x) / log2(10.0), 0.0);
    let blend = fract(level);
    let cell = projector.params.x * pow(10.0, floor(level));
    let minor = projector.view_projection[0];
    let major = projector.view_projection[1];
    let middle = mix(major, minor, blend);
    var color = vec4<f32>(minor.rgb, minor.a * (1.0 - blend) * grid_lines(p, w, cell));
    let second = middle.a * grid_lines(p, w, cell * 10.0);
    if second > color.a {
        color = vec4<f32>(middle.rgb, second);
    }
    let third = major.a * grid_lines(p, w, cell * 100.0);
    if third > color.a {
        color = vec4<f32>(major.rgb, third);
    }
    let axis = 1.0 - smoothstep(vec2<f32>(0.8), vec2<f32>(1.6), abs(p) / max(w, vec2<f32>(1e-6)));
    let x_axis = projector.view_projection[2];
    let z_axis = projector.view_projection[3];
    color = mix(color, x_axis, axis.y);
    color = mix(color, z_axis, axis.x);
    // The last fraction of a degree melts into the horizon.
    color.a *= smoothstep(0.0, 0.012, abs(d.y));
    if color.a <= 0.003 {
        discard;
    }
    return color;
}
