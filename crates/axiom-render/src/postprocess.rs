//! Validated settings for optional scene-linear HDR rendering and bloom.
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostSettings {
    pub enabled: bool,
    pub bloom: bool,
    pub exposure_ev: f32,
    pub threshold: f32,
    pub strength: f32,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bloom: true,
            exposure_ev: 0.0,
            threshold: 1.0,
            strength: 0.55,
        }
    }
}

impl PostSettings {
    pub fn validate(&self) -> Result<()> {
        if !(-4.0..=4.0).contains(&self.exposure_ev)
            || !(0.1..=16.0).contains(&self.threshold)
            || !(0.0..=2.0).contains(&self.strength)
        {
            return Err(Error("invalid post-processing settings".into()));
        }
        Ok(())
    }

    pub fn exposure(&self) -> f32 {
        self.exposure_ev.exp2()
    }

    pub fn bloom_active(&self) -> bool {
        self.enabled && self.bloom && self.strength > 0.0
    }

    pub fn draw_calls(&self) -> usize {
        if self.bloom_active() {
            4
        } else {
            usize::from(self.enabled)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_and_pass_counts() {
        let mut settings = PostSettings::default();
        assert_eq!(settings.draw_calls(), 0);
        settings.enabled = true;
        assert_eq!(settings.draw_calls(), 4);
        settings.bloom = false;
        assert_eq!(settings.draw_calls(), 1);
        settings.exposure_ev = 2.0;
        assert_eq!(settings.exposure(), 4.0);
    }

    #[test]
    fn invalid_post_settings_rejected() {
        let settings = PostSettings::default();
        assert!(settings.validate().is_ok());
        assert!(PostSettings {
            exposure_ev: f32::NAN,
            ..settings
        }
        .validate()
        .is_err());
        assert!(PostSettings {
            strength: -1.0,
            ..settings
        }
        .validate()
        .is_err());
        assert!(PostSettings {
            threshold: 0.0,
            ..settings
        }
        .validate()
        .is_err());
    }
}
