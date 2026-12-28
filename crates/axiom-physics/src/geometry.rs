//! Oriented box narrowphase and conservative broadphase bounds.
use crate::{Body3d, ColliderShape};
use glam::{Mat3, Vec3};

fn axes(body: &Body3d) -> [Vec3; 3] {
    let turn = Mat3::from_quat(body.orientation());
    [turn.x_axis, turn.y_axis, turn.z_axis]
}

pub(crate) fn world_extents(body: &Body3d) -> Vec3 {
    if body.shape == ColliderShape::None {
        return Vec3::ZERO;
    }
    let e = Vec3::from_array(body.half_extents);
    if body.shape == ColliderShape::Capsule && body.angular.is_some() {
        let radius = e.x;
        let axis = body.orientation() * Vec3::Y * (e.y - radius).max(0.0);
        return axis.abs() + Vec3::splat(radius);
    }
    if !body.oriented_box() && body.shape != ColliderShape::Convex {
        return e;
    }
    let [x, y, z] = axes(body);
    x.abs() * e.x + y.abs() * e.y + z.abs() * e.z
}

/// SAT over both face sets and all nondegenerate edge cross axes, in the
/// frame of the first box.
fn box_box(a: &Body3d, b: &Body3d, tolerance: f32) -> Option<(Vec3, f32)> {
    let delta = Vec3::from_array(b.position) - Vec3::from_array(a.position);
    let (ea, eb) = (
        Vec3::from_array(a.half_extents),
        Vec3::from_array(b.half_extents),
    );
    let far = ea.length() + eb.length() + tolerance;
    if delta.length_squared() > far * far {
        return None;
    }
    let (ra, rb) = (
        Mat3::from_quat(a.orientation()),
        Mat3::from_quat(b.orientation()),
    );
    let away = ra.transpose() * delta;
    // The axes of `b` in the frame of `a`.
    let turn = ra.transpose() * rb;
    let size = Mat3::from_cols(turn.x_axis.abs(), turn.y_axis.abs(), turn.z_axis.abs());
    let mut best = (0, f32::INFINITY, 0.0);
    // `margin`: how much shallower than the best so far the axis must be.
    // Lying boxes have several nearly equal axes; faces of the first box,
    // then of the second, win over edges, so that the choice is steady.
    let mut test = |axis: usize, overlap: f32, signed: f32, margin: f32| -> bool {
        if overlap < -tolerance {
            return false;
        }
        if overlap + margin < best.1 {
            best = (axis, overlap, signed);
        }
        true
    };
    let reach = ea + size * eb;
    for axis in 0..3 {
        if !test(axis, reach[axis] - away[axis].abs(), away[axis], 0.0) {
            return None;
        }
    }
    for axis in 0..3 {
        let signed = turn.col(axis).dot(away);
        let overlap = eb[axis] + size.col(axis).dot(ea) - signed.abs();
        if !test(3 + axis, overlap, signed, 1e-4) {
            return None;
        }
    }
    for i in 0..3 {
        let (i1, i2) = ((i + 1) % 3, (i + 2) % 3);
        for j in 0..3 {
            let (j1, j2) = ((j + 1) % 3, (j + 2) % 3);
            let (along, wide) = (turn.col(j), size.col(j));
            // The cross product of the two edges.
            let length = (along[i1] * along[i1] + along[i2] * along[i2]).sqrt();
            if length < 1e-6 {
                continue;
            }
            let signed = away[i2] * along[i1] - away[i1] * along[i2];
            let sum = ea[i1] * wide[i2]
                + ea[i2] * wide[i1]
                + eb[j1] * size.col(j2)[i]
                + eb[j2] * size.col(j1)[i];
            let overlap = (sum - signed.abs()) / length;
            if !test(6 + i * 3 + j, overlap, signed, 1e-3) {
                return None;
            }
        }
    }
    let (axis, overlap, signed) = best;
    let normal = match axis {
        0..3 => ra.col(axis),
        3..6 => rb.col(axis - 3),
        _ => ra
            .col((axis - 6) / 3)
            .cross(rb.col((axis - 6) % 3))
            .normalize(),
    };
    Some((if signed < 0.0 { -normal } else { normal }, overlap))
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

/// Most points of two touching faces: a rectangle cut by a rectangle.
pub(crate) const MAX_POINTS: usize = 8;

/// Where two boxes touch: points and how deep each is (negative: the gap
/// still between the boxes there).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Manifold {
    points: [(Vec3, f32); MAX_POINTS],
    count: usize,
}

