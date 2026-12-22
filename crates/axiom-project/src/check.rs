//! A scene played for a few seconds without a window, to see what its
//! scripts say: loading a project runs none of them.
use crate::{Project, ProjectSettings};
use axiom_core::{Error, Result};
use axiom_game::behaviors::{LogKind, ScriptLog};
use axiom_game::{HostRequest, FIXED_DT};
use std::path::{Path, PathBuf};

/// The longest check, in seconds of the game.
pub const MAX_CHECK_SECONDS: f64 = 600.0;
/// Most different messages kept.
const MAX_MESSAGES: usize = 200;

/// Something a script or the engine complained about.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CheckMessage {
    /// The script and its line, when a script is to blame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub text: String,
    /// How many times it was said.
    pub times: usize,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct SceneCheck {
    /// Seconds of the game that passed.
    pub seconds: f64,
    pub errors: Vec<CheckMessage>,
    pub warnings: Vec<CheckMessage>,
    /// Why it ended early: a script quit the game or went to a scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

fn add(list: &mut Vec<CheckMessage>, path: Option<String>, line: Option<u32>, text: String) {
    let same =
        |known: &&mut CheckMessage| (&known.path, known.line, &known.text) == (&path, line, &text);
    if let Some(known) = list.iter_mut().find(same) {
        known.times += 1;
    } else if list.len() < MAX_MESSAGES {
        list.push(CheckMessage {
            path,
            line,
            text,
            times: 1,
        });
    }
}

impl SceneCheck {
    fn hear(&mut self, log: ScriptLog) {
        let list = match log.kind {
            LogKind::Info => return,
            LogKind::Warning => &mut self.warnings,
            LogKind::Error | LogKind::Fault => &mut self.errors,
        };
        let path = Some(log.path).filter(|path| !path.is_empty());
        add(list, path, log.line, log.text);
    }

    fn play(&mut self, project: &Project, root: &Path, seconds: f64) -> Result<()> {
        let input = ProjectSettings::load(root)?.compile_input()?;
        let playable = project.for_play(root)?;
        for warning in playable.warnings {
            add(&mut self.warnings, None, None, warning);
        }
        // The game leaves the images over the limit out and goes on.
        if let Err(error) = playable.project.effects.validate_images() {
            add(&mut self.errors, None, None, error.to_string());
        }
        let mut runtime = playable.project.start_project_game(root, &input)?;
        // Every script with a mistake is told, not only the first.
        runtime.set_script_errors_stop(false);
        let ticks = (seconds / FIXED_DT).round() as u64;
        for tick in 1..=ticks {
            let advanced = runtime.advance(FIXED_DT);
            for log in runtime.game().drain_script_logs() {
                self.hear(log);
            }
            advanced?;
            self.seconds = tick as f64 * FIXED_DT;
            self.ended =
                runtime.game().drain_host_requests().into_iter().next().map(
                    |request| match request {
                        HostRequest::Quit => "quit".into(),
                        HostRequest::LoadScene(path) => format!("load_scene {path}"),
                    },
                );
            if self.ended.is_some() {
                break;
            }
        }
        runtime.shutdown()
    }
}

impl Project {
    /// Play the scene for `seconds` of the game, as fast as it goes, without
    /// a window, sound or anybody at the controls. What keeps it from
    /// starting is among the errors too.
    pub fn check_play(&self, root: &Path, seconds: f64) -> Result<SceneCheck> {
        if !(FIXED_DT..=MAX_CHECK_SECONDS).contains(&seconds) {
            return Err(Error(format!(
                "a check takes from {FIXED_DT:.3} to {MAX_CHECK_SECONDS} seconds"
            )));
        }
        let mut check = SceneCheck::default();
        if let Err(error) = self.check_assets_and_play(&mut check, root, seconds) {
            add(&mut check.errors, None, None, error.to_string());
        }
        Ok(check)
    }

    fn check_assets_and_play(
        &self,
        check: &mut SceneCheck,
        root: &Path,
        seconds: f64,
    ) -> Result<()> {
        self.validate_assets(root)?;
        check.play(self, root, seconds)
    }
}

/// The scenes of a project (`.ascene` files under its asset root), relative
/// to it, in order.
pub fn scene_files(root: &Path) -> Result<Vec<PathBuf>> {
    let io = |error: std::io::Error| Error(format!("{}: {error}", root.display()));
    let mut scenes = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(io)? {
            let entry = entry.map_err(io)?;
            let (kind, path) = (entry.file_type().map_err(io)?, entry.path());
            // Links are not followed: they may lead out or around.
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "ascene") {
                let inside = path.strip_prefix(root).unwrap_or(&path);
                scenes.push(inside.to_path_buf());
            }
        }
    }
    scenes.sort();
    Ok(scenes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptComponent;

    #[test]
    fn a_check_tells_every_mistake_of_the_scripts() {
        let root = std::env::temp_dir().join(format!("axiom-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::create_dir_all(root.join("Scenes")).unwrap();
        let nodes: Vec<_> = (1..=3)
            .map(|id| {
                serde_json::json!({"id": id, "name": format!("N{id}"),
                    "transform": axiom_scene::Transform::default()})
            })
            .collect();
        let scene = serde_json::json!({"version": 1, "nodes": nodes});
        let scene = axiom_scene::Scene::new(serde_json::from_value(scene).unwrap()).unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        let mut attach = |id: u32, name: &str, source: &str| {
            let path = format!("Scripts/{name}.rhai");
            std::fs::write(root.join(&path), source).unwrap();
            project
                .scripts
                .insert(id, vec![ScriptComponent::new(path.as_str())]);
        };
        attach(
            1,
            "Late",
            "fn update(ctx) {\n if ctx.time > 1.0 { oops(); }\n}",
        );
        attach(2, "Early", "fn start(ctx) { ctx.speed_of_light.x = 1; }");
        attach(
            3,
            "Loud",
            "fn update(ctx) { print(\"hi\"); warn(\"low\"); }",
        );
        let check = project.check_play(&root, 2.0).unwrap();
        let paths: Vec<_> = check
            .errors
            .iter()
            .map(|error| (error.path.as_deref().unwrap(), error.line))
            .collect();
        assert_eq!(
            paths,
            [
                ("Scripts/Early.rhai", Some(1)),
                ("Scripts/Late.rhai", Some(2))
            ],
            "{check:?}"
        );
        assert_eq!((check.warnings.len(), check.warnings[0].times), (1, 120));
        assert!((check.seconds - 2.0).abs() < 1e-6 && check.ended.is_none());
        // A second is not enough to see the late one.
        assert_eq!(project.check_play(&root, 0.5).unwrap().errors.len(), 1);
        // The scene may end by itself, and may not start at all.
        std::fs::write(
            root.join("Scripts/Early.rhai"),
            "fn update(ctx) { ctx.quit(); }",
        )
        .unwrap();
        let check = project.check_play(&root, 2.0).unwrap();
        assert_eq!(check.ended.as_deref(), Some("quit"));
        assert!(check.errors.is_empty() && check.seconds < 0.1);
        std::fs::write(root.join("Scripts/Early.rhai"), "fn update(ctx) { let }").unwrap();
        let check = project.check_play(&root, 2.0).unwrap();
        assert!(check.errors[0].text.contains("Early.rhai"), "{check:?}");
        assert!(project.check_play(&root, 0.0).is_err());
        assert!(project.check_play(&root, f64::NAN).is_err());
        // Scenes are found in every folder.
        std::fs::write(root.join("Scenes/B.ascene"), "").unwrap();
        std::fs::write(root.join("A.ascene"), "").unwrap();
        let scenes = scene_files(&root).unwrap();
        assert_eq!(
            scenes,
            [Path::new("A.ascene"), Path::new("Scenes/B.ascene")]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
