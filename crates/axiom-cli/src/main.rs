mod agent;
mod module;
mod plugin;

use axiom::prelude::*;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

type CliResult<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Inspect {
        id: Value,
    },
    Describe {
        id: Value,
        command: String,
    },
    Observe {
        id: Value,
        command: String,
        input: Value,
    },
    Call {
        id: Value,
        command: String,
        input: Value,
    },
}

fn engine() -> Result<Engine> {
    let mut engine = Engine::new();
    engine
        .add(CorePlugin)?
        .add(RuntimePlugin)?
        .add(InputPlugin)?;
    #[cfg(feature = "render")]
    engine
        .add(axiom_render::RenderPlugin)?
        .add(axiom_render::scene3d::Scene3dPlugin)?;
    #[cfg(feature = "physics")]
    engine.add(axiom_physics::PhysicsPlugin)?;
    #[cfg(feature = "scene")]
    engine.add(axiom_scene::ScenePlugin)?;
    #[cfg(feature = "game")]
    engine.add(axiom_game::probe::GameProbePlugin)?;
    #[cfg(feature = "animation")]
    engine.add(axiom_animation::AnimationPlugin)?;
    #[cfg(feature = "audio")]
    {
        engine.add(axiom_audio::AudioPlugin)?;
        let mixer = engine
            .services_mut()
            .get_mut::<axiom_audio::Mixer>()
            .expect("registered audio mixer");
        mixer.add_clip(axiom_audio::Clip::tone(48000, 440.0, 0.5)?)?;
    }
    Ok(engine)
}

fn response(engine: &mut Engine, line: &str) -> Value {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(error) => return json!({"id": null, "error": {"message": error.to_string()}}),
    };
    let id = parsed.get("id").cloned().unwrap_or(Value::Null);
    let request = match serde_json::from_value::<Request>(parsed) {
        Ok(request) => request,
        Err(error) => return json!({"id": id, "error": {"message": error.to_string()}}),
    };
    let (id, result) = match request {
        Request::Inspect { id } => (
            id,
            serde_json::to_value(engine.inspect()).map_err(|error| Error(error.to_string())),
        ),
        Request::Describe { id, command } => (
            id,
            engine.describe(&command).and_then(|info| {
                serde_json::to_value(info).map_err(|error| Error(error.to_string()))
            }),
        ),
        Request::Observe { id, command, input } => (id, engine.observe(&command, input)),
        Request::Call { id, command, input } => (id, engine.invoke(&command, input)),
    };
    match result {
        Ok(value) => json!({"id": id, "result": value}),
        Err(error) => json!({"id": id, "error": {"message": error.to_string()}}),
    }
}

fn serve(engine: &mut Engine, input: impl BufRead, mut output: impl Write) -> CliResult<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        writeln!(output, "{}", response(engine, &line))?;
        output.flush()?;
    }
    Ok(())
}

/// Remove `--plugins <dir>` from the arguments.
fn split_plugins(args: &[String]) -> CliResult<(Option<std::path::PathBuf>, Vec<String>)> {
    let mut plugins = None;
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--plugins" {
            let dir = iter.next().ok_or("--plugins needs a directory")?;
            plugins = Some(std::path::PathBuf::from(dir));
        } else {
            rest.push(arg.clone());
        }
    }
    Ok((plugins, rest))
}

