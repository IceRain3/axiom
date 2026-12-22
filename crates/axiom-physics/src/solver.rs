//! Discrete AABB sweep-and-prune and sequential linear contact impulses.
use crate::geometry;
use crate::joints::Constraint;
use crate::parts::{self, Links};
use crate::shapes::{self, Shapes};
use crate::{
    ccd, joint3d, Body3d, ColliderShape, GRAVITY, MAX_ANGULAR_SPEED, MAX_POSITION, MAX_SPEED,
};
use glam::{Quat, Vec3};

const ITERATIONS: usize = 4;
/// Joint passes per iteration: joints converge slower than contacts.
const JOINT_PASSES: usize = 3;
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

#[cfg(test)]
pub(crate) fn step(bodies: &mut [Body3d], dt: f32) {
    step_full(bodies, dt, &[], &mut [], Vec::new(), &Shapes::default());
}

#[cfg(test)]
pub(crate) fn step_with_joints(bodies: &mut [Body3d], dt: f32, joints: &[Constraint]) {
    step_full(bodies, dt, joints, &mut [], Vec::new(), &Shapes::default());
}

/// One fixed step: velocities (gravity, drag, joint drives), positions,
/// then iterations of joints and contacts.
pub(crate) fn step_full(
    bodies: &mut [Body3d],
    dt: f32,
    distance: &[Constraint],
    joints: &mut [joint3d::Compiled],
    parts: Vec<parts::Compiled>,
    shapes: &Shapes,
) {
    let links = Links::new(parts, bodies.len());
    let fixed_boxes = if bodies.iter().any(|body| body.ccd) {
        bodies
            .iter()
            .filter(|body| body.inverse_mass == 0.0 && body.shape == ColliderShape::Box)
            .copied()
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let turning = !joints.is_empty() || !links.is_empty();
    let mut jointed = vec![false; if turning { bodies.len() } else { 0 }];
    joint3d::mark_jointed(joints, &mut jointed);
    for owner in links.owners() {
        jointed[owner] = true;
    }
    let ignored = joint3d::ignored_pairs(joints);
    for body in bodies.iter_mut().filter(|body| body.inverse_mass > 0.0) {
        let mut velocity =
            Vec3::from_array(body.velocity) + Vec3::Y * GRAVITY * body.gravity_scale * dt;
        if body.damping > 0.0 {
            velocity /= 1.0 + body.damping * dt;
        }
        body.velocity = clamp_velocity(velocity).to_array();
        if body.angular_damping > 0.0 {
            if let Some(angular) = &mut body.angular {
                angular.velocity = (Vec3::from_array(angular.velocity)
                    / (1.0 + body.angular_damping * dt))
                    .to_array();
            }
        }
        body.enforce_locks();
    }
    for joint in joints.iter_mut() {
        joint.drive(bodies, dt);
    }
    for (index, body) in bodies.iter_mut().enumerate() {
        if body.inverse_mass == 0.0 {
            continue;
        }
        let velocity = Vec3::from_array(body.velocity);
        if body.ccd && !fixed_boxes.is_empty() {
            sweep_body(body, &fixed_boxes, dt);
        } else {
            body.position = (Vec3::from_array(body.position) + velocity * dt).to_array();
        }
        keep_in_bounds(body);
        if body.shape != ColliderShape::Sphere || jointed.get(index).copied().unwrap_or(false) {
            integrate_rotation(body, dt);
        }
    }

    // One scratch allocation per tick; refreshed each solver iteration because
    // positional correction can change the candidate intervals.
    let mut order = Vec::with_capacity(bodies.len());
    let mut scratch = Vec::new();
    for _ in 0..ITERATIONS {
        for joint in distance {
            joint.solve(bodies);
        }
        for _ in 0..JOINT_PASSES {
            for joint in joints.iter_mut() {
                joint.solve(bodies, dt);
            }
        }
        links.pose(bodies);
        order.clear();
        order.extend(bodies.iter().enumerate().map(|(i, body)| {
            let extent = geometry::world_extents(body).x;
            (i, body.position[0] - extent, body.position[0] + extent)
        }));
        // A body that broke down touches nobody, or it would break them too.
        order.retain(|&(i, min_x, _)| {
            min_x.is_finite() && Vec3::from_array(bodies[i].position).is_finite()
        });
        order.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        for (i, &(a, _, max_x)) in order.iter().enumerate() {
            for &(b, min_x, _) in &order[i + 1..] {
                if min_x > max_x {
                    break;
                }
                let (left, right) = if a < b { (a, b) } else { (b, a) };
                let owners = (links.owner(left), links.owner(right));
                if owners.0 == owners.1 {
                    continue;
                }
                let pair = (owners.0.min(owners.1), owners.0.max(owners.1));
                if !ignored.is_empty() && ignored.binary_search(&pair).is_ok() {
                    continue;
                }
                if owners != (left, right) {
                    links.resolve(bodies, (left, right), shapes, &mut scratch);
                    continue;
                }
                let (before, after) = bodies.split_at_mut(right);
                if shapes::general(&before[left], &after[0]) {
                    resolve_general(&mut before[left], &mut after[0], shapes, &mut scratch);
                } else {
                    resolve(&mut before[left], &mut after[0]);
                }
            }
        }
    }

    for (index, body) in bodies.iter_mut().enumerate() {
        if body.inverse_mass == 0.0 {
            continue;
        }
        keep_in_bounds(body);
        body.limit_speed();
        if body.shape == ColliderShape::Sphere && !jointed.get(index).copied().unwrap_or(false) {
            integrate_rotation(body, dt);
        }
    }
    links.pose(bodies);
}

/// Pairs with a capsule or a static mesh: each contact moves the bodies
/// apart (by inverse mass) and exchanges an impulse at its point. A mesh
/// gives one contact per touching triangle, each found at the current
/// positions so neighbouring coplanar triangles do not push twice.
fn resolve_general(a: &mut Body3d, b: &mut Body3d, shapes: &Shapes, scratch: &mut Vec<u32>) {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return;
    }
    let a_mesh = shapes::is_mesh(a.shape);
    if a_mesh || shapes::is_mesh(b.shape) {
        let (shape, mesh_body, flip) = if a_mesh {
            (b, &*a, false)
        } else {
            (a, &*b, true)
        };
        let Some(mesh) = shapes.get(mesh_body.mesh) else {
            return;
        };
        let mut fixed = *mesh_body;
        shapes::mesh_candidates(shape, mesh_body, mesh, 0.0, scratch);
        for &triangle in scratch.iter() {
            let Some(contact) =
                shapes::mesh_triangle_contact(shape, mesh_body, mesh, triangle, 0.0)
            else {
                continue;
            };
            if contact.depth <= 0.0 {
                continue;
            }
            // Normal from the mesh toward the shape: the mesh is "a".
            let _ = flip;
            apply_contact(&mut fixed, shape, contact, shape.inverse_mass);
        }
        return;
    }
    if let Some(contact) = shapes::contact(a, b, shapes, 0.0) {
        if contact.depth > 0.0 {
            apply_contact(a, b, contact, mass);
        }
    }
}

