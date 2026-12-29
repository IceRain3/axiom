//! Unity's other Audio components on scene objects: Audio Listener, Audio
//! Reverb Zone and the audio filters (Chorus, Distortion, Echo, High Pass,
//! Low Pass, Reverb). Filters on an object with an Audio Source change that
//! sound; filters on the listener's object change the whole mix. The
//! mixer's DSP lives in `axiom_audio::Effects`; these are the saved
//! settings, valid without the audio feature.
use crate::Project;
use axiom_core::{Error, Result};
use axiom_game::limits::of_the_scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Longest echo delay, as in `axiom_audio::MAX_ECHO_MS`.
pub const MAX_ECHO_MS: f32 = 1000.0;
/// Objects with audio components a scene can have.
pub const MAX_AUDIO_EFFECT_OBJECTS: usize = 64;

/// Audio Low Pass / High Pass Filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassFilter {
    /// Cutoff frequency, 10..22000 Hz.
    pub cutoff: f32,
    /// Resonance (Q), 1..10.
    pub resonance: f32,
}

impl Default for PassFilter {
    fn default() -> Self {
        Self {
            cutoff: 5000.0,
            resonance: 1.0,
        }
    }
}

/// Audio Echo Filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EchoFilter {
    /// 10..1000 ms.
    pub delay_ms: f32,
    /// 0..1.
    pub decay: f32,
    pub dry: f32,
    pub wet: f32,
}

impl Default for EchoFilter {
    fn default() -> Self {
        Self {
            delay_ms: 500.0,
            decay: 0.5,
            dry: 1.0,
            wet: 1.0,
        }
    }
}

/// Audio Distortion Filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistortionFilter {
    /// 0..1.
    pub level: f32,
}

impl Default for DistortionFilter {
    fn default() -> Self {
        Self { level: 0.5 }
    }
}

/// Audio Chorus Filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChorusFilter {
    pub dry: f32,
    pub wet: f32,
    /// 1..100 ms.
    pub delay_ms: f32,
    /// 0..20 Hz.
    pub rate: f32,
    /// 0..1.
    pub depth: f32,
}

impl Default for ChorusFilter {
    fn default() -> Self {
        Self {
            dry: 0.5,
            wet: 0.5,
            delay_ms: 40.0,
            rate: 0.8,
            depth: 0.03,
        }
    }
}

/// Audio Reverb Filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReverbFilter {
    pub dry: f32,
    /// Reverberation level, 0..1.
    pub room: f32,
    /// 0.1..20 s.
    pub decay_time: f32,
    /// 0..1.
    pub damping: f32,
}

impl Default for ReverbFilter {
    fn default() -> Self {
        Self {
            dry: 1.0,
            room: 0.4,
            decay_time: 1.5,
            damping: 0.5,
        }
    }
}

/// Audio Reverb Zone: full reverb within `min_distance` of the object,
/// fading out at `max_distance`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReverbZone {
    /// 0..1000.
    pub min_distance: f32,
    /// Above `min_distance`, up to 1000.
    pub max_distance: f32,
    pub room: f32,
    pub decay_time: f32,
    pub damping: f32,
}

impl Default for ReverbZone {
    fn default() -> Self {
        Self {
            min_distance: 10.0,
            max_distance: 15.0,
            room: 0.6,
            decay_time: 2.5,
            damping: 0.5,
        }
    }
}

/// The audio components of one object besides its Audio Source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioEffectSettings {
    /// Audio Listener: the scene is heard from here (else the camera).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listener: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb_zone: Option<ReverbZone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chorus: Option<ChorusFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distortion: Option<DistortionFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub echo: Option<EchoFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_pass: Option<PassFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_pass: Option<PassFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb: Option<ReverbFilter>,
}

/// Component names for `add`/`remove` (Unity's Audio components).
pub const AUDIO_EFFECT_KINDS: [&str; 8] = [
    "chorus",
    "distortion",
    "echo",
    "high_pass",
    "listener",
    "low_pass",
    "reverb",
    "reverb_zone",
];

fn within(value: f32, low: f32, high: f32) -> bool {
    value.is_finite() && (low..=high).contains(&value)
}