fn run(args: &[String]) -> CliResult<()> {
    let (plugins, args) = split_plugins(args)?;
    let args = args.as_slice();
    if let [command, rest @ ..] = args {
        if command == "module" {
            let value = module::run(rest)?;
            println!("{value:#}");
            return Ok(());
        }
        if command == "plugin" {
            let value = plugin::run(rest)?;
            println!("{value:#}");
            return Ok(());
        }
    }
    #[cfg(feature = "animation")]
    if let [command, mode, scene, clip_a, time_a, clip_b, time_b, weight] = args {
        if command == "animation" && mode == "blend" {
            use std::path::Path;
            let scene = axiom_scene::Scene::load(Path::new(scene))?;
            let a = axiom_animation::Player::new(
                axiom_animation::Clip::load(Path::new(clip_a))?,
                &scene,
            )?;
            let b = axiom_animation::Player::new(
                axiom_animation::Clip::load(Path::new(clip_b))?,
                &scene,
            )?;
            let time_a: f32 = time_a.parse()?;
            let time_b: f32 = time_b.parse()?;
            let weight: f32 = weight.parse()?;
            let pose = axiom_animation::blend_pose(&scene, &a, time_a, &b, time_b, weight)?;
            let nodes: Vec<_> = pose.iter().map(|(node,matrix)|json!({"id":node.id,"transform":node.transform,"world_matrix":matrix.to_cols_array_2d()})).collect();
            println!(
                "{}",
                json!({"time_a":time_a,"time_b":time_b,"weight":weight,"nodes":nodes})
            );
            return Ok(());
        }
    }
    #[cfg(feature = "animation")]
    if let [command, mode, scene, clip, time] = args {
        if command == "animation" && mode == "sample" {
            use std::path::Path;
            let scene = axiom_scene::Scene::load(Path::new(scene))?;
            let clip = axiom_animation::Clip::load(Path::new(clip))?;
            let player = axiom_animation::Player::new(clip, &scene)?;
            let time: f32 = time.parse()?;
            let pose = player.sample_at(&scene, time)?;
            let nodes: Vec<_> = pose.iter().map(|(node, matrix)| json!({"id":node.id,"transform":node.transform,"world_matrix":matrix.to_cols_array_2d()})).collect();
            println!("{}", json!({"time":time,"nodes":nodes}));
            return Ok(());
        }
    }
    #[cfg(feature = "game")]
    if let [command, mode, scene, rules, segments] = args {
        if command == "game" && mode == "probe" {
            use std::path::Path;
            let scene = axiom_scene::Scene::load(Path::new(scene))?;
            let rules = axiom_game::Rules::load(Path::new(rules))?;
            let segments: Vec<axiom_game::probe::Segment> = if segments == "-" {
                use std::io::Read;
                let mut bytes = Vec::new();
                io::stdin().lock().take(65537).read_to_end(&mut bytes)?;
                if bytes.len() > 65536 {
                    return Err("game probe input exceeds 65536 bytes".into());
                }
                serde_json::from_slice(&bytes)?
            } else {
                serde_json::from_str(segments)?
            };
            println!(
                "{}",
                json!(axiom_game::probe::run(&scene, &rules, &segments)?)
            );
            return Ok(());
        }
    }
    #[cfg(feature = "project")]
    if let [command, mode, rest @ ..] = args {
        if command == "project" {
            use axiom_project::Project;
            use std::path::Path;

            match (mode.as_str(), rest) {
                ("validate", [root, path]) => {
                    let project = Project::load(Path::new(path))?;
                    let assets = project.validate_assets(Path::new(root))?;
                    project.validate_images()?;
                    println!(
                        "{}",
                        json!({"valid":true,"nodes":project.scene.nodes.len(),"assets":assets.len()})
                    );
                    return Ok(());
                }
                ("roundtrip", [root, source, target]) => {
                    let project = Project::load(Path::new(source))?;
                    let assets = project.validate_assets(Path::new(root))?;
                    project.save_new(Path::new(target), &assets)?;
                    println!("{}", json!({"saved": true}));
                    return Ok(());
                }
                ("check", [folder, rest @ ..]) => return check(Path::new(folder), rest),
                _ => return Err(
                    "usage: axiom project check <project-folder> [scene] [--seconds N] | axiom project validate <asset-root> <path> | axiom project roundtrip <asset-root> <source> <new-target>"
                        .into(),
                ),
            }
        }
    }
    #[cfg(feature = "scene")]
    if let [command, mode, rest @ ..] = args {
        if command == "scene" {
            use axiom_scene::Scene;
            use std::path::Path;

            match (mode.as_str(), rest) {
                ("validate", [path]) => {
                    let scene = Scene::load(Path::new(path))?;
                    println!("{}", json!({"nodes": scene.document().nodes.len(), "valid": true}));
                    return Ok(());
                }
                ("roundtrip", [source, target]) => {
                    Scene::load(Path::new(source))?.save_new(Path::new(target))?;
                    println!("{}", json!({"saved": true}));
                    return Ok(());
                }
                _ => return Err("usage: axiom scene validate <path> | axiom scene roundtrip <source> <new-target>".into()),
            }
        }
    }
    let mut engine = engine()?;
    if let Some(dir) = &plugins {
        plugin::install(&mut engine, dir)?;
    }
    if let [command, rest @ ..] = args {
        if command == "agent" {
            return agent::run(&mut engine, rest);
        }
    }
    let value =
        match args {
            [command] if command == "serve" => {
                return serve(&mut engine, io::stdin().lock(), io::stdout().lock());
            }
            [command] if command == "inspect" => serde_json::to_value(engine.inspect())?,
            [command, name] if command == "describe" => serde_json::to_value(engine.describe(name)?)?,
            [command, name, input] if command == "observe" => engine.observe(name, serde_json::from_str(input)?)?,
            [command, name, input] if command == "call" => {
                engine.invoke(name, serde_json::from_str(input)?)?
            }
            _ => return Err(
                format!("usage: axiom [--plugins <dir>] inspect | describe <command> | observe <command> <json> | call <command> <json> | serve | agent\n{}\n{}", plugin::USAGE, module::USAGE)
                    .into(),
            ),
        };
    println!("{value:#}");
    Ok(())
}