impl Manifold {
    fn new() -> Self {
        Self {
            points: [(Vec3::ZERO, 0.0); MAX_POINTS],
            count: 0,
        }
    }

    fn push(&mut self, point: Vec3, depth: f32) {
        if self.count < MAX_POINTS {
            self.points[self.count] = (point, depth);
            self.count += 1;
        }
    }

    pub(crate) fn points(&self) -> &[(Vec3, f32)] {
        &self.points[..self.count]
    }
}

/// The axis of a box nearest to `direction`: index, and its cosine.
fn nearest_axis(axes: [Vec3; 3], direction: Vec3) -> (usize, f32) {
    let mut best = (0, 0.0f32);
    for (index, axis) in axes.into_iter().enumerate() {
        let cosine = axis.dot(direction);
        if cosine.abs() > best.1.abs() {
            best = (index, cosine);
        }
    }
    best
}

/// Points where the boxes touch along `normal` (from `a` toward `b`), those
/// at most `gap` apart included: the face of one cut by the face of the
/// other, or the nearest points of two edges.
pub(crate) fn box_manifold(a: &Body3d, b: &Body3d, normal: Vec3, depth: f32, gap: f32) -> Manifold {
    let (axes_a, axes_b) = (axes(a), axes(b));
    let (face_a, cos_a) = nearest_axis(axes_a, normal);
    let (face_b, cos_b) = nearest_axis(axes_b, normal);
    let mut out = Manifold::new();
    if cos_a.abs().max(cos_b.abs()) < 0.999 {
        // Two edges cross.
        let edge = |body: &Body3d, axes: [Vec3; 3], toward: Vec3| {
            let e = Vec3::from_array(body.half_extents);
            let along = (0..3)
                .min_by(|&i, &j| {
                    let cosine = |k: usize| axes[k].dot(toward).abs();
                    cosine(i).total_cmp(&cosine(j))
                })
                .unwrap_or(0);
            let mut middle = Vec3::from_array(body.position);
            for axis in (0..3).filter(|axis| *axis != along) {
                middle += axes[axis] * e[axis] * axes[axis].dot(toward).signum();
            }
            let half = axes[along] * e[along];
            (middle - half, middle + half)
        };
        let (a0, a1) = edge(a, axes_a, normal);
        let (b0, b1) = edge(b, axes_b, -normal);
        let (on_a, on_b) = crate::shapes::segment_segment(a0, a1, b0, b1);
        out.push((on_a + on_b) * 0.5, depth);
        return out;
    }
    // The face more squarely across the normal is the plane, the other
    // box's face is cut by its sides. Nearly equal: always the first one.
    let first = cos_a.abs() + 1e-3 >= cos_b.abs();
    let (body, plane_axes, face, cosine, other, other_axes) = if first {
        (a, axes_a, face_a, cos_a, b, axes_b)
    } else {
        (b, axes_b, face_b, -cos_b, a, axes_a)
    };
    let out_of_plane = plane_axes[face] * cosine.signum();
    let half = Vec3::from_array(body.half_extents);
    let centre = Vec3::from_array(body.position);
    let other_half = Vec3::from_array(other.half_extents);
    let (cut, cut_cosine) = nearest_axis(other_axes, -out_of_plane);
    let middle =
        Vec3::from_array(other.position) + other_axes[cut] * other_half[cut] * cut_cosine.signum();
    let (u, v) = ((cut + 1) % 3, (cut + 2) % 3);
    let (eu, ev) = (other_axes[u] * other_half[u], other_axes[v] * other_half[v]);
    let mut polygon = [Vec3::ZERO; MAX_POINTS];
    polygon[..4].copy_from_slice(&[
        middle + eu + ev,
        middle - eu + ev,
        middle - eu - ev,
        middle + eu - ev,
    ]);
    let mut count = 4;
    for side in [(face + 1) % 3, (face + 2) % 3] {
        for sign in [1.0, -1.0] {
            let axis = plane_axes[side] * sign;
            let limit = half[side] + centre.dot(axis);
            let mut kept = [Vec3::ZERO; MAX_POINTS];
            let mut next = 0;
            for index in 0..count {
                let (p, q) = (polygon[index], polygon[(index + 1) % count]);
                let (dp, dq) = (p.dot(axis) - limit, q.dot(axis) - limit);
                if dp <= 0.0 && next < MAX_POINTS {
                    kept[next] = p;
                    next += 1;
                }
                if (dp < 0.0) != (dq < 0.0) && dp != 0.0 && dq != 0.0 && next < MAX_POINTS {
                    kept[next] = p + (q - p) * (dp / (dp - dq));
                    next += 1;
                }
            }
            (polygon, count) = (kept, next);
        }
    }
    let plane = half[face] + centre.dot(out_of_plane);
    for point in &polygon[..count] {
        let deep = plane - point.dot(out_of_plane);
        if deep >= -gap {
            out.push(*point + out_of_plane * (deep * 0.5), deep);
        }
    }
    if out.count == 0 {
        // Only a corner reaches the other box, beside its face.
        let point = closest_box(a, support_center(b, -normal));
        out.push(point, depth);
    }
    out
}