impl AudioEffectSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn has(&self, kind: &str) -> bool {
        match kind {
            "listener" => self.listener,
            "reverb_zone" => self.reverb_zone.is_some(),
            "chorus" => self.chorus.is_some(),
            "distortion" => self.distortion.is_some(),
            "echo" => self.echo.is_some(),
            "high_pass" => self.high_pass.is_some(),
            "low_pass" => self.low_pass.is_some(),
            "reverb" => self.reverb.is_some(),
            _ => false,
        }
    }

    /// Add a component with default settings, or remove it.
    pub fn set(&mut self, kind: &str, on: bool) -> Result<()> {
        fn put<T: Default>(slot: &mut Option<T>, on: bool) {
            *slot = on.then(T::default);
        }
        match kind {
            "listener" => self.listener = on,
            "reverb_zone" => put(&mut self.reverb_zone, on),
            "chorus" => put(&mut self.chorus, on),
            "distortion" => put(&mut self.distortion, on),
            "echo" => put(&mut self.echo, on),
            "high_pass" => put(&mut self.high_pass, on),
            "low_pass" => put(&mut self.low_pass, on),
            "reverb" => put(&mut self.reverb, on),
            other => return Err(Error(format!("unknown audio component {other}"))),
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        let unit = |value: f32| within(value, 0.0, 1.0);
        let pass = |filter: &PassFilter| {
            within(filter.cutoff, 10.0, 22000.0) && within(filter.resonance, 1.0, 10.0)
        };
        let valid = self.low_pass.as_ref().is_none_or(pass)
            && self.high_pass.as_ref().is_none_or(pass)
            && self.echo.is_none_or(|e| {
                within(e.delay_ms, 10.0, MAX_ECHO_MS) && unit(e.decay) && unit(e.dry) && unit(e.wet)
            })
            && self.distortion.is_none_or(|d| unit(d.level))
            && self.chorus.is_none_or(|c| {
                unit(c.dry)
                    && unit(c.wet)
                    && within(c.delay_ms, 1.0, 100.0)
                    && within(c.rate, 0.0, 20.0)
                    && unit(c.depth)
            })
            && self.reverb.is_none_or(|r| {
                unit(r.dry) && unit(r.room) && within(r.decay_time, 0.1, 20.0) && unit(r.damping)
            })
            && self.reverb_zone.is_none_or(|z| {
                within(z.min_distance, 0.0, 1000.0)
                    && within(z.max_distance, 0.0, 1000.0)
                    && z.max_distance > z.min_distance
                    && unit(z.room)
                    && within(z.decay_time, 0.1, 20.0)
                    && unit(z.damping)
            });
        if valid {
            Ok(())
        } else {
            Err(Error("invalid audio component settings".into()))
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioEffects {
    pub components: BTreeMap<u32, AudioEffectSettings>,
}

impl AudioEffects {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// The object with the Audio Listener.
    pub fn listener(&self) -> Option<u32> {
        self.components
            .iter()
            .find(|(_, settings)| settings.listener)
            .map(|(id, _)| *id)
    }

    pub(crate) fn validate(&self, project: &Project) -> Result<()> {
        let count = of_the_scene(self.components.keys());
        axiom_game::limits::check(
            "objects with audio effects",
            MAX_AUDIO_EFFECT_OBJECTS,
            count,
        )?;
        if self
            .components
            .values()
            .filter(|settings| settings.listener)
            .count()
            > 1
        {
            return Err(Error("a scene can have only one Audio Listener".into()));
        }
        if self.is_empty() {
            return Ok(());
        }
        let nodes = project.nodes_by_id();
        for (id, settings) in &self.components {
            if !nodes.contains_key(id) {
                return Err(Error("audio component on an unknown object".into()));
            }
            if settings.is_empty() {
                return Err(Error("empty audio component entry".into()));
            }
            settings.validate()?;
        }
        Ok(())
    }
}

impl Project {
    /// A copy with an object's audio components replaced (an empty
    /// settings value removes them all).
    pub fn stage_audio_effects(&self, id: u32, settings: AudioEffectSettings) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown audio object".into()));
        }
        let mut candidate = self.clone();
        if settings.is_empty() {
            candidate.audio_effects.components.remove(&id);
        } else {
            settings.validate()?;
            if settings.listener {
                // Like Unity, one listener: moving it takes it from the other.
                for (other, existing) in candidate.audio_effects.components.iter_mut() {
                    if *other != id {
                        existing.listener = false;
                    }
                }
                candidate
                    .audio_effects
                    .components
                    .retain(|_, existing| !existing.is_empty());
            }
            candidate.audio_effects.components.insert(id, settings);
        }
        candidate.audio_effects.validate(&candidate)?;
        Ok(candidate)
    }
}

#[cfg(feature = "audio")]
impl AudioEffectSettings {
    /// The mixer filters of this object.
    pub fn effects(&self) -> axiom_audio::Effects {
        let pass = |filter: PassFilter| (filter.cutoff, filter.resonance);
        axiom_audio::Effects {
            distortion: self
                .distortion
                .map(|d| axiom_audio::Distortion { level: d.level }),
            low_pass: self
                .low_pass
                .map(pass)
                .map(|(cutoff, resonance)| axiom_audio::LowPass { cutoff, resonance }),
            high_pass: self
                .high_pass
                .map(pass)
                .map(|(cutoff, resonance)| axiom_audio::HighPass { cutoff, resonance }),
            chorus: self.chorus.map(|c| axiom_audio::Chorus {
                dry: c.dry,
                wet: c.wet,
                delay_ms: c.delay_ms,
                rate: c.rate,
                depth: c.depth,
            }),
            echo: self.echo.map(|e| axiom_audio::Echo {
                delay_ms: e.delay_ms,
                decay: e.decay,
                dry: e.dry,
                wet: e.wet,
            }),
            reverb: self.reverb.map(|r| axiom_audio::Reverb {
                dry: r.dry,
                room: r.room,
                decay_time: r.decay_time,
                damping: r.damping,
            }),
        }
    }
}

#[cfg(feature = "audio")]
impl Project {
    /// The listener object, its filters and the reverb zones for
    /// `axiom_game::audio::SceneAudio::set_listener`.
    pub fn scene_audio_listener(&self) -> axiom_game::audio::SceneListener {
        let listener = self.audio_effects.listener();
        axiom_game::audio::SceneListener {
            node: listener,
            effects: listener
                .and_then(|id| self.audio_effects.components.get(&id))
                .map(AudioEffectSettings::effects)
                .unwrap_or_default(),
            zones: self
                .audio_effects
                .components
                .iter()
                .filter_map(|(&node, settings)| {
                    let zone = settings.reverb_zone?;
                    Some(axiom_game::audio::SceneZone {
                        node,
                        min_distance: zone.min_distance,
                        max_distance: zone.max_distance,
                        reverb: axiom_audio::Reverb {
                            dry: 1.0,
                            room: zone.room,
                            decay_time: zone.decay_time,
                            damping: zone.damping,
                        },
                    })
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_added_validated_and_one_listener_kept() {
        let mut settings = AudioEffectSettings::default();
        assert!(settings.is_empty());
        for kind in AUDIO_EFFECT_KINDS {
            settings.set(kind, true).unwrap();
            assert!(settings.has(kind), "{kind}");
        }
        settings.validate().unwrap();
        assert!(settings.set("flanger", true).is_err());
        let mut bad = settings;
        bad.echo = Some(EchoFilter {
            delay_ms: 5000.0,
            ..EchoFilter::default()
        });
        assert!(bad.validate().is_err());
        let mut zone = settings;
        zone.reverb_zone = Some(ReverbZone {
            min_distance: 20.0,
            max_distance: 10.0,
            ..ReverbZone::default()
        });
        assert!(zone.validate().is_err());
        for kind in AUDIO_EFFECT_KINDS {
            settings.set(kind, false).unwrap();
        }
        assert!(settings.is_empty());
        let json = serde_json::to_value(AudioEffectSettings {
            low_pass: Some(PassFilter::default()),
            ..AudioEffectSettings::default()
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"low_pass": {"cutoff": 5000.0, "resonance": 1.0}})
        );
    }
}
