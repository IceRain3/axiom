//! Oriented box narrowphase and conservative broadphase bounds.
use crate::{Body3d, ColliderShape};
use glam::Vec3;

fn axes(body: &Body3d) -> [Vec3; 3] {
    let q = body.orientation();
    [q * Vec3::X, q * Vec3::Y, q * Vec3::Z]
}

pub(crate) fn world_extents(body: &Body3d) -> Vec3 {
    let e = Vec3::from_array(body.half_extents);
    if body.shape == ColliderShape::Capsule && body.angular.is_some() {
        let radius = e.x;
        let axis = body.orientation() * Vec3::Y * (e.y - radius).max(0.0);
        return axis.abs() + Vec3::splat(radius);
    }
    if !body.oriented_box() {
        return e;
    }
    let [x, y, z] = axes(body);
    x.abs() * e.x + y.abs() * e.y + z.abs() * e.z
}

fn projected_radius(axes: [Vec3; 3], extents: Vec3, direction: Vec3) -> f32 {
    extents.x * axes[0].dot(direction).abs()
        + extents.y * axes[1].dot(direction).abs()
        + extents.z * axes[2].dot(direction).abs()
}

/// SAT over both face sets and all nondegenerate edge cross axes.
fn box_box(a: &Body3d, b: &Body3d, tolerance: f32) -> Option<(Vec3, f32)> {
    let aa = axes(a);
    let ab = axes(b);
    let ea = Vec3::from_array(a.half_extents);
    let eb = Vec3::from_array(b.half_extents);
    let delta = Vec3::from_array(b.position) - Vec3::from_array(a.position);
    let mut best = (Vec3::X, f32::INFINITY);
    let mut test = |axis: Vec3| -> bool {
        let length = axis.length();
        if length < 1e-6 {
            return true;
        }
        let axis = axis / length;
        let signed = delta.dot(axis);
        let overlap =
            projected_radius(aa, ea, axis) + projected_radius(ab, eb, axis) - signed.abs();
        if overlap < -tolerance {
            return false;
        }
        if overlap < best.1 {
            best = (if signed < 0.0 { -axis } else { axis }, overlap);
        }
        true
    };
    for axis in aa.into_iter().chain(ab) {
        if !test(axis) {
            return None;
        }
    }
    for a in aa {
        for b in ab {
            if !test(a.cross(b)) {
                return None;
            }
        }
    }
    Some(best)
}

/// Normal points from the sphere toward the oriented box.
fn sphere_box(sphere: &Body3d, body: &Body3d, tolerance: f32) -> Option<(Vec3, f32)> {
    let q = body.orientation();
    let center =
        q.conjugate() * (Vec3::from_array(sphere.position) - Vec3::from_array(body.position));
    let extents = Vec3::from_array(body.half_extents);
    let radius = sphere.half_extents[0];
    let delta = center.clamp(-extents, extents) - center;
    let distance = delta.length();
    if distance > radius + tolerance {
        return None;
    }
    if distance > 1e-7 {
        return Some((q * (delta / distance), radius - distance));
    }
    let faces = extents - center.abs();
    let axis = if faces.x <= faces.y && faces.x <= faces.z {
        0
    } else if faces.y <= faces.z {
        1
    } else {
        2
    };
    let mut normal = Vec3::ZERO;
    normal[axis] = if center[axis] < 0.0 { 1.0 } else { -1.0 };
    Some((q * normal, radius + faces[axis]))
}

pub(crate) fn oriented_contact(a: &Body3d, b: &Body3d, tolerance: f32) -> Option<(Vec3, f32)> {
    match (a.shape, b.shape) {
        (ColliderShape::Box, ColliderShape::Box) => box_box(a, b, tolerance),
        (ColliderShape::Sphere, ColliderShape::Box) => sphere_box(a, b, tolerance),
        (ColliderShape::Box, ColliderShape::Sphere) => {
            sphere_box(b, a, tolerance).map(|(n, d)| (-n, d))
        }
        _ => None,
    }
}

fn support_center(body: &Body3d, normal: Vec3) -> Vec3 {
    let center = Vec3::from_array(body.position);
    if body.shape == ColliderShape::Sphere {
        return center + normal * body.half_extents[0];
    }
    let q = body.orientation();
    let direction = q.conjugate() * normal;
    let mut support = Vec3::ZERO;
    for axis in 0..3 {
        if direction[axis].abs() > 1e-5 {
            support[axis] = body.half_extents[axis] * direction[axis].signum();
        }
    }
    center + q * support
}

fn closest_box(body: &Body3d, point: Vec3) -> Vec3 {
    let q = body.orientation();
    let center = Vec3::from_array(body.position);
    let e = Vec3::from_array(body.half_extents);
    center + q * (q.conjugate() * (point - center)).clamp(-e, e)
}

/// Single approximate contact point. Box faces use their support centers;
/// sphere/box pairs use the closest point on the box. Not a manifold.
pub(crate) fn contact_point(a: &Body3d, b: &Body3d, normal: Vec3) -> Vec3 {
    match (a.shape, b.shape) {
        (ColliderShape::Sphere, ColliderShape::Box) => {
            (support_center(a, normal) + closest_box(b, Vec3::from_array(a.position))) * 0.5
        }
        (ColliderShape::Box, ColliderShape::Sphere) => {
            (closest_box(a, Vec3::from_array(b.position)) + support_center(b, -normal)) * 0.5
        }
        _ => (support_center(a, normal) + support_center(b, -normal)) * 0.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn oriented_narrowphase_rejects_broadphase_false_positive() {
        let rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let body =
            Body3d::fixed_oriented_box([0.0; 3], [2.0, 0.2, 0.2], rotation.to_array()).unwrap();
        let outside = Body3d::dynamic_sphere([1.0, -1.0, 0.0], 0.1);
        assert!(world_extents(&body).x > 1.0);
        assert!(oriented_contact(&body, &outside, 0.0).is_none());
        let inside = Body3d::dynamic_sphere([1.0, 1.0, 0.0], 0.1);
        assert!(oriented_contact(&body, &inside, 0.0).is_some());
        let other =
            Body3d::fixed_oriented_box([1.0, -1.0, 0.0], [0.2; 3], rotation.to_array()).unwrap();
        assert!(oriented_contact(&body, &other, 0.0).is_none());
    }
}
