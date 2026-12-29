//! Fog of a scene: things far from the camera go over into its colour.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FogKind {
    /// From `start` to `end`, evenly.
    Linear,
    /// Everywhere the same, by `density`.
    #[default]
    Exponential,
    /// Clear nearby, then thick at once.
    ExponentialSquared,
}

impl FogKind {
    pub const NAMES: [(&'static str, Self); 3] = [
        ("linear", Self::Linear),
        ("exponential", Self::Exponential),
        ("exponential_squared", Self::ExponentialSquared),
    ];

    pub fn name(self) -> &'static str {
        let mut names = Self::NAMES.iter();
        names
            .find(|(_, kind)| *kind == self)
            .map_or("", |own| own.0)
    }

    pub fn named(name: &str) -> Option<Self> {
        let mut names = Self::NAMES.iter();
        names.find(|(own, _)| *own == name).map(|own| own.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fog {
    pub enabled: bool,
    pub kind: FogKind,
    /// Linear, 0..16 per channel.
    pub color: [f32; 3],
    /// Of the exponential kinds: 1 over the metres it takes, 0..1.
    pub density: f32,
    /// Metres from the camera where linear fog begins and is whole.
    pub start: f32,
    pub end: f32,
}

impl Default for Fog {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: FogKind::default(),
            color: [0.5; 3],
            density: 0.01,
            start: 0.0,
            end: 300.0,
        }
    }
}

impl Fog {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        let number = |name: &str, value: f32, most: f32| match (0.0..=most).contains(&value) {
            true => Ok(()),
            false => Err(Error(format!(
                "{name} of the fog is from 0 to {most}, not {value}"
            ))),
        };
        self.color
            .iter()
            .try_for_each(|value| number("color", *value, 16.0))?;
        number("density", self.density, 1.0)?;
        number("start", self.start, 1e6)?;
        number("end", self.end, 1e6)
    }

    /// How much of its colour there is at so many metres, 0..1.
    pub fn share(&self, distance: f32) -> f32 {
        let thick = self.density * distance;
        match self.kind {
            _ if !self.enabled => 0.0,
            FogKind::Linear => {
                let room = (self.end - self.start).max(1e-3);
                ((distance - self.start) / room).clamp(0.0, 1.0)
            }
            FogKind::Exponential => 1.0 - (-thick).exp(),
            FogKind::ExponentialSquared => 1.0 - (-thick * thick).exp(),
        }
    }

    /// As shaders take it: the colour with the kind (0: none), then density,
    /// start and end.
    pub fn uniform(&self) -> [[f32; 4]; 2] {
        let [r, g, b] = self.color;
        let kind = match self.kind {
            _ if !self.enabled => 0.0,
            FogKind::Linear => 1.0,
            FogKind::Exponential => 2.0,
            FogKind::ExponentialSquared => 3.0,
        };
        [[r, g, b, kind], [self.density, self.start, self.end, 0.0]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_grows_with_the_distance() {
        let fog = |kind| Fog {
            enabled: true,
            kind,
            density: 0.02,
            start: 10.0,
            end: 60.0,
            ..Default::default()
        };
        let linear = fog(FogKind::Linear);
        assert_eq!(
            [5.0, 35.0, 90.0].map(|far| linear.share(far)),
            [0.0, 0.5, 1.0]
        );
        let share = fog(FogKind::Exponential).share(50.0);
        assert!((share - 0.632).abs() < 1e-3);
        let squared = fog(FogKind::ExponentialSquared);
        assert!(squared.share(10.0) < 0.05 && squared.share(100.0) > 0.98);
        assert_eq!(Fog::default().share(1000.0), 0.0, "off at first");
        for (name, kind) in FogKind::NAMES {
            assert_eq!((kind.name(), FogKind::named(name)), (name, Some(kind)));
        }
        let wrong = Fog {
            density: 2.0,
            ..Default::default()
        };
        let error = wrong.validate().unwrap_err().to_string();
        assert_eq!(error, "density of the fog is from 0 to 1, not 2");
    }
}
