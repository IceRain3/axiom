//! CPU-side validated directional, point and spot light settings.
use axiom_core::{Error, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

/// Most point and spot lights of a view: the lists of which reaches where
/// would take tens of megabytes a frame with more.
pub const MAX_LOCAL_LIGHTS: usize = 4096;
/// The first ones, which custom shaders also find in the camera uniform.
pub const UNIFORM_LIGHTS: usize = 8;
/// Directional lights that shine at once: each costs every pixel its work.
pub const MAX_SUNS: usize = 4;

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

/// Cone direction points away from the light toward the illuminated surface.
/// Angles are half-angles in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpotCone {
    pub direction: [f32; 3],
    pub inner_degrees: f32,
    pub outer_degrees: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalLight {
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    /// None selects an omnidirectional point light.
    #[serde(default)]
    pub cone: Option<SpotCone>,
    /// Things in its light throw shadows ([`crate::lamp_shadows`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadows: bool,
}

impl LocalLight {
    pub fn validate(&self) -> Result<()> {
        if self
            .position
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e5)
            || self.color.iter().any(|v| !(0.0..=1.0).contains(v))
            || !(0.0..=128.0).contains(&self.intensity)
            || !(0.1..=1000.0).contains(&self.range)
        {
            return Err(Error("invalid local light".into()));
        }
        if let Some(cone) = self.cone {
            let direction = Vec3::from_array(cone.direction);
            if !direction.is_finite()
                || direction.abs().max_element() > 1e6
                || direction.length_squared() < 1e-6
                || !(1.0..=85.0).contains(&cone.inner_degrees)
                || !(2.0..=89.0).contains(&cone.outer_degrees)
                || cone.outer_degrees - cone.inner_degrees < 1.0
            {
                return Err(Error("invalid spot cone".into()));
            }
        }
        Ok(())
    }
}

pub fn validate_local_lights(lights: &[LocalLight]) -> Result<()> {
    if lights.len() > MAX_LOCAL_LIGHTS {
        return Err(Error(format!(
            "at most {MAX_LOCAL_LIGHTS} point and spot lights shine at once, these are {}: switch some off",
            lights.len()
        )));
    }
    for light in lights {
        light.validate()?;
    }
    Ok(())
}

/// Which of several suns is the first, the one with shadows: the brightest
/// of those that have some, else the brightest; and which others shine.
pub fn choose_suns(suns: impl Iterator<Item = (Lighting, bool)>) -> (Option<usize>, Vec<usize>) {
    let bright = |sun: &Lighting| sun.intensity * sun.color.into_iter().fold(0.0, f32::max);
    let suns = suns.enumerate();
    let mut all: Vec<(usize, bool, f32)> = suns
        .map(|(at, (sun, shadows))| (at, shadows, bright(&sun)))
        .collect();
    // Those that are alike stay in their order.
    all.sort_by(|a, b| b.2.total_cmp(&a.2));
    let first = all.iter().position(|sun| sun.1 && sun.2 > 0.0).unwrap_or(0);
    if all.is_empty() {
        return (None, Vec::new());
    }
    let first = all.remove(first).0;
    let others = all.into_iter().map(|sun| sun.0);
    (Some(first), others.take(MAX_SUNS - 1).collect())
}

pub fn validate_suns(suns: &[Lighting]) -> Result<()> {
    if suns.len() >= MAX_SUNS {
        return Err(Error(format!(
            "at most {MAX_SUNS} directional lights shine at once, these are {}: switch some off",
            suns.len() + 1
        )));
    }
    suns.iter().try_for_each(Lighting::validate)
}

/// Host-owned lighting document, separate from the version-1 scene format.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightRig {
    #[serde(default)]
    pub directional: Lighting,
    #[serde(default)]
    pub local: Vec<LocalLight>,
    /// Further suns, without shadows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Lighting>,
}

impl LightRig {
    pub fn validate(&self) -> Result<()> {
        self.directional.validate()?;
        validate_suns(&self.more)?;
        validate_local_lights(&self.local)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 65536 {
            return Err(Error("lighting file exceeds byte limit".into()));
        }
        let rig: Self = serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        rig.validate()?;
        Ok(rig)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        Self::from_json(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_rig_has_point_and_spot_lights() {
        let rig =
            LightRig::from_json(include_bytes!("../../../testdata/lighting/gallery.json")).unwrap();
        assert_eq!(rig.local.len(), 3);
        assert!(rig.local.iter().any(|light| light.cone.is_none()));
        assert!(rig.local.iter().any(|light| light.cone.is_some()));
        assert_eq!(
            LightRig::from_json(&serde_json::to_vec(&rig).unwrap()).unwrap(),
            rig
        );
        assert!(LightRig::from_json(b"{}").unwrap().local.is_empty());
    }

    #[test]
    fn rejects_invalid_local_lights_and_limits() {
        let light = LocalLight {
            shadows: false,
            position: [0.0; 3],
            color: [1.0; 3],
            intensity: 10.0,
            range: 8.0,
            cone: None,
        };
        assert!(validate_local_lights(&[light; MAX_LOCAL_LIGHTS]).is_ok());
        assert!(validate_local_lights(&[light; MAX_LOCAL_LIGHTS + 1]).is_err());
        assert!(LocalLight {
            range: 0.0,
            ..light
        }
        .validate()
        .is_err());
        assert!(LocalLight {
            position: [f32::NAN; 3],
            ..light
        }
        .validate()
        .is_err());
        assert!(LocalLight {
            intensity: -1.0,
            ..light
        }
        .validate()
        .is_err());
        let cone = SpotCone {
            direction: [0.0, -1.0, 0.0],
            inner_degrees: 15.0,
            outer_degrees: 30.0,
        };
        assert!(LocalLight {
            cone: Some(cone),
            ..light
        }
        .validate()
        .is_ok());
        assert!(LocalLight {
            cone: Some(SpotCone {
                outer_degrees: 15.0,
                ..cone
            }),
            ..light
        }
        .validate()
        .is_err());
        assert!(LocalLight {
            cone: Some(SpotCone {
                direction: [0.0; 3],
                ..cone
            }),
            ..light
        }
        .validate()
        .is_err());
    }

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
