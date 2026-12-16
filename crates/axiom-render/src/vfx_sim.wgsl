// Visual Effect simulation (compute). vfx_types.wgsl is prepended.
@group(0) @binding(0) var<uniform> step: Params;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;

fn hash(value: u32) -> u32 {
    var state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn random(state: ptr<function, u32>) -> f32 {
    *state = hash(*state);
    return f32(*state) / 4294967295.0;
}

fn random_direction(state: ptr<function, u32>) -> vec3<f32> {
    let z = random(state) * 2.0 - 1.0;
    let angle = random(state) * 6.2831853;
    let r = sqrt(max(1.0 - z * z, 0.0));
    return vec3<f32>(r * cos(angle), z, r * sin(angle));
}

fn spawn(index: u32) -> Particle {
    var state = hash(index ^ hash(step.counts.z));
    let kind = step.shape.x;
    var position = vec3<f32>(0.0);
    var direction = random_direction(&state);
    if kind > 0.5 && kind < 1.5 {
        position = direction * step.shape.y * pow(random(&state), 1.0 / 3.0);
    } else if kind > 1.5 && kind < 2.5 {
        let angle = random(&state) * 6.2831853;
        let radius = step.shape.y * sqrt(random(&state));
        position = vec3<f32>(radius * cos(angle), 0.0, radius * sin(angle));
        let cos_theta = mix(1.0, cos(step.shape.z), random(&state));
        let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
        let phi = random(&state) * 6.2831853;
        direction = vec3<f32>(sin_theta * cos(phi), cos_theta, sin_theta * sin(phi));
    } else if kind > 2.5 {
        position = (vec3<f32>(random(&state), random(&state), random(&state)) - vec3<f32>(0.5)) * step.box_size.xyz;
        direction = vec3<f32>(0.0, 1.0, 0.0);
    }
    let speed = mix(step.life_speed.z, step.life_speed.w, random(&state));
    var particle: Particle;
    particle.age = 0.0;
    particle.lifetime = mix(step.life_speed.x, step.life_speed.y, random(&state));
    if step.size.w > 0.5 {
        particle.position = (step.emitter * vec4<f32>(position, 1.0)).xyz;
        particle.velocity = normalize((step.emitter * vec4<f32>(direction, 0.0)).xyz + vec3<f32>(1e-9)) * speed;
    } else {
        particle.position = position;
        particle.velocity = direction * speed;
    }
    return particle;
}

@compute @workgroup_size(64)
fn cs_step(@builtin(global_invocation_id) id: vec3<u32>) {
    let capacity = step.counts.w;
    let index = id.x;
    if index >= capacity {
        return;
    }
    let offset = (index + capacity - step.counts.x) % capacity;
    if offset < step.counts.y {
        particles[index] = spawn(index + step.counts.z * 131u);
        return;
    }
    var particle = particles[index];
    if particle.age >= particle.lifetime {
        return;
    }
    let dt = step.size.z;
    let time = step.noise.w;
    var velocity = particle.velocity + step.gravity_drag.xyz * dt;
    let strength = step.noise.x;
    if strength > 0.0 {
        let f = step.noise.y;
        let p = particle.position * f;
        let force = vec3<f32>(
            sin(p.y + time * 1.3) + sin(p.z * 1.7 + time),
            sin(p.z + time * 1.1) + sin(p.x * 1.3 - time),
            sin(p.x + time * 0.9) + sin(p.y * 1.5 + time * 1.2),
        );
        velocity += force * strength * dt;
    }
    velocity *= max(1.0 - step.gravity_drag.w * dt, 0.0);
    var position = particle.position + velocity * dt;
    if step.noise.z != 0.0 {
        var centre = vec3<f32>(0.0);
        var axis = vec3<f32>(0.0, 1.0, 0.0);
        if step.size.w > 0.5 {
            centre = step.emitter[3].xyz;
            axis = normalize(step.emitter[1].xyz + vec3<f32>(1e-9));
        }
        position += cross(axis, position - centre) * step.noise.z * dt;
    }
    particle.position = position;
    particle.velocity = velocity;
    particle.age += dt;
    particles[index] = particle;
}

