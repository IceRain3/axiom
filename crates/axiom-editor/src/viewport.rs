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

    /// The nearest point of the triangles of some objects. `faces` gives
    /// those of one, unmoved; it is only asked for objects whose box is hit.
    pub fn nearest_face(
        self,
        objects: &[(u32, Mat4, Bounds)],
        faces: impl Fn(u32, &mut dyn FnMut([Vec3; 3])),
    ) -> Option<Vec3> {
        let boxes = objects
            .iter()
            .filter_map(|&(id, model, bounds)| Some((self.hit(model, bounds)?, id, model)));
        let mut boxes: Vec<_> = boxes.collect();
        boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut nearest: Option<f32> = None;
        for (entry, id, model) in boxes {
            // Whatever is in a farther box is farther.
            if nearest.is_some_and(|known| known <= entry) {
                break;
            }
            let inverse = model.inverse();
            let origin = inverse.transform_point3(self.origin);
            let direction = inverse.transform_vector3(self.direction);
            faces(id, &mut |face| {
                let far = nearest.unwrap_or(self.length);
                if let Some(t) = through(origin, direction, face).filter(|t| *t < far) {
                    nearest = Some(t);
                }
            });
        }
        nearest.map(|t| self.origin + self.direction * t)
    }

    pub fn pick(self, objects: impl IntoIterator<Item = (u32, Mat4, Bounds)>) -> Option<u32> {
        objects
            .into_iter()
            .filter_map(|(id, model, bounds)| self.hit(model, bounds).map(|t| (id, t)))
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            .map(|(id, _)| id)
    }
}

/// How far along a line it goes through a triangle, from either side.
fn through(origin: Vec3, direction: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = direction.cross(ac);
    let det = ab.dot(p);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let from = origin - a;
    let u = from.dot(p) / det;
    let q = from.cross(ab);
    let v = direction.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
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

    /// Faces, not boxes: a table, a roof, a slope, a hole and nothing.
    #[test]
    fn drops_land_on_the_nearest_face() {
        // Unit cubes, and a ball of eight faces that fill less than its box.
        let faces = |id: u32, face: &mut dyn FnMut([Vec3; 3])| {
            for axis in 0..3 {
                let of = |a: f32, b: f32, c: f32| {
                    let mut at = Vec3::new(a, b, c).to_array();
                    at.rotate_right(axis);
                    Vec3::from_array(at) * 0.5
                };
                for side in [-1.0, 1.0] {
                    if id < 10 {
                        let corner = |b, c| of(side, b, c);
                        let [p, q, r, s] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                            .map(|(b, c)| corner(b, c));
                        face([p, q, r]);
                        face([p, r, s]);
                    }
                }
            }
            for corner in (0..8).filter(|_| (10..20).contains(&id)) {
                let side = |axis: i32| ((corner >> axis & 1) * 2 - 1) as f32 * 0.5;
                face([Vec3::X * side(0), Vec3::Y * side(1), Vec3::Z * side(2)]);
            }
        };
        let down = |x: f32, z: f32| Ray {
            origin: Vec3::new(x, 10.0, z),
            direction: Vec3::NEG_Y,
            length: 100.0,
        };
        let boxed = |id: u32, at: Vec3, size: Vec3, tilt: f32| {
            let turn = glam::Quat::from_rotation_z(tilt);
            let model = Mat4::from_scale_rotation_translation(size, turn, at);
            (id, model, Bounds::CUBE)
        };
        let table = boxed(1, Vec3::Y, Vec3::new(2.0, 0.2, 2.0), 0.0);
        let roof = boxed(2, Vec3::Y * 4.0, Vec3::new(1.0, 0.2, 1.0), 0.0);
        let hit = |ray: Ray, objects: &[_]| ray.nearest_face(objects, faces);
        let near = |a: Option<Vec3>, b: Vec3| a.unwrap().distance(b) < 1e-4;
        assert!(near(
            hit(down(0.8, 0.0), &[table, roof]),
            Vec3::new(0.8, 1.1, 0.0)
        ));
        assert!(near(hit(down(0.0, 0.0), &[table, roof]), Vec3::Y * 4.1));
        // On a slope of 45 degrees, half a thickness above its middle.
        let slope = boxed(
            3,
            Vec3::ZERO,
            Vec3::new(4.0, 0.2, 4.0),
            0.25 * std::f32::consts::PI,
        );
        let up = 0.1 * 2.0_f32.sqrt();
        assert!(near(
            hit(down(1.0, 0.0), &[slope]),
            Vec3::new(1.0, 1.0 + up, 0.0)
        ));
        // Past a ball through the corner of its box, onto the table.
        let ball = boxed(10, Vec3::Y * 3.0, Vec3::splat(1.6), 0.0);
        let beside = down(0.75, 0.75);
        assert_eq!(beside.pick([table, ball]), Some(10));
        assert!(near(
            hit(beside, &[table, ball]),
            Vec3::new(0.75, 1.1, 0.75)
        ));
        // An icon has no faces, and there may be nothing at all.
        let icon = boxed(30, Vec3::ZERO, Vec3::ONE, 0.0);
        assert_eq!(hit(down(0.0, 0.0), &[icon]), None);
        assert_eq!(hit(down(9.0, 9.0), &[table, roof]), None);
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
