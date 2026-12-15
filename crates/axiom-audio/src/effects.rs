//! Audio filters of a source or of the listener (Unity's Audio Low Pass,
//! High Pass, Echo, Distortion, Chorus and Reverb Filters). Parameters are
//! plain values carried in mixer commands; the DSP state (delay lines,
//! filter memory) is allocated once with the mixer and only reused in the
//! device callback.
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Longest echo delay (bounds the preallocated delay line).
pub const MAX_ECHO_MS: f32 = 1000.0;
const MAX_CHORUS_MS: f32 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LowPass {
    /// Cutoff frequency, 10..22000 Hz.
    pub cutoff: f32,
    /// Resonance (Q), 1..10.
    pub resonance: f32,
}

impl Default for LowPass {
    fn default() -> Self {
        Self {
            cutoff: 5000.0,
            resonance: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HighPass {
    /// Cutoff frequency, 10..22000 Hz.
    pub cutoff: f32,
    /// Resonance (Q), 1..10.
    pub resonance: f32,
}

impl Default for HighPass {
    fn default() -> Self {
        Self {
            cutoff: 5000.0,
            resonance: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Echo {
    /// Delay between repeats, 10..1000 ms.
    pub delay_ms: f32,
    /// How much of each repeat feeds the next, 0..1 (0 one repeat).
    pub decay: f32,
    /// Original sound level, 0..1.
    pub dry: f32,
    /// Echo level, 0..1.
    pub wet: f32,
}

impl Default for Echo {
    fn default() -> Self {
        Self {
            delay_ms: 500.0,
            decay: 0.5,
            dry: 1.0,
            wet: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Distortion {
    /// Distortion amount, 0..1.
    pub level: f32,
}

impl Default for Distortion {
    fn default() -> Self {
        Self { level: 0.5 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chorus {
    /// Original sound level, 0..1.
    pub dry: f32,
    /// Chorus level, 0..1.
    pub wet: f32,
    /// Base delay, 1..100 ms.
    pub delay_ms: f32,
    /// Modulation rate, 0..20 Hz.
    pub rate: f32,
    /// Modulation depth, 0..1.
    pub depth: f32,
}

impl Default for Chorus {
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reverb {
    /// Original sound level, 0..1.
    pub dry: f32,
    /// Reverberation level, 0..1.
    pub room: f32,
    /// Time for the reverberation to fade by 60 dB, 0.1..20 s.
    pub decay_time: f32,
    /// High-frequency damping of the reflections, 0..1.
    pub damping: f32,
}

impl Default for Reverb {
    fn default() -> Self {
        Self {
            dry: 1.0,
            room: 0.4,
            decay_time: 1.5,
            damping: 0.5,
        }
    }
}

/// Filters on a source or the listener, processed in a fixed order:
/// distortion, low pass, high pass, chorus, echo, reverb.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Effects {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distortion: Option<Distortion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_pass: Option<LowPass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_pass: Option<HighPass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chorus: Option<Chorus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub echo: Option<Echo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb: Option<Reverb>,
}

fn within(value: f32, low: f32, high: f32) -> bool {
    value.is_finite() && (low..=high).contains(&value)
}

impl Effects {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        let unit = |value: f32| within(value, 0.0, 1.0);
        let valid = self
            .low_pass
            .is_none_or(|f| within(f.cutoff, 10.0, 22000.0) && within(f.resonance, 1.0, 10.0))
            && self
                .high_pass
                .is_none_or(|f| within(f.cutoff, 10.0, 22000.0) && within(f.resonance, 1.0, 10.0))
            && self.echo.is_none_or(|e| {
                within(e.delay_ms, 10.0, MAX_ECHO_MS) && unit(e.decay) && unit(e.dry) && unit(e.wet)
            })
            && self.distortion.is_none_or(|d| unit(d.level))
            && self.chorus.is_none_or(|c| {
                unit(c.dry)
                    && unit(c.wet)
                    && within(c.delay_ms, 1.0, MAX_CHORUS_MS)
                    && within(c.rate, 0.0, 20.0)
                    && unit(c.depth)
            })
            && self.reverb.is_none_or(|r| {
                unit(r.dry) && unit(r.room) && within(r.decay_time, 0.1, 20.0) && unit(r.damping)
            });
        if valid {
            Ok(())
        } else {
            Err(Error("invalid audio filter settings".into()))
        }
    }
}

/// A biquad filter (RBJ cookbook), transposed direct form II.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn set(&mut self, rate: f32, cutoff: f32, q: f32, high: bool) {
        let frequency = cutoff.min(rate * 0.45);
        let w = TAU * frequency / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q.max(0.5));
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high {
            ((1.0 + cos) / 2.0, -(1.0 + cos))
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos)
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b0 / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// A circular delay line of fixed capacity.
#[derive(Debug, Clone, Default)]
struct Line {
    buffer: Vec<f32>,
    position: usize,
}

impl Line {
    fn new(length: usize) -> Self {
        Self {
            buffer: vec![0.0; length.max(1)],
            position: 0,
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.position = 0;
    }

    /// The sample written `delay` samples ago (fractional).
    fn read(&self, delay: f32) -> f32 {
        let length = self.buffer.len();
        let delay = delay.clamp(1.0, (length - 1) as f32);
        let whole = delay as usize;
        let fraction = delay - whole as f32;
        let a = self.buffer[(self.position + length - whole) % length];
        let b = self.buffer[(self.position + length - whole - 1) % length];
        a + (b - a) * fraction
    }

    fn write(&mut self, value: f32) {
        self.position = (self.position + 1) % self.buffer.len();
        self.buffer[self.position] = value;
    }
}

/// A Freeverb comb filter with damping.
#[derive(Debug, Clone, Default)]
struct Comb {
    line: Vec<f32>,
    position: usize,
    store: f32,
    feedback: f32,
}

impl Comb {
    fn process(&mut self, input: f32, damping: f32) -> f32 {
        let output = self.line[self.position];
        self.store = output * (1.0 - damping) + self.store * damping;
        self.line[self.position] = input + self.store * self.feedback;
        self.position = (self.position + 1) % self.line.len();
        output
    }
}

#[derive(Debug, Clone, Default)]
struct Allpass {
    line: Vec<f32>,
    position: usize,
}

impl Allpass {
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.line[self.position];
        let output = delayed - input;
        self.line[self.position] = input + delayed * 0.5;
        self.position = (self.position + 1) % self.line.len();
        output
    }
}

/// Freeverb comb and allpass lengths at 44.1 kHz.
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];

/// The state of one mono channel through a filter chain.
#[derive(Debug, Clone)]
pub(crate) struct Chain {
    rate: f32,
    settings: Effects,
    low: Biquad,
    high: Biquad,
    echo: Line,
    chorus: Line,
    chorus_phase: f32,
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

impl Chain {
    /// A chain for `rate`; `spread` lengthens the reverb lines (stereo).
    pub(crate) fn new(rate: u32, spread: usize) -> Self {
        let rate_f = rate as f32;
        let scale = |length: usize| ((length + spread) as f32 * rate_f / 44100.0) as usize + 1;
        Self {
            rate: rate_f,
            settings: Effects::default(),
            low: Biquad::default(),
            high: Biquad::default(),
            echo: Line::new((MAX_ECHO_MS / 1000.0 * rate_f) as usize + 2),
            chorus: Line::new((2.0 * MAX_CHORUS_MS / 1000.0 * rate_f) as usize + 2),
            chorus_phase: 0.0,
            combs: COMBS
                .iter()
                .map(|&length| Comb {
                    line: vec![0.0; scale(length)],
                    ..Comb::default()
                })
                .collect(),
            allpasses: ALLPASSES
                .iter()
                .map(|&length| Allpass {
                    line: vec![0.0; scale(length)],
                    position: 0,
                })
                .collect(),
        }
    }

    /// Silence the delay lines and filter memory (a new sound starts).
    pub(crate) fn reset(&mut self) {
        self.low.z1 = 0.0;
        self.low.z2 = 0.0;
        self.high.z1 = 0.0;
        self.high.z2 = 0.0;
        self.echo.clear();
        self.chorus.clear();
        self.chorus_phase = 0.0;
        for comb in &mut self.combs {
            comb.line.fill(0.0);
            comb.store = 0.0;
            comb.position = 0;
        }
        for allpass in &mut self.allpasses {
            allpass.line.fill(0.0);
            allpass.position = 0;
        }
    }

    /// Use new settings (coefficients only; no allocation).
    pub(crate) fn configure(&mut self, settings: &Effects) {
        if self.settings == *settings {
            return;
        }
        self.settings = *settings;
        if let Some(filter) = settings.low_pass {
            self.low
                .set(self.rate, filter.cutoff, filter.resonance, false);
        }
        if let Some(filter) = settings.high_pass {
            self.high
                .set(self.rate, filter.cutoff, filter.resonance, true);
        }
        if let Some(reverb) = settings.reverb {
            // Each comb fades by 60 dB in the decay time.
            for comb in &mut self.combs {
                let seconds = comb.line.len() as f32 / self.rate;
                comb.feedback = 10f32.powf(-3.0 * seconds / reverb.decay_time).min(0.98);
            }
        }
    }

    pub(crate) fn process(&mut self, mut x: f32) -> f32 {
        let settings = self.settings;
        if let Some(distortion) = settings.distortion {
            // Soft clipping that grows harder with the level.
            let k = 2.0 * distortion.level / (1.0 - distortion.level).max(0.01);
            x = (1.0 + k) * x / (1.0 + k * x.abs());
        }
        if settings.low_pass.is_some() {
            x = self.low.process(x);
        }
        if settings.high_pass.is_some() {
            x = self.high.process(x);
        }
        if let Some(chorus) = settings.chorus {
            let base = chorus.delay_ms / 1000.0 * self.rate;
            let delay = base * (1.0 + chorus.depth * self.chorus_phase.sin());
            self.chorus_phase = (self.chorus_phase + TAU * chorus.rate / self.rate) % TAU;
            self.chorus.write(x);
            x = x * chorus.dry + self.chorus.read(delay) * chorus.wet;
        }
        if let Some(echo) = settings.echo {
            // Read before this sample is written: one sample less.
            let delayed = self.echo.read(echo.delay_ms / 1000.0 * self.rate - 1.0);
            self.echo.write(x + delayed * echo.decay);
            x = x * echo.dry + delayed * echo.wet;
        }
        if let Some(reverb) = settings.reverb {
            let input = x * 0.015;
            let mut wet = 0.0;
            for comb in &mut self.combs {
                wet += comb.process(input, reverb.damping * 0.4);
            }
            for allpass in &mut self.allpasses {
                wet = allpass.process(wet);
            }
            x = x * reverb.dry + wet * reverb.room * 3.0;
        }
        if x.is_finite() {
            x
        } else {
            self.reset();
            0.0
        }
    }
}

/// Gain of a sine at `frequency` through `effects` (tests).
#[cfg(test)]
fn response(effects: Effects, frequency: f32) -> f32 {
    let rate = 48000;
    let mut chain = Chain::new(rate, 0);
    chain.configure(&effects);
    let mut peak = 0.0f32;
    for n in 0..rate as usize {
        let y = chain.process((TAU * frequency * n as f32 / rate as f32).sin());
        if n > rate as usize / 2 {
            peak = peak.max(y.abs());
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_shape_the_sound() {
        let low = Effects {
            low_pass: Some(LowPass {
                cutoff: 500.0,
                resonance: 1.0,
            }),
            ..Effects::default()
        };
        assert!(response(low, 100.0) > 0.9);
        assert!(response(low, 8000.0) < 0.05);
        let high = Effects {
            high_pass: Some(HighPass {
                cutoff: 2000.0,
                resonance: 1.0,
            }),
            ..Effects::default()
        };
        assert!(response(high, 100.0) < 0.05);
        assert!(response(high, 10000.0) > 0.9);
        let distortion = Effects {
            distortion: Some(Distortion { level: 0.9 }),
            ..Effects::default()
        };
        assert!(response(distortion, 440.0) <= 1.0001);
    }

    #[test]
    fn echo_repeats_and_reverb_rings_on() {
        let rate = 48000;
        let mut chain = Chain::new(rate, 0);
        chain.configure(&Effects {
            echo: Some(Echo {
                delay_ms: 100.0,
                decay: 0.5,
                dry: 1.0,
                wet: 1.0,
            }),
            ..Effects::default()
        });
        let output: Vec<f32> = (0..rate / 2)
            .map(|n| chain.process(if n == 0 { 1.0 } else { 0.0 }))
            .collect();
        let at = |ms: usize| output[ms * 48];
        assert!((at(100) - 1.0).abs() < 0.01, "first repeat");
        assert!((at(200) - 0.5).abs() < 0.01, "decayed repeat");

        chain.configure(&Effects {
            reverb: Some(Reverb::default()),
            ..Effects::default()
        });
        chain.reset();
        let tail: f32 = (0..rate)
            .map(|n| chain.process(if n == 0 { 1.0 } else { 0.0 }))
            .skip(rate as usize / 4)
            .map(f32::abs)
            .sum();
        assert!(tail > 0.01, "reverb tail");
        assert!(Effects::default().is_empty());
        let bad = Effects {
            echo: Some(Echo {
                delay_ms: 5000.0,
                ..Echo::default()
            }),
            ..Effects::default()
        };
        assert!(bad.validate().is_err());
    }
}
