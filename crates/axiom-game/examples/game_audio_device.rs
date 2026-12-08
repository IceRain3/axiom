//! Audible Gate demonstration driven by the shared native game lifecycle.
use axiom_audio::{Clip, Mixer};
use axiom_core::{Error, Result};
use axiom_game::{
    audio::{Cue, DeviceGameAudio, Emitter},
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_scene::Scene;
use std::time::{Duration, Instant};

fn main() -> Result<()> {
    let scene = Scene::from_json(include_bytes!("../../../assets/scenes/gate.json"))?;
    let rules: Rules = serde_json::from_str(include_str!("../../../assets/games/gate.json"))
        .map_err(|error| Error(error.to_string()))?;
    let mut runtime = GameRuntime::new(&scene, &rules, movement_map())?;
    let mut mixer = Mixer::new(48000)?;
    mixer.add_clip(Clip::tone(48000, 220.0, 0.5)?)?;
    mixer.add_clip(Clip::tone(48000, 660.0, 0.15)?)?;
    mixer.add_clip(Clip::tone(48000, 880.0, 0.3)?)?;
    let mut audio = DeviceGameAudio::new(
        mixer,
        runtime.game(),
        vec![Emitter {
            slot: 0,
            clip: 0,
            node: 8,
            gain: 0.3,
            range: 10.0,
        }],
        vec![
            Cue {
                slot: 1,
                clip: 1,
                rule: "key_collected".into(),
                gain: 0.5,
            },
            Cue {
                slot: 2,
                clip: 2,
                rule: "exit_reached".into(),
                gain: 0.5,
            },
        ],
    )?;
    println!(
        "Audio: {} Hz, {} channels",
        audio.sample_rate(),
        audio.channels()
    );
    audio.sync(runtime.game())?;
    runtime.set_control(1, 1.0)?;
    let start = Instant::now();
    for index in 1..=180 {
        let target = start + Duration::from_secs_f64(FIXED_DT * f64::from(index));
        if let Some(remaining) = target.checked_duration_since(Instant::now()) {
            std::thread::sleep(remaining);
        }
        runtime.advance(FIXED_DT)?;
        let report = audio.sync(runtime.game())?;
        if report.stopped_emitters > 0 || report.played_cues > 0 {
            println!("{report:?}");
        }
        if runtime.game().won() {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(400));
    if audio.failed() || audio.rejected_commands() != 0 || !runtime.game().won() {
        return Err(Error("audio device or game verification failed".into()));
    }
    runtime.shutdown()?;
    println!("Gate completed; no device command rejection.");
    Ok(())
}
