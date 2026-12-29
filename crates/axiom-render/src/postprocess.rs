//! Validated settings for optional scene-linear HDR rendering and bloom.
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};

/// How light without an upper end becomes the colours of a screen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneMapping {
    /// Colours are shown as they are, what is brighter than white is white.
    None,
    /// `x / (1 + x)`: nothing is ever quite white. Of all scenes before.
    #[default]
    Reinhard,
    /// More contrast, like film; white stays near white.
    Aces,
}

impl ToneMapping {
    /// How much of each curve there is.
    fn weights(self) -> [f32; 3] {
        let all = [Self::None, Self::Reinhard, Self::Aces];
        all.map(|own| f32::from(u8::from(own == self)))
    }

    fn is_usual(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostSettings {
    pub enabled: bool,
    pub bloom: bool,
    pub exposure_ev: f32,
    pub threshold: f32,
    pub strength: f32,
    /// Colour adjustments (Volume overrides): 0 grey … 1 … 2 vivid.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub saturation: f32,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub contrast: f32,
    /// Multiplies the image.
    #[serde(default = "white", skip_serializing_if = "is_white")]
    pub color_filter: [f32; 3],
    /// Darkened corners, 0..1.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub vignette: f32,
    #[serde(default, skip_serializing_if = "ToneMapping::is_usual")]
    pub tone_mapping: ToneMapping,
    /// On the way from one curve to another: how much of each.
    #[serde(skip)]
    pub mixed: Option<[f32; 3]>,
}

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

fn white() -> [f32; 3] {
    [1.0; 3]
}

fn is_white(value: &[f32; 3]) -> bool {
    *value == [1.0; 3]
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bloom: true,
            exposure_ev: 0.0,
            threshold: 1.0,
            strength: 0.55,
            saturation: 1.0,
            contrast: 1.0,
            color_filter: [1.0; 3],
            vignette: 0.0,
            tone_mapping: ToneMapping::default(),
            mixed: None,
        }
    }
}

impl PostSettings {
    pub fn validate(&self) -> Result<()> {
        if !(-4.0..=4.0).contains(&self.exposure_ev)
            || !(0.1..=16.0).contains(&self.threshold)
            || !(0.0..=2.0).contains(&self.strength)
            || !(0.0..=2.0).contains(&self.saturation)
            || !(0.0..=2.0).contains(&self.contrast)
            || !self.color_filter.iter().all(|v| (0.0..=1.0).contains(v))
            || !(0.0..=1.0).contains(&self.vignette)
        {
            return Err(Error("invalid post-processing settings".into()));
        }
        Ok(())
    }

    /// Go over to another curve by a part, 0 to 1.
    pub fn blend_tone(&mut self, to: ToneMapping, part: f32) {
        let mut now = self.tones();
        for (now, to) in now.iter_mut().zip(to.weights()) {
            *now += (to - *now) * part;
        }
        self.mixed = Some(now);
    }

    /// How much there is of no curve, Reinhard's and that of ACES.
    pub fn tones(&self) -> [f32; 3] {
        self.mixed.unwrap_or_else(|| self.tone_mapping.weights())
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
    fn curves_are_blended_and_old_files_have_the_old_one() {
        let mut settings = PostSettings::default();
        assert_eq!(settings.tones(), [0.0, 1.0, 0.0]);
        let file = serde_json::to_string(&settings).unwrap();
        assert!(!file.contains("tone"), "{file}");
        assert_eq!(
            serde_json::from_str::<PostSettings>(&file).unwrap(),
            settings
        );
        settings.blend_tone(ToneMapping::None, 0.25);
        assert_eq!(settings.tones(), [0.25, 0.75, 0.0]);
        settings.blend_tone(ToneMapping::Aces, 1.0);
        assert_eq!(settings.tones(), [0.0, 0.0, 1.0]);
    }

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
