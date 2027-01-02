// What shiny places reflect of the picture itself: looked for once for each
// place that is seen, in the picture that has just been drawn, and gathered
// over the last pictures. The next one is lit with it (`reflected_near` in
// mesh.wgsl).
struct Looking {
    // To the picture and back: of the world, and of what is drawn over it.
    world: mat4x4<f32>,
    front: mat4x4<f32>,
    world_back: mat4x4<f32>,
    front_back: mat4x4<f32>,
    // Where the camera was in the picture before.
    former: mat4x4<f32>,
    // w: how many pictures there were.
    eye: vec4<f32>,
    // Where the camera looks; w: 1 when it is orthographic.
    ahead: vec4<f32>,
    // How the depth goes with the way ahead: a + b / way, of an orthographic
    // camera a + b * way; z: 1 when the picture has a tone curve, w: 1 when
    // there is a picture before.
    shape: vec4<f32>,
    // Where the view begins on the picture, and how large it is.
    view: vec4<f32>,
    // How many steps, pixels of the picture for one of these, how many of the
    // light's pixels a metre is a metre away, the last level of the light.
    look: vec4<f32>,
}
@group(0) @binding(0) var<uniform> looking: Looking;
@group(0) @binding(1) var depths: texture_depth_2d;
// Which way a surface looks, how rough it is (1: nothing is seen in it), and
// whether it is over the world.
@group(0) @binding(2) var surfaces: texture_2d<f32>;
@group(0) @binding(3) var source: texture_2d<f32>;
// The light of the picture and its glare, smaller and smaller (history.wgsl).
@group(0) @binding(4) var lights: texture_2d<f32>;
@group(0) @binding(5) var glares: texture_2d<f32>;
@group(0) @binding(6) var linear_sampler: sampler;
// What was found before.
@group(0) @binding(7) var before_light: texture_2d<f32>;
@group(0) @binding(8) var before_place: texture_2d<f32>;

// What is nearer than this in the depth is over the world.
const FRONT = 0.99;

struct Found {
    // The light times how much of the reflection it is, and that.
    @location(0) light: vec4<f32>,
    // How far ahead the surface is, how many pictures were gathered, and which
    // way it looks.
    @location(1) place: vec4<f32>,
}

fn out_of(octal: vec2<f32>) -> vec3<f32> {
    let f = octal * 2.0 - 1.0;
    var n = vec3<f32>(f, 1.0 - abs(f.x) - abs(f.y));
    let under = max(-n.z, 0.0);
    n = vec3<f32>(n.xy - under * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)), n.z);
    return normalize(n);
}

// The pixel of a place on the view.
fn pixel_of(clip: vec4<f32>) -> vec2<i32> {
    let at = clip.xy / max(clip.w, 1e-6);
    let own = vec2<f32>(at.x + 1.0, 1.0 - at.y) * 0.5 * looking.view.zw;
    return vec2<i32>(looking.view.xy + clamp(own, vec2<f32>(0.0), looking.view.zw - 1.0));
}

// How far ahead a depth of the world is.
fn ahead_of(depth: f32) -> f32 {
    if depth <= 0.0 {
        return 1e6;
    }
    if looking.ahead.w > 0.5 {
        return (depth - looking.shape.x) / looking.shape.y;
    }
    return looking.shape.y / max(depth - looking.shape.x, 1e-9);
}

// How many levels up the light is blurred as wide as a place that large.
fn level_of(wide: f32, ahead: f32) -> f32 {
    let size = select(wide * looking.look.z / max(ahead, 1e-3), wide * looking.look.z, looking.ahead.w > 0.5);
    return clamp(log2(max(size, 1e-3)), 0.0, looking.look.w);
}

fn uv_of(clip: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(clip.x, -clip.y) / max(clip.w, 1e-6) * 0.5 + 0.5;
}

