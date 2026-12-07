//! CPU-side validated directional light settings.
use axiom_core::{Error, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lighting {
    /// World-space direction from the surface toward the light.
    pub direction: [f32; 3],
    /// Linear RGB light color.
    pub color: [f32; 3],
    /// Relative light intensity, with 3.0 as the default.
    pub intensity: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            direction: [0.6, 1.0, 0.4],
            color: [0.9, 0.82, 0.72],
            intensity: 3.0,
        }
    }
}

impl Lighting {
    pub fn validate(&self) -> Result<()> {
        let direction = Vec3::from_array(self.direction);
        if !direction.is_finite()
            || direction.abs().max_element() > 1e6
            || direction.length_squared() < 1e-6
            || self.color.iter().any(|v| !(0.0..=1.0).contains(v))
            || !(0.0..=32.0).contains(&self.intensity)
        {
            return Err(Error("invalid directional light".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_lights() {
        let light = Lighting::default();
        assert!(light.validate().is_ok());
        assert!(Lighting {
            direction: [0.0; 3],
            ..light
        }
        .validate()
        .is_err());
        assert!(Lighting {
            intensity: f32::NAN,
            ..light
        }
        .validate()
        .is_err());
        assert!(Lighting {
            color: [-1.0, 0.0, 0.0],
            ..light
        }
        .validate()
        .is_err());
    }
}
