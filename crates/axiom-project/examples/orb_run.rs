//! Standalone sample game using the exact project opened by the editor.
use axiom_core::{Error, Result};
use axiom_game::{runtime::GameRuntime, FIXED_DT};
use axiom_project::Project;
use std::path::{Path, PathBuf};

const PROJECT: &[u8] = include_bytes!("../../../assets/projects/orb-run.axiom.json");

fn check(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(Error(message.into()));
    }
    Ok(())
}

fn move_to(runtime: &mut GameRuntime, axis: usize, target: f32) -> Result<()> {
    let (negative, positive) = if axis == 0 { (0, 1) } else { (2, 3) };
    for _ in 0..240 {
        let delta = target - runtime.game().player_position()[axis];
        if delta.abs() < 0.1 || runtime.game().won() {
            runtime.set_control(negative, 0.0)?;
            runtime.set_control(positive, 0.0)?;
            return Ok(());
        }
        runtime.set_control(negative, if delta < 0.0 { 1.0 } else { 0.0 })?;
        runtime.set_control(positive, if delta > 0.0 { 1.0 } else { 0.0 })?;
        runtime.advance(FIXED_DT)?;
    }
    Err(Error("Orb Run route did not reach waypoint".into()))
}

fn complete(runtime: &mut GameRuntime) -> Result<()> {
    move_to(runtime, 2, -3.0)?;
    check(runtime.game().score() == 1, "first orb not collected")?;
    move_to(runtime, 0, 4.0)?;
    check(runtime.game().score() == 2, "second orb not collected")?;
    move_to(runtime, 2, 1.0)?;
    check(
        runtime.game().score() == 3 && !runtime.game().won(),
        "third orb or exit guard failed",
    )?;
    check(
        runtime
            .game()
            .render_objects()
            .all(|object| ![3, 4, 5].contains(&object.node)),
        "collected orbs still visible",
    )?;
    move_to(runtime, 2, 4.0)?;
    check(runtime.game().won(), "exit did not register victory")
}

fn verify(root: &Path, project: &Project) -> Result<()> {
    let mut runtime = project.start_game(root)?;
    let result = (|| {
        let initial = runtime.game().player_position();
        move_to(&mut runtime, 0, 4.0)?;
        move_to(&mut runtime, 2, 4.0)?;
        check(
            !runtime.game().won() && runtime.game().score() == 0,
            "exit allowed premature victory",
        )?;
        runtime.reset()?;
        complete(&mut runtime)?;
        let ticks = runtime.game().world().tick();
        runtime.reset()?;
        check(
            runtime.game().score() == 0
                && !runtime.game().won()
                && runtime.game().player_position() == initial,
            "reset failed",
        )?;
        check(
            runtime
                .game()
                .render_objects()
                .filter(|object| [3, 4, 5].contains(&object.node))
                .count()
                == 3,
            "reset did not restore orbs",
        )?;
        complete(&mut runtime)?;
        check(runtime.game().world().tick() == ticks, "replay diverged")?;
        println!("Orb Run acceptance: score=3/3 won=true premature_exit_blocked=true reset=true replay=true ticks={ticks}");
        Ok(())
    })();
    let shutdown = runtime.shutdown();
    result?;
    shutdown
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut verify_only = false;
    let mut root = None;
    let mut path = None;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--verify") if !verify_only => verify_only = true,
            Some("--assets") if root.is_none() => {
                root = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| Error("missing asset root".into()))?,
                ));
            }
            Some("--project") if path.is_none() => {
                path = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| Error("missing project path".into()))?,
                ));
            }
            _ => {
                return Err(Error(
                    "usage: orb_run [--verify] [--assets root] [--project file]".into(),
                ))
            }
        }
    }
    let root = match root {
        Some(root) => root,
        None => std::env::current_exe()
            .map_err(|error| Error(error.to_string()))?
            .parent()
            .ok_or_else(|| Error("missing executable directory".into()))?
            .to_path_buf(),
    };
    let project = match path {
        Some(path) => Project::load(&path)?,
        None => Project::from_json(PROJECT)?,
    };
    if verify_only {
        return verify(&root, &project);
    }
    #[cfg(feature = "desktop")]
    {
        use axiom_game::desktop::{DesktopGame, Presentation};
        let runtime = project.start_game(&root)?;
        return DesktopGame::new(&root, runtime, project.desktop_settings())?
            .with_presentation(Presentation {
                camera: None,
                title: Some(|game| {
                    let status = if game.won() {
                        "VICTORY!"
                    } else {
                        "Collect 3 orbs, then reach the green exit"
                    };
                    format!(
                        "Orb Run | {}/{} | {status} | WASD | R: reset | Space: pause | Esc: quit",
                        game.score(),
                        game.target()
                    )
                }),
            })
            .run();
    }
    #[cfg(not(feature = "desktop"))]
    verify(&root, &project)
}

#[test]
fn actual_embedded_scene_is_playable_and_resettable() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let project = Project::from_json(PROJECT).unwrap();
    verify(root, &project).unwrap();
}
