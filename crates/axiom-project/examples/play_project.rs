use axiom_core::{Error, Result};
use axiom_game::Rules;
use axiom_project::Project;
use axiom_scene::Scene;
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            // A wide overview for the built-in Gate game.
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            project.play_desktop(root)
        }
        [root, project] => Project::load(Path::new(project))?.play_desktop(Path::new(root)),
        #[cfg(feature = "desktop-audio")]
        [flag] if flag == "--audio" => {
            let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
            let scene = Scene::load(&root.join("scenes/gate.json"))?;
            let rules = Rules::load(&root.join("games/gate.json"))?;
            let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
            project.view.distance = 27.0;
            project.view.elevation = 0.7;
            let audio = axiom_game::audio::AudioDefinition::load(&root.join("audio/gate.json"))?;
            project.play_desktop_with_audio(root, &audio)
        }
        #[cfg(feature = "desktop-audio")]
        [root, project, audio] => {
            let audio = axiom_game::audio::AudioDefinition::load(Path::new(audio))?;
            Project::load(Path::new(project))?.play_desktop_with_audio(Path::new(root), &audio)
        }
        _ => Err(Error(
            "usage: play_project [--audio | asset-root project.axiom.json [audio.json]]".into(),
        )),
    }
}
