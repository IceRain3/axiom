//! Fixed-volume directional shadow projection, independent of GPU access.
use crate::lighting::Lighting;
use axiom_core::{Error, Result};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

pub const SHADOW_RESOLUTION: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadowSettings {
    pub enabled: bool,
    pub center: [f32; 3],
    pub half_extent: f32,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            center: [0.0; 3],
            half_extent: 12.0,
        }
    }
}

impl ShadowSettings {
    pub fn validate(&self) -> Result<()> {
        if self.center.iter().any(|v| !v.is_finite() || v.abs() > 1e5)
            || !(2.0..=1000.0).contains(&self.half_extent)
        {
            return Err(Error("invalid shadow volume".into()));
        }
        Ok(())
    }

    /// The light is placed toward the source. The projection uses wgpu's 0..1 depth.
    pub fn view_projection(&self, light: Lighting) -> Result<Mat4> {
        self.validate()?;
        light.validate()?;
        let center = Vec3::from_array(self.center);
        let direction = Vec3::from_array(light.direction).normalize();
        let extent = self.half_extent;
        let up = if direction.dot(Vec3::Y).abs() > 0.99 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let view = Mat4::look_at_rh(center + direction * (2.0 * extent), center, up);
        Ok(Mat4::orthographic_rh(-extent, extent, -extent, extent, 0.1, 4.0 * extent) * view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_projection_contains_center_and_orders_depth() {
        let settings = ShadowSettings::default();
        for direction in [[0.6, 1.0, 0.4], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]] {
            let light = Lighting {
                direction,
                ..Lighting::default()
            };
            let matrix = settings.view_projection(light).unwrap();
            let center = matrix.project_point3(Vec3::ZERO);
            let near = matrix.project_point3(Vec3::from_array(direction).normalize());
            assert!(matrix.is_finite());
            assert!(center.x.abs() < 1e-5 && center.y.abs() < 1e-5);
            assert!((0.0..=1.0).contains(&center.z));
            assert!(near.z < center.z);
        }
    }

    #[test]
    fn invalid_volume_is_rejected() {
        let settings = ShadowSettings::default();
        assert!(!settings.enabled);
        assert!(ShadowSettings {
            half_extent: 0.0,
            ..settings
        }
        .validate()
        .is_err());
        assert!(ShadowSettings {
            center: [f32::NAN, 0.0, 0.0],
            ..settings
        }
        .validate()
        .is_err());
    }
}
