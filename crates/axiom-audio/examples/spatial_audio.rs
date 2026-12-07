use axiom_audio::{output::Output, Clip, Command, Mixer, Source};
use axiom_core::{Error, Result};
use axiom_scene::Scene;
use std::path::Path;
use std::time::Duration;

fn main() -> Result<()> {
    let scene = Scene::load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/scenes/audio.json"
    )))?;
    let mut mixer = Mixer::default();
    let clip = mixer.add_clip(Clip::tone(48000, 523.25, 0.5)?)?;
    let output = Output::open(mixer)?;
    println!(
        "Audio: {} Hz, {} channel(s)",
        output.sample_rate, output.channels
    );
    if output.channels == 1 {
        println!("Mono output: left/right comparison unavailable.");
    }
    std::thread::sleep(Duration::from_millis(250));
    for (node, label) in [(1, "LEFT"), (2, "CENTER"), (3, "RIGHT"), (4, "FAR / QUIET")] {
        println!("{label}");
        let source = Source::default().at_node(&scene, node)?;
        output.send(Command::Play {
            slot: 0,
            clip,
            source,
        })?;
        std::thread::sleep(Duration::from_millis(850));
        if output.failed() || output.rejected_commands() != 0 {
            return Err(Error("audio output or command failed".into()));
        }
    }
    println!("Audio demo complete.");
    Ok(())
}
