use axiom_audio::{Clip, Mixer};
use axiom_core::Result;
use axiom_game::{
    audio::{Cue, Emitter, GameAudio},
    Game, Input, Rules,
};
use axiom_scene::Scene;
use serde_json::json;

fn main() -> Result<()> {
    let scene = Scene::from_json(include_bytes!("../../../assets/scenes/gate.json"))?;
    let rules: Rules = serde_json::from_str(include_str!("../../../assets/games/gate.json"))
        .map_err(|error| axiom_core::Error(error.to_string()))?;
    let mut game = Game::new(&scene, &rules)?;
    let mut mixer = Mixer::new(48000)?;
    mixer.add_clip(Clip::tone(48000, 220.0, 0.5)?)?;
    mixer.add_clip(Clip::tone(48000, 660.0, 0.1)?)?;
    mixer.add_clip(Clip::tone(48000, 880.0, 0.25)?)?;
    let mut audio = GameAudio::new(
        mixer,
        &game,
        vec![Emitter {
            slot: 0,
            clip: 0,
            node: 8,
            gain: 0.5,
            range: 10.0,
        }],
        vec![
            Cue {
                slot: 1,
                clip: 1,
                rule: "key_collected".into(),
                gain: 0.6,
            },
            Cue {
                slot: 2,
                clip: 2,
                rule: "exit_reached".into(),
                gain: 0.6,
            },
        ],
    )?;
    let mut frames = [[0.0f32; 2]; 800];
    let mut report = audio.sync(&game)?;
    println!("{}", json!({"sync":report}));
    while !game.won() && game.world().tick() < 120 {
        game.step(Input {
            right: true,
            ..Default::default()
        })?;
        report = audio.sync(&game)?;
        audio.render(&mut frames);
        if report.stopped_emitters > 0 || report.played_cues > 0 {
            let peak = frames.iter().fold([0.0f32; 2], |peak, frame| {
                [peak[0].max(frame[0].abs()), peak[1].max(frame[1].abs())]
            });
            println!(
                "{}",
                json!({"sync":report,"peak":peak,"active_voices":audio.mixer().active_voices()})
            );
        }
    }
    game.reset()?;
    println!(
        "{}",
        json!({"sync":audio.sync(&game)?,"active_voices":audio.mixer().active_voices()})
    );
    Ok(())
}
