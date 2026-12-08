//! Swept sphere vs static box in local space, with rounded edges/corners rather than
//! treating the expanded AABB as a solid obstacle.
use crate::Body3d;
use glam::{DVec3, Vec3};

/// Return the earliest entering contact fraction in [0,1] and outward normal.
/// Initially penetrating pairs are left to the discrete contact solver.
pub(crate) fn sweep_sphere_box(
    start: Vec3,
    displacement: Vec3,
    radius: f32,
    obstacle: &Body3d,
) -> Option<(f32, Vec3)> {
    let rotation = obstacle.orientation().as_dquat();
    let origin =
        rotation.conjugate() * (start.as_dvec3() - Vec3::from_array(obstacle.position).as_dvec3());
    let delta = rotation.conjugate() * displacement.as_dvec3();
    let extents = Vec3::from_array(obstacle.half_extents).as_dvec3();
    let radius = f64::from(radius);
    let radius2 = radius * radius;
    let end = origin + delta;
    let expanded = extents + DVec3::splat(radius);
    if origin.min(end).cmpgt(expanded).any() || origin.max(end).cmplt(-expanded).any() {
        return None;
    }
    let initial = origin - origin.clamp(-extents, extents);
    if initial.length_squared() < radius2 - 1e-12 {
        return None;
    }

    // Between crossings of the six face planes, the squared distance to
    // the box is a single quadratic in the segment parameter.
    let mut cuts = [0.0f64; 8];
    cuts[1] = 1.0;
    let mut count = 2;
    for axis in 0..3 {
        if delta[axis] != 0.0 {
            for plane in [-extents[axis], extents[axis]] {
                let t = (plane - origin[axis]) / delta[axis];
                if t > 0.0 && t < 1.0 {
                    cuts[count] = t;
                    count += 1;
                }
            }
        }
    }
    cuts[..count].sort_unstable_by(f64::total_cmp);
    for interval in cuts[..count].windows(2) {
        let lo = interval[0];
        let hi = interval[1];
        if hi <= lo {
            continue;
        }
        let mid = origin + delta * ((lo + hi) * 0.5);
        let at_lo = origin + delta * lo;
        let mut offset = DVec3::ZERO;
        let mut slope = DVec3::ZERO;
        for axis in 0..3 {
            if mid[axis].abs() > extents[axis] {
                let plane = extents[axis].copysign(mid[axis]);
                offset[axis] = at_lo[axis] - plane;
                slope[axis] = delta[axis];
            }
        }
        let a = slope.length_squared();
        let b = offset.dot(slope);
        let c = offset.length_squared() - radius2;
        if a == 0.0 || b >= 0.0 {
            continue;
        }
        let discriminant = b * b - a * c;
        if discriminant <= 0.0 {
            continue;
        }
        // Stable smaller root of a*t*t + 2*b*t + c = 0.
        let local = if c <= 1e-12 {
            0.0
        } else {
            c / (-b + discriminant.sqrt())
        };
        if local > hi - lo + 1e-12 {
            continue;
        }
        let t = (lo + local).clamp(0.0, 1.0);
        let point = origin + delta * t;
        let outward = point - point.clamp(-extents, extents);
        let length = outward.length();
        if length > 0.0 && outward.dot(delta) < 0.0 {
            return Some((t as f32, (rotation * (outward / length)).as_vec3()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_hits_face_and_rejects_corner_false_positive() {
        let obstacle = Body3d::fixed([0.0; 3], [0.5; 3]);
        let hit =
            sweep_sphere_box(Vec3::new(-2.0, 0.0, 0.0), Vec3::X * 4.0, 0.5, &obstacle).unwrap();
        assert!((hit.0 - 0.25).abs() < 1e-6);
        assert_eq!(hit.1, -Vec3::X);
        assert!(
            sweep_sphere_box(Vec3::new(-2.0, 0.9, 0.9), Vec3::X * 4.0, 0.5, &obstacle).is_none()
        );
    }

    #[test]
    fn rounded_corner_contact_has_radial_normal() {
        let obstacle = Body3d::fixed([0.0; 3], [0.5; 3]);
        let hit =
            sweep_sphere_box(Vec3::new(-2.0, 0.8, 0.0), Vec3::X * 4.0, 0.5, &obstacle).unwrap();
        assert!((hit.0 - 0.275).abs() < 1e-6);
        assert!((hit.1 - Vec3::new(-0.8, 0.6, 0.0)).length() < 1e-6);
    }

    #[test]
    fn touching_inward_hits_but_separating_and_overlap_do_not() {
        let obstacle = Body3d::fixed([0.0; 3], [0.5; 3]);
        assert_eq!(
            sweep_sphere_box(-Vec3::X, Vec3::X, 0.5, &obstacle),
            Some((0.0, -Vec3::X))
        );
        assert!(sweep_sphere_box(-Vec3::X, -Vec3::X, 0.5, &obstacle).is_none());
        assert!(sweep_sphere_box(-Vec3::X, Vec3::Y, 0.5, &obstacle).is_none());
        assert!(sweep_sphere_box(Vec3::ZERO, Vec3::X, 0.5, &obstacle).is_none());
    }
}
