//! Generic shipping player. No editor or authoring dependencies.
use axiom_core::{Error, Result};
use axiom_game::desktop::{DesktopGame, Presentation};
use axiom_project::{Project, ProjectSettings};

fn main() -> Result<()> {
    let exe = std::env::current_exe().map_err(|error| Error(error.to_string()))?;
    let directory = exe
        .parent()
        .ok_or_else(|| Error("missing executable directory".into()))?;
    let root = directory.join("assets");
    let path = directory.join("project.ascene");
    let path = if path.exists() {
        path
    } else {
        directory.join("project.axiom.json")
    };
    let project = Project::load(&path)?;
    // Input actions, title and window from ProjectSettings.json (defaults
    // when the package has none).
    let settings = ProjectSettings::load(&root)?;
    let input = settings.compile_input()?;
    let mut runtime = project.start_project_game(&root, &input)?;
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => {
            let desktop = match project.project_desktop_settings(&settings, &input) {
                Ok(desktop) => desktop,
                Err(error) => {
                    runtime.shutdown()?;
                    return Err(error);
                }
            };
            let game = DesktopGame::new(&root, runtime, desktop)?;
            #[cfg(feature = "desktop-gamepad")]
            let game = {
                let (game, error) = game.with_gamepads(&input.slots);
                if let Some(error) = error {
                    eprintln!("AXIOM: playing without gamepads: {error}");
                }
                game
            };
            #[cfg(feature = "desktop-audio")]
            let game = {
                let (game, error) = project.with_scene_audio(&root, game);
                if let Some(error) = error {
                    eprintln!("AXIOM: playing without sound: {error}");
                }
                game
            };
            game.with_presentation(Presentation {
                camera: None,
                title: Some(|game| {
                    if game.native_mode() {
                        return format!("AXIOM Game | {} | R: reset | Space: pause | Esc: quit", game.behavior_status().unwrap_or_else(|| "Playing".into()));
                    }
                    let status = if game.won() { "Victory" } else { "Playing" };
                    format!("AXIOM Game | {status} | {}/{} | WASD | R: reset | Space: pause | Esc: quit", game.score(), game.target())
                }),
            })
            .run()
        }
        [flag] if flag == "--verify" => {
            runtime.advance(axiom_game::FIXED_DT)?;
            println!(
                "AXIOM package verified: {} scene nodes, {} assets",
                project.scene.nodes.len(),
                project.visual.materials.len()
            );
            runtime.shutdown()
        }
        _ => {
            runtime.shutdown()?;
            Err(Error("usage: axiom-player [--verify]".into()))
        }
    }
}
