//! Discrete AABB sweep-and-prune and sequential linear contact impulses.
use crate::{Body3d, GRAVITY, MAX_POSITION, MAX_SPEED};
use glam::Vec3;

const ITERATIONS: usize = 4;
const RESTITUTION_THRESHOLD: f32 = 0.5;

fn clamp_velocity(v: Vec3) -> Vec3 {
    v.clamp(Vec3::splat(-MAX_SPEED), Vec3::splat(MAX_SPEED))
}

fn keep_in_bounds(body: &mut Body3d) {
    for axis in 0..3 {
        if body.position[axis].abs() > MAX_POSITION {
            body.position[axis] = body.position[axis].clamp(-MAX_POSITION, MAX_POSITION);
            body.velocity[axis] = 0.0;
        }
    }
}

pub(crate) fn step(bodies: &mut [Body3d], dt: f32) {
    for body in bodies.iter_mut().filter(|body| body.inverse_mass > 0.0) {
        let velocity = clamp_velocity(Vec3::from_array(body.velocity) + Vec3::Y * GRAVITY * dt);
        body.velocity = velocity.to_array();
        body.position = (Vec3::from_array(body.position) + velocity * dt).to_array();
        keep_in_bounds(body);
    }

    // One scratch allocation per tick; refreshed each solver iteration because
    // positional correction can change the candidate intervals.
    let mut order = Vec::with_capacity(bodies.len());
    for _ in 0..ITERATIONS {
        order.clear();
        order.extend(bodies.iter().enumerate().map(|(i, body)| {
            (
                i,
                body.position[0] - body.half_extents[0],
                body.position[0] + body.half_extents[0],
            )
        }));
        order.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        for (i, &(a, _, max_x)) in order.iter().enumerate() {
            for &(b, min_x, _) in &order[i + 1..] {
                if min_x > max_x {
                    break;
                }
                let (left, right) = if a < b { (a, b) } else { (b, a) };
                let (before, after) = bodies.split_at_mut(right);
                resolve(&mut before[left], &mut after[0]);
            }
        }
    }

    for body in bodies.iter_mut().filter(|body| body.inverse_mass > 0.0) {
        keep_in_bounds(body);
    }
}

fn resolve(a: &mut Body3d, b: &mut Body3d) {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 {
        return;
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let delta = pb - pa;
    let overlap = Vec3::from_array(a.half_extents) + Vec3::from_array(b.half_extents) - delta.abs();
    if overlap.min_element() <= 0.0 {
        return;
    }
    let axis = if overlap.x <= overlap.y && overlap.x <= overlap.z {
        0
    } else if overlap.y <= overlap.z {
        1
    } else {
        2
    };
    let mut normal = Vec3::ZERO;
    normal[axis] = if delta[axis] < 0.0 { -1.0 } else { 1.0 };
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let correction = normal * overlap[axis];
    a.position = (pa - correction * weight_a).to_array();
    b.position = (pb + correction * weight_b).to_array();

    let va = Vec3::from_array(a.velocity);
    let vb = Vec3::from_array(b.velocity);
    let relative = vb - va;
    let normal_speed = relative.dot(normal);
    if normal_speed >= 0.0 {
        return;
    }
    let restitution = if normal_speed.abs() > RESTITUTION_THRESHOLD {
        a.restitution.min(b.restitution)
    } else {
        0.0
    };
    let speed_change = -(1.0 + restitution) * normal_speed;
    let tangent = relative - normal * normal_speed;
    let tangent_speed = tangent.length();
    let friction = (a.friction * b.friction).sqrt();
    let friction_change = if tangent_speed > 1e-6 {
        -tangent / tangent_speed * tangent_speed.min(speed_change * friction)
    } else {
        Vec3::ZERO
    };
    let change = normal * speed_change + friction_change;
    a.velocity = clamp_velocity(va - change * weight_a).to_array();
    b.velocity = clamp_velocity(vb + change * weight_b).to_array();
}
