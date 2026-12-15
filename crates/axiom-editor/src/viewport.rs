//! GPU-independent viewport picking and transform editing math.
use axiom_scene::Transform;
use glam::{Mat4, Vec2, Vec3, Vec4};

#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    pub const CUBE: Self = Self {
        min: Vec3::splat(-0.5),
        max: Vec3::splat(0.5),
    };

    pub fn from_positions(positions: impl IntoIterator<Item = [f32; 3]>) -> Option<Self> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for position in positions {
            let position = Vec3::from_array(position);
            if !position.is_finite() {
                return None;
            }
            min = min.min(position);
            max = max.max(position);
        }
        (min.is_finite() && max.is_finite()).then_some(Self { min, max })
    }
}

/// Normalized viewport coordinates have a top-left origin; depth is wgpu 0..1.
pub fn project(view_projection: Mat4, point: Vec3) -> Option<Vec2> {
    let clip = view_projection * point.extend(1.0);
    if !clip.is_finite() || clip.w <= 0.0 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if !(0.0..=1.0).contains(&ndc.z) {
        return None;
    }
    Some(Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5))
}

#[derive(Debug, Clone, Copy)]
pub struct Ray {
    origin: Vec3,
    direction: Vec3,
    length: f32,
}

impl Ray {
    pub fn from_viewport(view_projection: Mat4, uv: Vec2) -> Option<Self> {
        if !uv.is_finite() || uv.min_element() < 0.0 || uv.max_element() > 1.0 {
            return None;
        }
        let inverse = view_projection.inverse();
        let unproject = |z| {
            let p = inverse * Vec4::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, z, 1.0);
            p.truncate() / p.w
        };
        let origin = unproject(0.0);
        let delta = unproject(1.0) - origin;
        let length = delta.length();
        if !origin.is_finite() || !length.is_finite() || length <= 0.0 {
            return None;
        }
        Some(Self {
            origin,
            direction: delta / length,
            length,
        })
    }

    /// Where the ray meets the ground plane y = 0 (in front of the camera).
    pub fn ground(self) -> Option<Vec3> {
        if self.direction.y.abs() < 1e-6 {
            return None;
        }
        let t = -self.origin.y / self.direction.y;
        (t > 0.0 && t <= self.length).then(|| self.origin + self.direction * t)
    }

    /// Intersect in mesh-local space. Do not normalize the transformed direction:
    /// the parameter remains a common world distance even with different scales.
    pub fn hit(self, model: Mat4, bounds: Bounds) -> Option<f32> {
        let inverse = model.inverse();
        let origin = inverse.transform_point3(self.origin);
        let direction = inverse.transform_vector3(self.direction);
        if !origin.is_finite() || !direction.is_finite() {
            return None;
        }
        let mut near = 0.0_f32;
        let mut far = self.length;
        for axis in 0..3 {
            if direction[axis].abs() < 1e-12 {
                if origin[axis] < bounds.min[axis] || origin[axis] > bounds.max[axis] {
                    return None;
                }
            } else {
                let a = (bounds.min[axis] - origin[axis]) / direction[axis];
                let b = (bounds.max[axis] - origin[axis]) / direction[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
                if near > far {
                    return None;
                }
            }
        }
        Some(near)
    }

    pub fn pick(self, objects: impl IntoIterator<Item = (u32, Mat4, Bounds)>) -> Option<u32> {
        objects
            .into_iter()
            .filter_map(|(id, model, bounds)| self.hit(model, bounds).map(|t| (id, t)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(id, _)| id)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Move,
    Rotate,
    Scale,
}

/// Move uses parent-local coordinates; Rotate edits the selected local Euler
/// component; Scale changes every axis together (uniform).
pub fn adjust(mut transform: Transform, mode: Mode, axis: usize, delta: f32) -> Transform {
    match mode {
        Mode::Move => transform.translation[axis] += delta,
        Mode::Rotate => transform.rotation[axis] += delta,
        Mode::Scale => {
            transform.scale = transform
                .scale
                .map(|scale| axiom_scene::clamp_scale(scale * delta.exp()))
        }
    }
    transform
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Mat4 {
        Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0)
            * Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y)
    }

    #[test]
    fn center_ray_selects_nearest_even_with_different_scales() {
        let ray = Ray::from_viewport(view(), Vec2::splat(0.5)).unwrap();
        let farther = Mat4::from_scale(Vec3::splat(2.0));
        let closer =
            Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0)) * Mat4::from_scale(Vec3::splat(0.25));
        assert_eq!(
            ray.pick([(1, farther, Bounds::CUBE), (2, closer, Bounds::CUBE)]),
            Some(2)
        );
        assert_eq!(
            ray.pick([(1, Mat4::from_translation(Vec3::X * 5.0), Bounds::CUBE)]),
            None
        );
    }

    #[test]
    fn projection_and_picking_agree_off_center() {
        let center = Vec3::new(2.0, 1.0, 0.0);
        let uv = project(view(), center).unwrap();
        assert!(uv.x > 0.5 && uv.y < 0.5);
        let ray = Ray::from_viewport(view(), uv).unwrap();
        assert_eq!(
            ray.pick([(7, Mat4::from_translation(center), Bounds::CUBE)]),
            Some(7)
        );
    }

    #[test]
    fn transforms_change_only_requested_fields() {
        let initial = Transform::default();
        let moved = adjust(initial, Mode::Move, 2, 2.0);
        assert_eq!(moved.translation, [0.0, 0.0, 2.0]);
        let rotated = adjust(moved, Mode::Rotate, 1, 0.5);
        assert_eq!(rotated.rotation, [0.0, 0.5, 0.0]);
        assert_eq!(rotated.translation, moved.translation);
        let scaled = adjust(rotated, Mode::Scale, 0, 2.0_f32.ln());
        assert!(scaled.scale.iter().all(|axis| (axis - 2.0).abs() < 1e-6));
    }
}