pub(crate) fn apply_contact(a: &mut Body3d, b: &mut Body3d, contact: shapes::Contact, mass: f32) {
    let correction = contact.normal * contact.depth;
    a.position = (Vec3::from_array(a.position)
        - correction * (a.inverse_mass / mass) * a.linear_mask())
    .to_array();
    b.position = (Vec3::from_array(b.position)
        + correction * (b.inverse_mass / mass) * b.linear_mask())
    .to_array();
    resolve_at_point(a, b, contact.normal, contact.point, mass);
    a.enforce_locks();
    b.enforce_locks();
}

fn integrate_rotation(body: &mut Body3d, dt: f32) {
    if let Some(angular) = &mut body.angular {
        let delta = Quat::from_scaled_axis(Vec3::from_array(angular.velocity) * dt);
        angular.orientation = (delta * Quat::from_array(angular.orientation))
            .normalize()
            .to_array();
    }
}

fn resolve(a: &mut Body3d, b: &mut Body3d) {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return;
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let Some((normal, depth)) = contact(a, b) else {
        return;
    };
    let oriented = a.oriented_box() || b.oriented_box();
    let point = oriented.then(|| geometry::contact_point(a, b, normal));
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let correction = normal * depth;
    a.position = (pa - correction * weight_a * a.linear_mask()).to_array();
    b.position = (pb + correction * weight_b * b.linear_mask()).to_array();

    if let Some(point) = point {
        resolve_at_point(a, b, normal, point, mass);
    } else {
        resolve_velocity(a, b, normal, mass);
    }
    a.enforce_locks();
    b.enforce_locks();
}

