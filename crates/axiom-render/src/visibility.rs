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
}

impl Frustum {
    pub fn new(view_projection: Mat4) -> Self {
        let rows = view_projection.transpose();
        let [x, y, z, w] = [rows.x_axis, rows.y_axis, rows.z_axis, rows.w_axis];
        Self {
            planes: [w + x, w - x, w + y, w - y, z, w - z],
        }
    }

    /// Reject only when the entire transformed box lies outside a clip plane.
    /// Supports rotated, offset and nonuniformly scaled affine bounds.
    pub fn visible(&self, model: Mat4, bounds: Bounds) -> bool {
        let transpose = model.transpose();
        for plane in self.planes {
            let local = transpose * plane;
            let normal = local.truncate();
            let distance = normal.dot(bounds.center) + local.w;
            let radius = normal.abs().dot(bounds.half_extent);
            // Retain touching boxes and tolerate floating point cancellation.
            if distance + radius < -1e-5 * (distance.abs() + radius + 1.0) {
                return false;
            }
        }
        true
    }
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
    fn bounds_validate_empty_and_nonfinite() {
        assert!(Bounds::from_positions([]).is_none());
        assert!(Bounds::from_positions([[f32::NAN, 0.0, 0.0]]).is_none());
    }
}
