// Visual Effect particle and parameter layouts (see gpu3d/effects.rs).
struct Particle {
    position: vec3<f32>,
    age: f32,
    velocity: vec3<f32>,
    lifetime: f32,
}

struct Params {
    emitter: mat4x4<f32>,
    // kind (0 point, 1 sphere, 2 cone, 3 box), radius, cone angle (rad),
    // draw shape.
    shape: vec4<f32>,
    box_size: vec4<f32>,
    // lifetime min, max, speed min, max.
    life_speed: vec4<f32>,
    gravity_drag: vec4<f32>,
    // turbulence, frequency, swirl, time.
    noise: vec4<f32>,
    color_start: vec4<f32>,
    color_end: vec4<f32>,
    // size start, end, dt, world space.
    size: vec4<f32>,
    // spawn start, spawn count, seed, capacity.
    counts: vec4<u32>,
}