fn surface_velocity(body: &Body3d, offset: Vec3) -> Vec3 {
    Vec3::from_array(body.velocity)
        + body.angular.map_or(Vec3::ZERO, |angular| {
            Vec3::from_array(angular.velocity).cross(offset)
        })
}

fn angular_effect(body: &Body3d, offset: Vec3, axis: Vec3, weight: f32) -> f32 {
    body.angular_response(offset.cross(axis), weight)
        .cross(offset)
        .dot(axis)
        .max(0.0)
}

fn apply_change(body: &mut Body3d, offset: Vec3, change: Vec3, weight: f32) {
    let angular_change = body.angular_response(offset.cross(change), weight);
    body.velocity = clamp_velocity(Vec3::from_array(body.velocity) + change * weight).to_array();
    if let Some(angular) = &mut body.angular {
        angular.velocity = (Vec3::from_array(angular.velocity) + angular_change)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
}

/// Single-point contact impulse for oriented shapes, using world inertia
/// and recomputed tangential velocity after the normal impulse.
fn resolve_at_point(a: &mut Body3d, b: &mut Body3d, normal: Vec3, point: Vec3, mass: f32) {
    let ra = point - Vec3::from_array(a.position);
    let rb = point - Vec3::from_array(b.position);
    let wa = a.inverse_mass / mass;
    let wb = b.inverse_mass / mass;
    let relative = surface_velocity(b, rb) - surface_velocity(a, ra);
    let speed = relative.dot(normal);
    if speed >= 0.0 {
        return;
    }
    let restitution = if speed.abs() > RESTITUTION_THRESHOLD {
        a.restitution.min(b.restitution)
    } else {
        0.0
    };
    let effective = 1.0 + angular_effect(a, ra, normal, wa) + angular_effect(b, rb, normal, wb);
    let normal_change = -(1.0 + restitution) * speed / effective;
    apply_change(a, ra, -normal * normal_change, wa);
    apply_change(b, rb, normal * normal_change, wb);
    let relative = surface_velocity(b, rb) - surface_velocity(a, ra);
    let tangent = relative - normal * relative.dot(normal);
    let speed = tangent.length();
    if speed > 1e-6 {
        let tangent = tangent / speed;
        let effective =
            1.0 + angular_effect(a, ra, tangent, wa) + angular_effect(b, rb, tangent, wb);
        let friction = (a.friction * b.friction).sqrt();
        let change = tangent * (speed / effective).min(normal_change * friction);
        apply_change(a, ra, change, wa);
        apply_change(b, rb, -change, wb);
    }
}

fn sweep_body(body: &mut Body3d, fixed_boxes: &[Body3d], dt: f32) {
    let mut remaining = dt;
    // Stop at the last safe position if too many impacts occur in one tick.
    for _ in 0..4 {
        let start = Vec3::from_array(body.position);
        let displacement = Vec3::from_array(body.velocity) * remaining;
        let mut closest = None;
        for obstacle in fixed_boxes {
            if !body.collision.allows(obstacle.collision) {
                continue;
            }
            if let Some(hit) =
                ccd::sweep_sphere_box(start, displacement, body.half_extents[0], obstacle)
            {
                if closest.as_ref().is_none_or(|(time, _, _)| hit.0 < *time) {
                    closest = Some((hit.0, hit.1, obstacle));
                }
            }
        }
        let Some((time, outward, obstacle)) = closest else {
            body.position = (start + displacement).to_array();
            return;
        };
        body.position = (start + displacement * time + outward * 0.0001).to_array();
        let mut fixed = *obstacle;
        let mass = body.inverse_mass;
        resolve_velocity(body, &mut fixed, -outward, mass);
        remaining *= 1.0 - time;
        if remaining <= 1e-7 {
            return;
        }
    }
}

fn resolve_velocity(a: &mut Body3d, b: &mut Body3d, normal: Vec3, mass: f32) {
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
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
    if a.angular.is_some() || b.angular.is_some() {
        resolve_angular_friction(a, b, normal, speed_change, mass);
        return;
    }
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

// The normal impulse passes through each sphere center. Only the tangential
// impulse produces torque. AABB bodies and nonrotating spheres have zero
// inverse angular inertia, preserving their previous translational behavior.
fn resolve_angular_friction(
    a: &mut Body3d,
    b: &mut Body3d,
    normal: Vec3,
    speed_change: f32,
    mass: f32,
) {
    // Express impulses in velocity-change units (multiplied by total inverse
    // mass) to avoid overflow for very heavy bodies.
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let ia = if a.angular.is_some() {
        2.5 * weight_a / a.half_extents[0].powi(2)
    } else {
        0.0
    };
    let ib = if b.angular.is_some() {
        2.5 * weight_b / b.half_extents[0].powi(2)
    } else {
        0.0
    };
    let ra = normal * a.half_extents[0];
    let rb = -normal * b.half_extents[0];
    let va = Vec3::from_array(a.velocity);
    let vb = Vec3::from_array(b.velocity);
    let surface_a = a
        .angular
        .map_or(va, |state| va + Vec3::from_array(state.velocity).cross(ra));
    let surface_b = b
        .angular
        .map_or(vb, |state| vb + Vec3::from_array(state.velocity).cross(rb));
    let relative = surface_b - surface_a;
    let tangent = relative - normal * relative.dot(normal);
    let tangent_speed = tangent.length();
    let effective = 1.0 + ia * ra.length_squared() + ib * rb.length_squared();
    let friction = (a.friction * b.friction).sqrt();
    let jt = if tangent_speed > 1e-6 {
        -tangent / tangent_speed * (tangent_speed / effective).min(speed_change * friction)
    } else {
        Vec3::ZERO
    };
    let change = normal * speed_change + jt;
    a.velocity = clamp_velocity(va - change * weight_a).to_array();
    b.velocity = clamp_velocity(vb + change * weight_b).to_array();
    if let Some(state) = &mut a.angular {
        state.velocity = (Vec3::from_array(state.velocity) - ra.cross(jt) * ia)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
    if let Some(state) = &mut b.angular {
        state.velocity = (Vec3::from_array(state.velocity) + rb.cross(jt) * ib)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
}

// All normals point from A toward B, so the existing impulse/correction
// convention remains identical for every shape pair.
fn contact(a: &Body3d, b: &Body3d) -> Option<(Vec3, f32)> {
    if a.oriented_box() || b.oriented_box() {
        return geometry::oriented_contact(a, b, 0.0).filter(|(_, depth)| *depth > 0.0);
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let delta = pb - pa;
    let ea = Vec3::from_array(a.half_extents);
    let eb = Vec3::from_array(b.half_extents);
    let overlap = ea + eb - delta.abs();
    if overlap.min_element() <= 0.0 {
        return None;
    }
    match (a.shape, b.shape) {
        (ColliderShape::Box, ColliderShape::Box) => {
            let axis = smallest_axis(overlap);
            Some((axis_normal(axis, delta[axis]), overlap[axis]))
        }
        (ColliderShape::Sphere, ColliderShape::Sphere) => {
            let radius = ea.x + eb.x;
            let d2 = delta.length_squared();
            if d2 >= radius * radius {
                return None;
            }
            let distance = d2.sqrt();
            let normal = if distance > 0.0 {
                delta / distance
            } else {
                Vec3::X
            };
            Some((normal, radius - distance))
        }
        (ColliderShape::Sphere, ColliderShape::Box) => sphere_box(pa - pb, ea.x, eb),
        (ColliderShape::Box, ColliderShape::Sphere) => {
            sphere_box(pb - pa, eb.x, ea).map(|(n, depth)| (-n, depth))
        }
        // Capsules and meshes take resolve_general.
        _ => None,
    }
}

fn smallest_axis(v: Vec3) -> usize {
    if v.x <= v.y && v.x <= v.z {
        0
    } else if v.y <= v.z {
        1
    } else {
        2
    }
}

fn axis_normal(axis: usize, side: f32) -> Vec3 {
    let mut normal = Vec3::ZERO;
    normal[axis] = if side < 0.0 { -1.0 } else { 1.0 };
    normal
}

/// Sphere center relative to box center. Outside: closest point on box.
/// Inside/on boundary: choose nearest escape face with stable axis tie-break.
fn sphere_box(center: Vec3, radius: f32, extents: Vec3) -> Option<(Vec3, f32)> {
    let toward_box = center.clamp(-extents, extents) - center;
    let d2 = toward_box.length_squared();
    if d2 >= radius * radius {
        return None;
    }
    if d2 > 0.0 {
        let distance = d2.sqrt();
        Some((toward_box / distance, radius - distance))
    } else {
        let faces = extents - center.abs();
        let axis = smallest_axis(faces);
        Some((-axis_normal(axis, center[axis]), radius + faces[axis]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terrain() -> (Body3d, Shapes) {
        // A 20 m slope-free grid of triangles, 2 m cells.
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for z in 0..=10 {
            for x in 0..=10 {
                vertices.push([x as f32 * 2.0 - 10.0, 0.0, z as f32 * 2.0 - 10.0]);
            }
        }
        for z in 0..10u32 {
            for x in 0..10u32 {
                let i = z * 11 + x;
                triangles.push([i, i + 11, i + 1]);
                triangles.push([i + 1, i + 11, i + 12]);
            }
        }
        let mut shapes = Shapes::default();
        shapes.insert(
            7,
            std::sync::Arc::new(shapes::TriMesh::new(vertices, triangles, true).unwrap()),
        );
        let mut ground = Body3d::fixed([0.0; 3], [10.0, 0.01, 10.0]);
        ground.shape = ColliderShape::Terrain;
        ground.mesh = 7;
        (ground, shapes)
    }

    #[test]
    fn capsules_spheres_and_boxes_land_on_meshes_and_rest() {
        let (ground, shapes) = terrain();
        let mut capsule = Body3d::dynamic([0.3, 3.0, 0.7], [0.4, 1.0, 0.4]);
        capsule.shape = ColliderShape::Capsule;
        let mut tumbling = Body3d::rotating_box([3.1, 2.0, -2.9], [0.5; 3]);
        tumbling.angular.as_mut().unwrap().velocity = [1.0, 0.0, 2.0];
        let ball = Body3d::rolling_sphere([-3.0, 1.5, 3.0], 0.5);
        let mut bodies = [ground, capsule, tumbling, ball];
        for _ in 0..240 {
            step_full(&mut bodies, 1.0 / 60.0, &[], &mut [], Vec::new(), &shapes);
        }
        assert!(
            (bodies[1].position[1] - 1.0).abs() < 0.03,
            "{:?}",
            bodies[1].position
        );
        assert!(bodies[1].velocity[1].abs() < 0.1);
        let cube = bodies[2].position[1];
        assert!((0.45..0.9).contains(&cube), "{cube}");
        assert!(
            (bodies[3].position[1] - 0.5).abs() < 0.03,
            "{:?}",
            bodies[3].position
        );
        // A capsule lying along X rests at its radius.
        let mut lying = Body3d::dynamic([0.0, 2.0, 0.0], [0.4, 1.0, 0.4]);
        lying.shape = ColliderShape::Capsule;
        lying.angular = Some(crate::AngularMotion {
            orientation: shapes::axis_rotation(0).to_array(),
            velocity: [0.0; 3],
        });
        lying.locks = crate::lock::ALL_ROTATION;
        let mut bodies = [ground, lying];
        for _ in 0..180 {
            step_full(&mut bodies, 1.0 / 60.0, &[], &mut [], Vec::new(), &shapes);
        }
        assert!(
            (bodies[1].position[1] - 0.4).abs() < 0.03,
            "{:?}",
            bodies[1].position
        );
        assert!(
            bodies[1]
                .orientation()
                .angle_between(shapes::axis_rotation(0))
                < 1e-4
        );
    }

    #[test]
    fn frozen_axes_stay_put() {
        let floor = Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]);
        let mut slider = Body3d::rotating_box([0.0, 2.0, 0.0], [0.5; 3]);
        slider.velocity = [3.0, 0.0, 2.0];
        slider.angular.as_mut().unwrap().velocity = [0.0, 4.0, 3.0];
        slider.locks = crate::lock::POSITION[0] | crate::lock::ROTATION[1];
        let mut bodies = [floor, slider];
        for _ in 0..120 {
            step(&mut bodies, 1.0 / 60.0);
        }
        assert_eq!(bodies[1].position[0], 0.0);
        assert!(bodies[1].position[2] > 0.5, "moves in Z");
        assert!(bodies[1].position[1] < 1.0, "falls");
        assert_eq!(bodies[1].angular.unwrap().velocity[1], 0.0);
    }

    #[test]
    fn contact_masks_require_both_bodies_to_opt_in() {
        let mut a = Body3d::fixed([0.0; 3], [0.5; 3]);
        let mut b = Body3d::dynamic([0.75, 0.0, 0.0], [0.5; 3]);
        a.collision = crate::CollisionFilter { layers: 1, mask: 2 };
        b.collision = crate::CollisionFilter { layers: 2, mask: 0 };
        let original = b;
        resolve(&mut a, &mut b);
        assert_eq!(b, original);
        b.collision.mask = 1;
        resolve(&mut a, &mut b);
        assert_eq!(b.position[0], 1.0);
    }

    #[test]
    fn ccd_ignores_masked_static_boxes() {
        let mut wall = Body3d::fixed([0.0; 3], [0.05, 2.0, 2.0]);
        wall.collision.layers = 2;
        let mut sphere = Body3d::dynamic_sphere([-1.0, 0.0, 0.0], 0.2);
        sphere.ccd = true;
        sphere.velocity = [120.0, 0.0, 0.0];
        sphere.collision.mask = 1;
        let mut pass = [wall, sphere];
        step(&mut pass, 1.0 / 60.0);
        assert!(pass[1].position[0] > 0.5);
        sphere.collision.mask = 2;
        let mut collide = [wall, sphere];
        step(&mut collide, 1.0 / 60.0);
        assert!(collide[1].position[0] < -0.2);
    }

    #[test]
    fn spherical_narrowphase_rejects_aabb_false_positives() {
        let a = Body3d::fixed_sphere([0.0; 3], 0.5);
        let b = Body3d::dynamic_sphere([0.9, 0.9, 0.0], 0.5);
        assert!(contact(&a, &b).is_none());
        let box_body = Body3d::fixed([0.0; 3], [0.5; 3]);
        assert!(contact(&box_body, &b).is_none());
        assert!(contact(&b, &box_body).is_none());
    }

    #[test]
    fn corner_normal_and_reversed_pair_agree() {
        let box_body = Body3d::fixed([0.0; 3], [0.5; 3]);
        let sphere = Body3d::dynamic_sphere([0.8, 0.8, 0.0], 0.5);
        let (normal, depth) = contact(&box_body, &sphere).unwrap();
        let (reverse, reversed_depth) = contact(&sphere, &box_body).unwrap();
        assert!((normal - Vec3::new(1.0, 1.0, 0.0).normalize()).length() < 1e-6);
        assert!((depth - (0.5 - 0.18f32.sqrt())).abs() < 1e-6);
        assert_eq!(normal, -reverse);
        assert_eq!(depth, reversed_depth);
    }

    #[test]
    fn very_heavy_rotating_sphere_contact_remains_finite() {
        let mut floor = Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]);
        let mut sphere = Body3d::rolling_sphere([0.0, 0.4, 0.0], 0.5);
        sphere.inverse_mass = f32::MIN_POSITIVE;
        sphere.velocity = [2.0, -100.0, 0.0];
        resolve(&mut floor, &mut sphere);
        assert!(sphere.validate().is_ok());
        assert_eq!(floor.velocity, [0.0; 3]);
    }

    #[test]
    fn coincident_and_embedded_centers_separate_finitely() {
        let mut a = Body3d::fixed_sphere([0.0; 3], 0.5);
        let mut b = Body3d::dynamic_sphere([0.0; 3], 0.5);
        resolve(&mut a, &mut b);
        assert_eq!(b.position, [1.0, 0.0, 0.0]);
        let mut box_body = Body3d::fixed([0.0; 3], [0.5, 1.0, 2.0]);
        b.position = [0.0; 3];
        resolve(&mut box_body, &mut b);
        assert_eq!(b.position, [1.0, 0.0, 0.0]);
        assert!(b.validate().is_ok());
    }
}