/// `axiom project check`: play the scenes of a project without a window and
/// print what their scripts complain about, a JSON line for each scene.
#[cfg(feature = "project")]
fn check(folder: &std::path::Path, options: &[String]) -> CliResult<()> {
    use axiom_project::{scene_file, scene_files, Project};
    let (mut scene, mut seconds) = (None, 5.0);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--seconds" => seconds = options.next().ok_or("--seconds needs a number")?.parse()?,
            name if scene.is_none() && !name.starts_with('-') => scene = Some(name),
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    let assets = folder.join("assets");
    let root = if assets.is_dir() {
        assets
    } else {
        folder.to_path_buf()
    };
    let mut scenes = scene_files(&root)?;
    if scenes.is_empty() {
        return Err(format!("no .ascene files in {}", root.display()).into());
    }
    if let Some(name) = scene {
        // By its path, or by its name alone.
        let path = scene_file(name);
        scenes.retain(|scene| {
            scene.as_path() == std::path::Path::new(&path)
                || scene.file_stem().is_some_and(|stem| stem == name)
        });
        if scenes.is_empty() {
            return Err(format!("no scene {name} in {}", root.display()).into());
        }
    }
    let mut errors = 0;
    for scene in scenes {
        let mut report = match Project::load(&root.join(&scene)) {
            Ok(project) => serde_json::to_value(project.check_play(&root, seconds)?)?,
            Err(error) => json!({"seconds": 0.0, "errors": [{"text": error.to_string()}]}),
        };
        errors += report["errors"].as_array().map_or(0, Vec::len);
        report["scene"] = json!(scene.to_string_lossy().replace('\\', "/"));
        println!("{report}");
    }
    match errors {
        0 => Ok(()),
        count => Err(format!("errors: {count}").into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", json!({"error": error.to_string()}));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reflection_and_read_only_protocol() {
        let mut engine = engine().unwrap();
        let reply = response(
            &mut engine,
            r#"{"id":1,"method":"describe","command":"world.spawn"}"#,
        );
        assert_eq!(reply["result"]["access"], "write");
        let denied = response(
            &mut engine,
            r#"{"id":2,"method":"observe","command":"world.spawn","input":{"name":"denied"}}"#,
        );
        assert!(denied["error"].is_object());
        let reply = response(
            &mut engine,
            r#"{"id":3,"method":"observe","command":"world.status","input":{}}"#,
        );
        assert_eq!(reply["result"]["entities"], 0);
        let reply = response(&mut engine, r#"{"id":4,"method":"inspect"}"#);
        assert!(reply["result"]["plugin_details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|plugin| plugin["name"] == "world"));
        #[cfg(feature = "physics")]
        {
            assert_eq!(
                engine.describe("physics.raycast").unwrap().access,
                CommandAccess::Read
            );
            assert_eq!(
                engine.describe("physics.initialize").unwrap().access,
                CommandAccess::Write
            );
        }
    }

    #[cfg(feature = "project")]
    #[test]
    fn project_check_plays_the_scenes_of_a_folder() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/orb-run").to_owned();
        let check = |rest: &[&str]| {
            let mut args = vec!["project".to_owned(), "check".into(), folder.clone()];
            args.extend(rest.iter().map(|arg| arg.to_string()));
            run(&args).map_err(|error| error.to_string())
        };
        assert_eq!(check(&["--seconds", "0.5"]), Ok(()));
        assert_eq!(check(&["orb-run-scripted", "--seconds", "0.1"]), Ok(()));
        assert_eq!(
            check(&["Scenes/orb-run-scripted", "--seconds", "0.1"]),
            Ok(())
        );
        assert!(check(&["Nowhere"]).unwrap_err().contains("Nowhere"));
        assert!(check(&["--seconds"]).is_err());
        assert!(check(&["--minutes"]).is_err());
        assert!(check(&["--seconds", "-1"]).is_err());
    }

    #[test]
    fn session_persists_world_and_recovers_from_errors() {
        let mut engine = engine().unwrap();
        let requests = concat!(
            "{\"id\":1,\"method\":\"call\",\"command\":\"world.spawn\",\"input\":{\"name\":\"ship\",\"velocity\":[60,0]}}\n",
            "not json\n",
            "{\"id\":2,\"method\":\"call\",\"command\":\"world.step\",\"input\":{\"steps\":3}}\n",
            "{\"id\":3,\"method\":\"call\",\"command\":\"world.get\",\"input\":{\"id\":1}}\n",
            "{\"id\":4,\"method\":\"inspect\"}\n"
        );
        let mut output = Vec::new();
        serve(&mut engine, Cursor::new(requests), &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let replies: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["result"]["id"], 1);
        assert!(replies[1]["error"].is_object());
        assert_eq!(replies[2]["result"]["tick"], 3);
        assert_eq!(replies[3]["result"]["position"], json!([3.0, 0.0]));
        assert_eq!(replies[4]["result"]["protocol_version"], 1);
    }
}

#[cfg(test)]
mod plugin_args_tests {
    use super::*;

    #[test]
    fn plugins_flag_is_removed_anywhere() {
        let args: Vec<String> = ["--plugins", "p", "call", "x", "{}"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (dir, rest) = split_plugins(&args).unwrap();
        assert_eq!(dir.unwrap(), std::path::PathBuf::from("p"));
        assert_eq!(rest, ["call", "x", "{}"]);
        assert!(split_plugins(&["--plugins".to_string()]).is_err());
        let (dir, rest) = split_plugins(&["inspect".to_string()]).unwrap();
        assert!(dir.is_none());
        assert_eq!(rest, ["inspect"]);
    }
}
