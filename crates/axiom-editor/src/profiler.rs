//! Frame samples for the Profiler panel (Unity's Profiler, simplified):
//! the scene host records one plain struct per editor frame; JSON is made
//! only when the panel reads `project_session.profiler`.
use serde::Serialize;
use std::collections::VecDeque;

/// Frames kept (about five seconds at 60 FPS).
pub const HISTORY: usize = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct FrameSample {
    /// Editor frame time, milliseconds.
    pub frame_ms: f32,
    /// Game simulation (fixed ticks, scripts, physics) this frame.
    pub game_ms: f32,
    /// Fixed ticks run this frame.
    pub ticks: u32,
    pub playing: bool,
    /// Last rendered view: meshes submitted, visible after culling, draws.
    pub submitted: u32,
    pub visible: u32,
    pub draw_calls: u32,
    pub shadow_draw_calls: u32,
    pub cull_ms: f32,
    pub encode_ms: f32,
    /// Delayed GPU time of the opaque pass, when the adapter reports it.
    pub gpu_ms: Option<f32>,
    /// Particles alive.
    pub particles: u32,
}

#[derive(Debug)]
pub struct Profiler {
    samples: VecDeque<FrameSample>,
    recording: bool,
}

impl Default for Profiler {
    fn default() -> Self {
        Self {
            samples: VecDeque::with_capacity(HISTORY),
            recording: true,
        }
    }
}

impl Profiler {
    pub fn record(&mut self, sample: FrameSample) {
        if !self.recording {
            return;
        }
        if self.samples.len() == HISTORY {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn recording(&self) -> bool {
        self.recording
    }

    pub fn set_recording(&mut self, recording: bool) {
        self.recording = recording;
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn samples(&self) -> impl ExactSizeIterator<Item = &FrameSample> + '_ {
        self.samples.iter()
    }

    /// The panel's view: latest sample, averages and maxima over the
    /// history, and the frame and game time series.
    pub fn report(&self) -> serde_json::Value {
        let count = self.samples.len();
        let average = |field: fn(&FrameSample) -> f32| {
            if count == 0 {
                0.0
            } else {
                self.samples.iter().map(field).sum::<f32>() / count as f32
            }
        };
        let maximum =
            |field: fn(&FrameSample) -> f32| self.samples.iter().map(field).fold(0.0_f32, f32::max);
        let frame = average(|sample| sample.frame_ms);
        serde_json::json!({
            "recording": self.recording,
            "count": count,
            "latest": self.samples.back(),
            "average": {
                "frame_ms": frame,
                "fps": if frame > 0.0 { 1000.0 / frame } else { 0.0 },
                "game_ms": average(|sample| sample.game_ms),
                "draw_calls": average(|sample| sample.draw_calls as f32),
            },
            "max": {
                "frame_ms": maximum(|sample| sample.frame_ms),
                "game_ms": maximum(|sample| sample.game_ms),
            },
            "frame_ms": self.samples.iter().map(|sample| sample.frame_ms).collect::<Vec<_>>(),
            "game_ms": self.samples.iter().map(|sample| sample.game_ms).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_bounded_history_and_reports_averages() {
        let mut profiler = Profiler::default();
        for index in 0..(HISTORY + 10) {
            profiler.record(FrameSample {
                frame_ms: if index % 2 == 0 { 10.0 } else { 30.0 },
                game_ms: 2.0,
                draw_calls: 4,
                ..FrameSample::default()
            });
        }
        assert_eq!(profiler.samples().len(), HISTORY);
        let report = profiler.report();
        assert_eq!(report["average"]["frame_ms"], 20.0);
        assert_eq!(report["average"]["fps"], 50.0);
        assert_eq!(report["max"]["frame_ms"], 30.0);
        assert_eq!(report["frame_ms"].as_array().unwrap().len(), HISTORY);
        profiler.set_recording(false);
        profiler.record(FrameSample::default());
        profiler.clear();
        assert_eq!(profiler.report()["count"], 0);
        assert_eq!(profiler.report()["latest"], serde_json::Value::Null);
    }
}