/// One point for the whole contact of a pair with a box: the middle of the
/// touching faces, or the nearest point of the box to a sphere.
pub(crate) fn contact_point(a: &Body3d, b: &Body3d, normal: Vec3, depth: f32) -> Vec3 {
    match (a.shape, b.shape) {
        (ColliderShape::Sphere, ColliderShape::Box) => {
            (support_center(a, normal) + closest_box(b, Vec3::from_array(a.position))) * 0.5
        }
        (ColliderShape::Box, ColliderShape::Sphere) => {
            (closest_box(a, Vec3::from_array(b.position)) + support_center(b, -normal)) * 0.5
        }
        _ => {
            let manifold = box_manifold(a, b, normal, depth, 0.005);
            let points = manifold.points();
            points.iter().map(|(point, _)| *point).sum::<Vec3>() / points.len() as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    /// Every axis asked by itself, as it is written in books.
    fn plainly(a: &Body3d, b: &Body3d) -> Option<f32> {
        let (aa, ab) = (axes(a), axes(b));
        let delta = Vec3::from_array(b.position) - Vec3::from_array(a.position);
        let mut all = [aa, ab].concat();
        all.extend(aa.iter().flat_map(|a| ab.iter().map(|b| a.cross(*b))));
        let reach = |body: &Body3d, axes: [Vec3; 3], along: Vec3| {
            let sides = axes.iter().zip(body.half_extents);
            sides
                .map(|(axis, half)| axis.dot(along).abs() * half)
                .sum::<f32>()
        };
        let depths = all.iter().filter(|axis| axis.length() > 1e-3).map(|axis| {
            let along = axis.normalize();
            reach(a, aa, along) + reach(b, ab, along) - delta.dot(along).abs()
        });
        Some(depths.fold(f32::INFINITY, f32::min)).filter(|depth| *depth >= 0.0)
    }

    #[test]
    fn boxes_are_as_deep_as_their_shallowest_axis() {
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        let (mut met, mut apart) = (0, 0);
        for _ in 0..3000 {
            let mut body = |size: f32| {
                let half = [0; 3].map(|_| 0.2 + 0.5 * next().abs());
                let turn = Quat::from_xyzw(next(), next(), next(), next() + 0.01).normalize();
                let at = [0; 3].map(|_| next() * size);
                Body3d::fixed_oriented_box(at, half, turn.to_array()).unwrap()
            };
            let (a, b) = (body(0.8), body(0.8));
            let found = oriented_contact(&a, &b, 0.0);
            match (found, plainly(&a, &b)) {
                (Some((normal, depth)), Some(wanted)) => {
                    met += 1;
                    assert!((depth - wanted).abs() < 2e-3, "{depth} {wanted}");
                    assert!((normal.length() - 1.0).abs() < 1e-4);
                    // Moved that far along the normal they are apart.
                    let mut moved = b;
                    let way = normal * (depth + 2e-3);
                    moved.position = (Vec3::from_array(b.position) + way).to_array();
                    assert!(oriented_contact(&a, &moved, 0.0).is_none());
                }
                (None, None) => apart += 1,
                (_, wanted) => assert!(wanted.unwrap_or(0.0).abs() < 1e-3),
            }
        }
        assert!(met > 500 && apart > 300, "{met} {apart}");
    }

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