// The light of a place, blurred; `without`: how much of the glare is left out.
fn light_at(clip: vec4<f32>, level: f32, without: f32) -> vec4<f32> {
    let uv = uv_of(clip);
    // Where something over the world hides it, it is taken from around that.
    let last = min(5.0, looking.look.w);
    var both = textureSampleLevel(lights, linear_sampler, uv, level);
    if both.a < 0.5 {
        both += textureSampleLevel(lights, linear_sampler, uv, last) * 0.05;
    }
    if without > 0.0 {
        both = vec4<f32>(max(both.rgb - textureSampleLevel(glares, linear_sampler, uv, level).rgb * without, vec3<f32>(0.0)), both.a);
    }
    if both.a < 1e-3 {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(both.rgb / both.a, 1.0);
}

// How far a place is behind the glare around it, and its light there; `wide`:
// how large the place is, `looks`: four, that the pixels of the small levels
// are not seen, or one.
fn glare_at(place: vec3<f32>, wide: f32, looks: i32) -> vec4<f32> {
    let clip = looking.world * vec4<f32>(place, 1.0);
    if clip.w <= 1e-3 {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    let uv = uv_of(clip);
    let level = level_of(wide, clip.w);
    let texel = exp2(level) / vec2<f32>(textureDimensions(glares));
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < looks; i += 1) {
        let side = select(vec2<f32>(0.0), vec2<f32>(f32(i % 2), f32(i / 2)) - 0.5, looks > 1);
        sum += textureSampleLevel(glares, linear_sampler, uv + side * texel, level) / f32(looks);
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
fn glare_near(world: vec3<f32>, r: vec3<f32>, spread: f32, first: f32, far: f32, shift: f32) -> vec3<f32> {
    // Nothing shines anywhere: most pictures of a day.
    let all = textureSampleLevel(glares, linear_sampler, vec2<f32>(0.5), looking.look.w);
    if dot(all.rgb, vec3<f32>(1.0)) < 1e-4 {
        return vec3<f32>(0.0);
    }
    const STEPS = 16;
    let least = max(first, far * 0.002);
    let growth = pow(far / least, 1.0 / f32(STEPS - 1));
    // Elsewhere in each picture, that no step is seen.
    let begin = least * pow(growth, shift - 0.5);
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

// The way from a point along `r` until it leaves the picture.
fn room_on(from_clip: vec4<f32>, to_clip: vec4<f32>, far: f32) -> f32 {
    var end = far;
    for (var side = -1.0; side < 2.0; side += 2.0) {
        let there = from_clip.w * 0.99 - side * from_clip.xy;
        let less = side * to_clip.xy - to_clip.w * 0.99;
        end = min(end, select(far, there.x / less.x, less.x > 1e-9));
        end = min(end, select(far, there.y / less.y, less.y > 1e-9));
    }
    return max(end, 0.0);
}

// What meets the way of a reflection: its light times how much it is in the
// way, and that. `spread`: how wide the reflection is a metre away; `shift`:
// 0 to 1, where between two steps to look.
fn on_the_way(origin: vec3<f32>, n: vec3<f32>, r: vec3<f32>, ahead: f32, first: f32, spread: f32, shift: f32, without: f32, over: bool) -> vec4<f32> {
    let from_clip = looking.world * vec4<f32>(origin, 1.0);
    let to_clip = looking.world * vec4<f32>(r, 0.0);
    let inside = from_clip.w * 0.99 - abs(from_clip.xy);
    if min(inside.x, inside.y) <= 0.0 {
        return vec4<f32>(0.0);
    }
    let front_from = looking.front * vec4<f32>(origin, 1.0);
    let front_to = looking.front * vec4<f32>(r, 0.0);
    let far = ahead * 4.0 + 30.0;
    let end = room_on(from_clip, to_clip, far);
    let steps = i32(looking.look.x);
    let begin = max(min(first, end), 1e-5);
    let growth = pow(max(end, begin) / begin, 1.0 / f32(steps));
    let onward = dot(r, looking.ahead.xyz);
    var way = begin * pow(growth, shift);
    var before = 0.0;
    var above = -1.0;
    for (var i = 0; i < steps; i += 1) {
        let stride = way - before;
        let wide = way * spread;
        let clip = from_clip + to_clip * way;
        let depth = textureLoad(depths, pixel_of(clip), 0);
        // What is over the world hides what is there.
        if depth < FRONT {
            let deep = ahead + onward * way - ahead_of(depth) - first * 0.5;
            // Not what is far behind a thing: the reflection may pass there.
            if deep > 0.0 && deep < stride * 2.0 + wide {
                // Between the steps where it went in.
                let met = mix(before, way, clamp(above / min(above - deep, -1e-6), 0.0, 1.0));
                let there = from_clip + to_clip * met;
                return light_at(there, level_of(met * spread, there.w), without);
            }
            above = min(deep, 0.0);
        } else if over {
            // A thing that is over the world itself may be in its own way.
            let own = front_from + front_to * way;
            let seen = textureLoad(depths, pixel_of(own), 0);
            let deep = (seen - own.z / max(own.w, 1e-6));
            if seen >= FRONT && own.w > 0.0 && deep > 0.0 {
                let thick = looking.front * vec4<f32>(origin + r * way - looking.ahead.xyz * (stride * 2.0 + wide), 1.0);
                if seen < thick.z / max(thick.w, 1e-6) {
                    var color = textureLoad(source, pixel_of(own), 0).rgb;
                    if looking.shape.z > 0.5 {
                        color = color / max(vec3<f32>(1.0) - color, vec3<f32>(0.06));
                    }
                    return vec4<f32>(min(color, vec3<f32>(4.0)), 1.0);
                }
            }
        }
        before = way;
        way *= growth;
    }
    // Off the picture: things go on there as they are at its edge, but for
    // what is above.
    if end < far {
        let clip = from_clip + to_clip * end;
        let place = origin + r * end;
        let depth = textureLoad(depths, pixel_of(clip), 0);
        let there = ahead_of(select(depth, 0.0, depth >= FRONT));
        let onto = ahead + onward * end;
        var ground = looking.eye.xyz + (place - looking.eye.xyz) * there / max(onto, 1e-4);
        if looking.ahead.w > 0.5 {
            ground = place + looking.ahead.xyz * (there - onto);
        }
        let own = light_at(clip, max(level_of(there * 0.3, there), 3.0), without);
        // Not the surface itself, nor what is behind it; but a floor goes on
        // to below it.
        let above_it = dot(ground - origin, n) + first * 0.5;
        // As exactly as pixels tell.
        let higher = sign(above_it) * max(abs(above_it) - first, 0.0) / max(length(ground - origin), 1e-6);
        let hidden = depth >= FRONT;
        let below = smoothstep(0.0, 0.2, -r.y)
            * select(0.0, 1.0, hidden || (depth > 0.0 && ground.y < place.y + before * 0.3));
        let there_is = max(smoothstep(0.0, 0.1, higher), below * max(smoothstep(0.0, 0.1, -higher), select(0.0, 1.0, hidden)));
        let rest = (1.0 - smoothstep(-0.2, 0.4, r.y)) * there_is * own.a;
        return vec4<f32>(own.rgb * rest, rest);
    }
    return vec4<f32>(0.0);
}

// Numbers that are never alike beside each other, others in each picture.
fn noise(at: vec2<f32>, more: f32) -> f32 {
    let own = at + 5.588238 * (looking.eye.w % 64.0) + more;
    return fract(52.9829189 * fract(dot(own, vec2<f32>(0.06711056, 0.00583715))));
}

@vertex
fn vs_all(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}

@fragment
fn fs_reflect(@builtin(position) at: vec4<f32>) -> Found {
    let scale = looking.look.y;
    let none = Found(vec4<f32>(0.0), vec4<f32>(0.0));
    // One of the pixels for which this one is, the same in all pictures.
    let pixel = vec2<i32>(looking.view.xy + min(floor(at.xy) * scale, looking.view.zw - 1.0));
    let surface = textureLoad(surfaces, pixel, 0);
    let depth = textureLoad(depths, pixel, 0);
    if surface.b > 0.94 || depth <= 0.0 {
        return none;
    }
    let roughness = surface.b;
    let front = depth >= FRONT;
    let n = out_of(surface.rg);
    let on_view = (vec2<f32>(pixel) + 0.5 - looking.view.xy) / looking.view.zw;
    let clip = vec4<f32>(on_view.x * 2.0 - 1.0, 1.0 - on_view.y * 2.0, depth, 1.0);
    var back = looking.world_back * clip;
    if front {
        back = looking.front_back * clip;
    }
    let world = back.xyz / back.w;
    var v = normalize(looking.eye.xyz - world);
    if looking.ahead.w > 0.5 {
        v = -looking.ahead.xyz;
    }
    let ahead = max(dot(world - looking.eye.xyz, looking.ahead.xyz), 0.01);
    let flat = max(dot(n, v), 0.02);
    // As far as the surface goes within a pixel.
    let metre = select(2.0 * looking.look.z / ahead, 2.0 * looking.look.z, looking.ahead.w > 0.5);
    let first = clamp(1.5 / max(metre, 1e-3) / flat, ahead * 0.002, ahead * 0.05);
    let origin = world + n * first * 0.5;
    let alpha = roughness * roughness;
    let without = smoothstep(0.1, 0.25, roughness);
    // One way for each picture, all over the width of the reflection in time.
    let r = reflect(-v, n);
    let across = normalize(cross(r, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(r.y) > 0.9)));
    let up = cross(r, across);
    let turn = 6.2831853 * noise(at.xy, 0.0);
    let part = noise(at.yx, 17.0) * 0.7;
    let wide = 2.0 * alpha * sqrt(part / (1.0 - part));
    var way = normalize(r + (across * cos(turn) + up * sin(turn)) * wide);
    // None goes into the surface.
    way -= n * min(dot(way, n), 0.0) * 2.0;
    var found = on_the_way(origin, n, way, ahead, first, alpha * 0.5, noise(at.xy, 31.0), without, front);
    if without > 0.0 {
        found += vec4<f32>(glare_near(origin, r, alpha * 2.0, first, ahead * 4.0 + 30.0, noise(at.xy, 47.0)) * without, 0.0);
    }
    // With what was found before at this place.
    var count = 0.0;
    if looking.shape.w > 0.5 {
        let size = vec2<f32>(textureDimensions(before_light));
        var uv = at.xy / size;
        var was = ahead;
        if !front {
            let former = looking.former * vec4<f32>(world, 1.0);
            uv = uv_of(former);
            was = select(former.w, ahead, looking.ahead.w > 0.5);
        }
        if min(uv.x, uv.y) > 0.0 && max(uv.x, uv.y) < 1.0 {
            let corner = uv * size - 0.5;
            let base = floor(corner);
            let share = corner - base;
            var sum = vec4<f32>(0.0);
            var pictures = 0.0;
            var weight = 0.0;
            for (var i = 0; i < 4; i += 1) {
                let side = vec2<f32>(f32(i % 2), f32(i / 2));
                let own = vec2<i32>(clamp(base + side, vec2<f32>(0.0), size - 1.0));
                let place = textureLoad(before_place, own, 0);
                let near = mix(1.0 - share, share, side);
                let fits = near.x * near.y
                    * step(abs(place.x - was), was * 0.03 + 4.0 / max(metre, 1e-3) / flat)
                    * step(0.8, dot(out_of(place.zw), n)) * step(0.5, place.y);
                sum += textureLoad(before_light, own, 0) * fits;
                pictures += place.y * fits;
                weight += fits;
            }
            if weight > 0.01 {
                // A mirror has no noise, and what is in it moves on its own.
                count = min(pictures / weight, mix(1.0, 15.0, smoothstep(0.02, 0.2, roughness)));
                found = mix(sum / weight, found, 1.0 / (count + 1.0));
            }
        }
    }
    return Found(found, vec4<f32>(ahead, count + 1.0, surface.rg));
}
