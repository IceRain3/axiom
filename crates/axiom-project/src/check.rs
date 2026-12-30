//! A scene played for a few seconds without a window, to see what its
//! scripts say: loading a project runs none of them.
use crate::{Project, ProjectSettings};
use axiom_core::{Error, Result};
use axiom_game::behaviors::{LogKind, ScriptLog};
use axiom_game::events::{PointerInput, ViewCamera};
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

/// The view of a check in pixels.
const VIEW: [f32; 2] = [1280.0, 720.0];

/// The main camera where its object is now.
fn camera_now(
    game: &axiom_game::Game,
    main: Option<u32>,
    view: axiom_render::scene3d::Camera3d,
) -> ViewCamera {
    let mut camera = ViewCamera {
        eye: view.eye,
        target: view.target,
        fov_degrees: view.fov_degrees,
        up: view.up,
        orthographic: view.orthographic,
    };
    if let Some(matrix) = main.and_then(|node| game.node_world(node)) {
        let eye = matrix.w_axis.truncate();
        let ahead = -matrix.z_axis.truncate().normalize_or_zero();
        camera.eye = eye.to_array();
        camera.target = (eye + ahead).to_array();
        camera.up = matrix.y_axis.truncate().normalize_or_zero().to_array();
    }
    let look = main.and_then(|node| game.look(node)?.camera);
    if let Some(look) = look {
        (camera.fov_degrees, camera.orthographic) = (look.fov, look.orthographic);
    }
    camera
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
        let settings = ProjectSettings::load(root)?;
        let input = settings.compile_input()?;
        let playable = project.for_build(root)?;
        for warning in playable.warnings {
            add(&mut self.warnings, None, None, warning);
        }
        // The game leaves the images over the limit out and goes on.
        if let Err(error) = playable.project.validate_images() {
            add(&mut self.errors, None, None, error.to_string());
        }
        let mut runtime = playable.project.start_project_game(root, &input)?;
        settings.apply(&mut runtime, true);
        // Every script with a mistake is told, not only the first.
        runtime.set_script_errors_stop(false);
        // Ticks go faster than the clock: work in the background would come
        // later than in the game, and at another tick each time.
        runtime.set_wait_for_background(true);
        let ticks = (seconds / FIXED_DT).round() as u64;
        let view = playable.project.game_camera().ok();
        let main = playable.project.cameras.main;
        for tick in 1..=ticks {
            // The pointer rests in the middle of the view. As in a window,
            // there is no view yet in the first tick.
            if tick > 1 {
                let camera = view.map(|view| camera_now(runtime.game(), main, view));
                runtime.set_pointer(PointerInput {
                    position: VIEW.map(|side| side / 2.0),
                    size: VIEW,
                    camera,
                    ..Default::default()
                });
            }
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

    /// Scripts that aim with the mouse work in a check as in a window.
    #[test]
    fn the_mouse_has_a_ray_from_the_main_camera() {
        let root = std::env::temp_dir().join(format!("axiom-check-ray-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let place = axiom_scene::Transform {
            translation: [0.0, 5.0, 0.0],
            ..Default::default()
        };
        let nodes = serde_json::json!([{"id": 1, "name": "Eye", "transform": place}]);
        let scene = serde_json::json!({"version": 1, "nodes": nodes});
        let scene = axiom_scene::Scene::new(serde_json::from_value(scene).unwrap()).unwrap();
        std::fs::write(
            root.join("Eye.rhai"),
            r#"fn update(ctx) {
                ctx.x += 1.0;
                let ray = ctx.mouse_ray();
                if ctx.frame < 2 { return; }
                if (ray.origin.y - 5.0).abs() > 0.01 || ray.direction.z > -0.99 { error("wrong " + ray); }
                if ray.origin.x < 1.0 { error("left behind: " + ray); }
            }"#,
        )
        .unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        let camera = crate::CameraSettings::default();
        project.cameras.components.insert(1, camera);
        project.cameras.main = Some(1);
        let project = project.stage_script(1, Some("Eye.rhai".into())).unwrap();
        let check = project.check_play(&root, 0.5).unwrap();
        assert_eq!((check.errors, check.seconds), (vec![], 0.5));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A floor and a wall of numbers made in the background are there in
    /// time and at the same tick in every check.
    #[test]
    fn a_check_waits_for_the_background_and_repeats_itself() {
        let root = std::env::temp_dir().join(format!("axiom-check-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let nodes = serde_json::json!([
            {"id": 1, "name": "Ground", "transform": axiom_scene::Transform::default()},
            {"id": 2, "name": "Ball", "transform": axiom_scene::Transform {
                translation: [0.0, 1.0, 0.0], ..Default::default() }},
        ]);
        let scene = serde_json::json!({"version": 1, "nodes": nodes});
        let scene = axiom_scene::Scene::new(serde_json::from_value(scene).unwrap()).unwrap();
        let ball: axiom_game::BodySpec = serde_json::from_value(serde_json::json!(
            {"node": 2, "half_extents": [0.5, 0.5, 0.5], "shape": "sphere", "dynamic": true}
        ))
        .unwrap();
        let module = "(module (func (export \"count\") (param i32) (result i32) (local i32)
            (loop (local.set 1 (i32.add (local.get 1) (i32.const 1)))
              (br_if 0 (i32.lt_s (local.get 1) (local.get 0)))) (local.get 1)))";
        std::fs::write(root.join("slow.wasm"), wat::parse_str(module).unwrap()).unwrap();
        std::fs::write(
            root.join("Ground.rhai"),
            r#"fn start(ctx) {
                let points = floats(0);
                let faces = ints(0);
                for z in 0..60 { for x in 0..60 { points.push(vec3(x - 30, 0, z - 30)); } }
                for z in 0..59 { for x in 0..59 {
                    let a = z * 60 + x;
                    faces.append([a, a + 60, a + 1, a + 1, a + 60, a + 61]);
                } }
                ctx.collider_mesh = ctx.create_mesh(#{ vertices: points, indices: faces });
                ctx.in_background(ctx.get_module("slow.wasm"), "count", [30000000], "counted");
                ctx.build_nav_mesh("walks");
            }
            fn counted(ctx, n) { warn(`counted ${n} at ${ctx.frame}`); }
            fn walks(ctx, done) { warn(`floors at ${ctx.frame}`); }
            fn update(ctx) {
                if ctx.collider_ready && !("told" in ctx.state) { ctx.state.told = true; warn(`collider at ${ctx.frame}`); }
                if ctx.frame == 110 { warn(`the ball is at ${ctx.find("Ball").y}`); }
            }"#,
        )
        .unwrap();
        let project = Project::from_scene(&root, &scene, None, None)
            .unwrap()
            .stage_collider(2, Some(ball))
            .and_then(|project| project.stage_script(1, Some("Ground.rhai".into())))
            .unwrap();
        let mut first = None;
        for _ in 0..4 {
            let check = project.check_play(&root, 2.0).unwrap();
            assert!(check.errors.is_empty(), "{check:?}");
            let said: Vec<String> = check
                .warnings
                .iter()
                .map(|line| line.text.clone())
                .collect();
            assert_eq!(said.len(), 4, "{said:?}");
            let ball = said
                .iter()
                .find_map(|line| line.strip_prefix("the ball is at "));
            let height: f32 = ball.unwrap().parse().unwrap();
            assert!((height - 0.5).abs() < 0.05, "{said:?}");
            assert_eq!(first.get_or_insert_with(|| said.clone()), &said);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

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
