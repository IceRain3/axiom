//! Conservative CPU frustum culling for affine mesh transforms.
use glam::{Mat4, Vec3, Vec4};

#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub center: Vec3,
    pub half_extent: Vec3,
}

impl Bounds {
    pub const CUBE: Self = Self {
        center: Vec3::ZERO,
        half_extent: Vec3::splat(0.5),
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
        if !min.is_finite() || !max.is_finite() {
            return None;
        }
        let center = min * 0.5 + max * 0.5;
        let half_extent = max * 0.5 - min * 0.5;
        Some(Self {
            center,
            half_extent,
        })
    }
}

/// Clip planes for wgpu's [-w,w] XY and [0,w] Z clip volume.
pub struct Frustum {
    planes: [Vec4; 6],
    abs_normals: [Vec3; 6],
}

impl Frustum {
    pub fn new(view_projection: Mat4) -> Self {
        let rows = view_projection.transpose();
        let [x, y, z, w] = [rows.x_axis, rows.y_axis, rows.z_axis, rows.w_axis];
        let planes = [w + x, w - x, w + y, w - y, z, w - z];
        Self {
            planes,
            abs_normals: planes.map(|plane| plane.truncate().abs()),
        }
    }

    /// Reject only when the entire transformed box lies outside a clip plane.
    /// Supports rotated, offset and nonuniformly scaled affine bounds.
    pub fn visible(&self, model: Mat4, bounds: Bounds) -> bool {
        // Common unrotated instances have diagonal linear transforms.
        // Their world-space AABB is exact, so no per-plane matrix multiply is needed.
        if model.x_axis.y == 0.0
            && model.x_axis.z == 0.0
            && model.y_axis.x == 0.0
            && model.y_axis.z == 0.0
            && model.z_axis.x == 0.0
            && model.z_axis.y == 0.0
        {
            let scale = Vec3::new(model.x_axis.x, model.y_axis.y, model.z_axis.z);
            let center = model.w_axis.truncate() + scale * bounds.center;
            let extent = scale.abs() * bounds.half_extent;
            for (plane, abs_normal) in self.planes.iter().zip(self.abs_normals) {
                let distance = plane.truncate().dot(center) + plane.w;
                let radius = abs_normal.dot(extent);
                if outside(distance, radius) {
                    return false;
                }
            }
            return true;
        }
        self.visible_general(model, bounds)
    }

    fn visible_general(&self, model: Mat4, bounds: Bounds) -> bool {
        let transpose = model.transpose();
        for plane in self.planes {
            let local = transpose * plane;
            let normal = local.truncate();
            let distance = normal.dot(bounds.center) + local.w;
            let radius = normal.abs().dot(bounds.half_extent);
            // Retain touching boxes and tolerate floating point cancellation.
            if outside(distance, radius) {
                return false;
            }
        }
        true
    }
}

fn outside(distance: f32, radius: f32) -> bool {
    distance + radius < -1e-5 * (distance.abs() + radius + 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn rejects_offscreen_and_behind_camera() {
        let frustum = Frustum::new(Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0));
        assert!(frustum.visible(
            Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0)),
            Bounds::CUBE
        ));
        for position in [
            [100.0, 0.0, -5.0],
            [0.0, 0.0, 5.0],
            [0.0, 0.0, -200.0],
            [0.0, 100.0, -5.0],
        ] {
            assert!(!frustum.visible(
                Mat4::from_translation(Vec3::from_array(position)),
                Bounds::CUBE
            ));
        }
    }

    #[test]
    fn retains_intersecting_rotated_and_offset_bounds() {
        let frustum = Frustum::new(Mat4::IDENTITY);
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(4.0, 1.0, 0.2),
            Quat::from_rotation_y(0.3),
            Vec3::new(2.0, 0.0, 0.5),
        );
        assert!(frustum.visible(transform, Bounds::CUBE));
        let offset = Bounds::from_positions([[9.0, -0.5, 0.0], [11.0, 0.5, 1.0]]).unwrap();
        assert!(frustum.visible(Mat4::from_translation(Vec3::new(-10.0, 0.0, 0.0)), offset));
        assert!(!frustum.visible(Mat4::IDENTITY, offset));
    }

    #[test]
    fn diagonal_fast_path_matches_general_path() {
        let frustum = Frustum::new(
            Mat4::perspective_rh(0.9, 1.7, 0.1, 200.0)
                * Mat4::look_at_rh(Vec3::new(4.0, 7.0, 12.0), Vec3::ZERO, Vec3::Y),
        );
        let offset = Bounds::from_positions([[-1.0, 0.0, -0.5], [2.0, 3.0, 1.0]]).unwrap();
        for x in -30..=30 {
            for z in -30..=30 {
                let model = Mat4::from_scale_rotation_translation(
                    Vec3::new(-0.75, 2.0, 0.25),
                    Quat::IDENTITY,
                    Vec3::new(x as f32 * 0.9, 0.3, z as f32 * 0.9),
                );
                for bounds in [Bounds::CUBE, offset] {
                    assert_eq!(
                        frustum.visible(model, bounds),
                        frustum.visible_general(model, bounds)
                    );
                }
            }
        }
    }

    #[test]
    fn bounds_validate_empty_and_nonfinite() {
        assert!(Bounds::from_positions([]).is_none());
        assert!(Bounds::from_positions([[f32::NAN, 0.0, 0.0]]).is_none());
    }
}
