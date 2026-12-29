//! The wiki (`wiki/`, published by .github/workflows/wiki.yml) tells the
//! truth: every script example runs in the engine, and the reference lists
//! everything scripts can use.
use axiom_game::runtime::GameRuntime;
use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
use axiom_project::{
    NavComponentKind, PhysicsKind, Project, ProjectSettings, UiComponentKind as Ui,
};
use axiom_scene::{Document, Node, Scene, Transform};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FLOOR: u32 = 1;
const PLAYER: u32 = 2;
const ENEMY: u32 = 3;
const DRIVER: u32 = 5;

fn wiki() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki")
}

/// (page name, text) of every page: the two languages lie in `ru` and
/// `en`, and page names are unique, as the site wants.
fn pages() -> Vec<(String, String)> {
    let mut pages = Vec::new();
    for folder in ["", "ru", "en"] {
        for entry in std::fs::read_dir(wiki().join(folder)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            let mut name = path.file_stem().unwrap().to_string_lossy().into_owned();
            if name.starts_with('_') {
                name = format!("{name}{folder}");
            }
            assert!(
                !pages.iter().any(|(known, _)| *known == name),
                "two pages are called {name}"
            );
            let text = std::fs::read_to_string(&path).unwrap();
            pages.push((name, text.replace("\r\n", "\n")));
        }
    }
    pages.sort();
    pages
}

struct Example {
    line: usize,
    /// From a first line `// Scripts/Coin.rhai`, else made up.
    path: String,
    source: String,
}

/// Pages whose ```rust blocks are Rust itself, not scripts.
const RUST_PAGES: [&str; 4] = [
    "Как-работает-движок",
    "Свой-плагин",
    "How-the-Engine-Works",
    "Your-Own-Plugin",
];

/// The scripts of a page (```rust: GitHub does not colour Rhai).
fn examples(page: &str, text: &str) -> Vec<Example> {
    let mut examples = Vec::new();
    if RUST_PAGES.contains(&page) {
        return examples;
    }
    let mut block: Option<(usize, String)> = None;
    for (index, line) in text.lines().enumerate() {
        match (&mut block, line.trim_end()) {
            (None, "```rust") => block = Some((index + 1, String::new())),
            (Some(_), "```") => {
                let (line, source) = block.take().unwrap();
                let named = source
                    .lines()
                    .next()
                    .and_then(|first| first.strip_prefix("// "))
                    .and_then(|first| first.split_whitespace().next())
                    .map(|name| name.trim_end_matches([':', ',']))
                    .filter(|name| name.ends_with(".rhai"))
                    .map(str::to_owned);
                // The code of a game module is Rust itself.
                if source.contains("#[no_mangle]") {
                    continue;
                }
                examples.push(Example {
                    path: named.unwrap_or_else(|| format!("Example{line}.rhai")),
                    line,
                    source,
                });
            }
            (Some((_, source)), line) => {
                source.push_str(line);
                source.push('\n');
            }
            _ => {}
        }
    }
    assert!(block.is_none(), "{page}: an open code block");
    examples
}

/// A floor, the object under test above it with the components its script
/// speaks to, an enemy it touches, and a driver calling its handlers.
fn project(root: &Path, source: &str) -> axiom_core::Result<Project> {
    let has = |names: &[&str]| {
        names
            .iter()
            .any(|name| source.contains(&format!("ctx.{name}")))
    };
    let camera = source.contains("ctx.look_at(target)");
    let car = has(&["motor_torque", "steer_angle"]);
    let node = |id: u32, name: &str, at: [f32; 3]| Node {
        id,
        name: name.into(),
        // The enemy's place is a wheel under a car.
        parent: (car && id == ENEMY).then_some(PLAYER),
        transform: Transform {
            translation: at,
            ..Transform::default()
        },
        asset: None,
    };
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![
            node(FLOOR, "Floor", [0.0; 3]),
            node(PLAYER, "Player", [0.0, 1.0, 0.0]),
            node(ENEMY, "Enemy", [0.7, 0.5, 0.0]),
            node(4, "Coin", [2.0, 5.0, 0.0]),
            node(DRIVER, "Driver", [3.0, 9.0, 0.0]),
        ],
    })?;
    let mut project = Project::from_scene(root, &scene, None, None)?;
    project.empty_nodes.extend(1..=5);
    if camera {
        let settings = axiom_project::CameraSettings::default();
        project.cameras.components.insert(PLAYER, settings);
    }
    let body = |node, half_extents, dynamic| BodySpec {
        node,
        half_extents,
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic,
        physics: Default::default(),
        collider: Default::default(),
    };
    let mut floor = body(FLOOR, [30.0, 0.5, 30.0], false);
    floor.collider.center = [0.0, -0.5, 0.0];
    project = project.stage_collider(FLOOR, Some(floor))?;
    if has(&[
        "simple_move",
        "is_grounded",
        "controller_velocity",
        "controller_snap",
    ]) {
        project.physics.set(
            PLAYER,
            PhysicsKind::CharacterController,
            Some(PhysicsKind::CharacterController.defaults()),
        )?;
    } else if has(&["destination", "remaining_distance", "has_path"]) {
        project = project.stage_navigation(PLAYER, NavComponentKind::NavMeshAgent, Some(None))?;
    } else if has(&["text", "value"]) {
        project = project.stage_ui(FLOOR, Ui::Canvas, Some(None))?;
        let kind = if has(&["value"]) {
            Ui::Slider
        } else {
            Ui::Text
        };
        project = project.stage_ui(PLAYER, kind, Some(None))?;
    } else if !camera {
        // A mesh collider stands still.
        let dynamic = !has(&["collider_mesh"]);
        project = project.stage_collider(PLAYER, Some(body(PLAYER, [0.4; 3], dynamic)))?;
        if car {
            project.physics.set(
                ENEMY,
                PhysicsKind::WheelCollider,
                Some(PhysicsKind::WheelCollider.defaults()),
            )?;
        }
    }
    if project.physics.is_empty() {
        project = project.stage_collider(ENEMY, Some(body(ENEMY, [0.4; 3], false)))?;
    }
    Ok(project)
}

/// Prefabs the examples create, each a small body.
fn prefabs(root: &Path) -> axiom_core::Result<()> {
    std::fs::create_dir_all(root.join("Prefabs")).unwrap();
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![Node {
            id: 1,
            name: "Bullet".into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        }],
    })?;
    let mut project = Project::from_scene(root, &scene, None, None)?;
    project.empty_nodes.insert(1);
    let bullet = BodySpec {
        node: 1,
        half_extents: [0.1; 3],
        shape: ColliderShape::Sphere,
        collision: CollisionFilter::default(),
        dynamic: true,
        physics: Default::default(),
        collider: Default::default(),
    };
    project
        .stage_collider(1, Some(bullet))?
        .export_prefab(1)?
        .save(root, "Prefabs/Bullet.aprefab")?;
    let brick = BodySpec {
        node: 1,
        half_extents: [0.25, 0.125, 0.25],
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic: true,
        physics: axiom_game::BodyPhysics {
            rotate: true,
            ..Default::default()
        },
        collider: Default::default(),
    };
    project
        .stage_collider(1, Some(brick))?
        .export_prefab(1)?
        .save(root, "Prefabs/Brick.aprefab")
}

/// Modules with the functions the examples call.
fn modules(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(root.join("Modules"))?;
    for (name, code) in [
        (
            "cells",
            r#"(func (export "open_sides") (param i32) (result i32) (i32.const 6))"#,
        ),
        (
            "terrain",
            r#"(func (export "generate") (param i32 i32) (result i32) (local.get 1))"#,
        ),
    ] {
        let module = wat::parse_str(format!("(module {code})")).unwrap();
        std::fs::write(root.join(format!("Modules/{name}.wasm")), module)?;
    }
    Ok(())
}

/// The fields a person would fill in the Inspector: a prefab and objects.
fn fill_fields(project: &mut Project, source: &str) -> axiom_core::Result<()> {
    use axiom_game::script_fields::FieldKind;
    let info = axiom_game::behaviors::script_info(source)?;
    let script = &mut project.scripts.get_mut(&PLAYER).unwrap()[0];
    for field in info.fields {
        let value = match (field.kind, field.asset.as_deref()) {
            (FieldKind::Object, _) => serde_json::json!({ "id": ENEMY }),
            (FieldKind::Asset, Some("prefab")) => "Prefabs/Bullet.aprefab".into(),
            _ => continue,
        };
        script.fields.insert(field.name, value);
    }
    Ok(())
}

/// The player is a model with a spine and a few clips where the example is
/// about that.
fn animate(root: &Path, project: &mut Project, source: &str) -> axiom_core::Result<()> {
    let led = source.contains("set_animation(");
    let reaches = source.contains("set_ik(");
    if !led
        && !reaches
        && !source.contains("set_animation_layer")
        && !source.contains("animation_speed")
    {
        return Ok(());
    }
    let spine = project.high_id + 1;
    let player = project.scene.nodes.iter().find(|node| node.id == PLAYER);
    let mut bone = player.unwrap().clone();
    (bone.id, bone.parent, bone.name, bone.asset) = (spine, Some(PLAYER), "Spine".into(), None);
    bone.transform = Default::default();
    project.scene.nodes.push(bone);
    project.empty_nodes.insert(spine);
    project.high_id = spine;
    // A body with a head and an arm of each side.
    let limbs = ["Arm", "ForeArm", "Hand"];
    let sides = ["Left", "Right"].map(|side| limbs.map(|limb| format!("{side}{limb}")));
    let chains = sides
        .into_iter()
        .map(Vec::from)
        .chain([vec!["Head".into()]]);
    for chain in chains.filter(|_| reaches) {
        let mut parent = spine;
        for (at, name) in chain.into_iter().enumerate() {
            let mut bone = project.scene.nodes.last().unwrap().clone();
            project.high_id += 1;
            let side = if name.starts_with("Left") { 0.3 } else { -0.3 };
            bone.transform.translation = [side, if at == 0 { 0.4 } else { 0.0 }, 0.0];
            (bone.id, bone.parent, bone.name) = (project.high_id, Some(parent), name);
            parent = bone.id;
            project.empty_nodes.insert(bone.id);
            project.scene.nodes.push(bone);
        }
    }
    let mut settings = axiom_project::AnimatorSettings::default();
    for name in ["Idle", "Run", "Reload", "Shoot"] {
        let clip = serde_json::json!({ "version": 1, "name": name, "duration": 1.0, "channels": [{
            "path": "Spine", "property": "translation", "times": [0.0, 1.0],
            "values": [[0.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]] }] });
        let file = format!("{name}.aanim");
        std::fs::write(root.join(&file), clip.to_string()).unwrap();
        settings.clips.push(file);
    }
    if led {
        let graph = serde_json::json!({"version": 1,
            "parameters": [{"name": "speed", "kind": "number"}, {"name": "attack", "kind": "trigger"}],
            "layers": [{"name": "Base", "states": [
                {"name": "Idle", "motion": {"clip": "Idle"}}, {"name": "Run", "motion": {"clip": "Run"}}],
                "transitions": [{"from": "Idle", "to": "Run", "seconds": 0.2,
                    "when": [{"parameter": "speed", "is": "greater", "value": 0.5}]}]}]});
        std::fs::write(root.join("Hero.acontroller"), graph.to_string()).unwrap();
        settings.controller = Some("Hero.acontroller".into());
    }
    project.animators.components.insert(PLAYER, settings);
    Ok(())
}

/// Calls every handler of the example once, with a value of its kind.
fn driver(source: &str) -> String {
    let event = "#{kind: \"click\", button: 0, x: 1.0, y: 2.0, dx: 1.0, dy: 0.0, scroll: 0.0, \
                 point: vec3(), distance: 1.0, other: 3, move_x: 0, move_y: 0}";
    let mut calls = String::new();
    for name in source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("fn on_"))
        .filter(|rest| rest.contains("(ctx"))
        .filter_map(|rest| rest.split('(').next())
    {
        let value = match name {
            // Object ids (the world calls these too).
            "enter" | "stay" | "exit" => "3",
            _ if name.starts_with("trigger_") || name.starts_with("collision_") => "3",
            "pointer_enter" | "pointer_exit" | "pointer_down" | "pointer_up" | "pointer_click"
            | "begin_drag" | "drag" | "end_drag" | "drop" | "scroll" | "select" | "deselect"
            | "submit" | "cancel" | "move" => event,
            "player_joined" | "player_left" => "#{index: 0, id: 2, device: \"keyboard\"}",
            "click" | "signal" => "\"play\"",
            "key_heard" => "()",
            "net_message" => "#{ peer: 1, data: floats([1, 2, 3]).to_bytes(), fast: true }",
            "net_disconnect" => "#{ peer: 1, reason: \"left\" }",
            _ => "1",
        };
        calls.push_str(&format!("ctx.send({PLAYER}, \"on_{name}\", {value});\n"));
    }
    format!("fn update(ctx) {{ if ctx.time > 0.5 && ctx.time < 0.53 {{ {calls} }} ctx }}\n")
}

/// The shaders on the pages compile with what the engine gives them.
#[test]
fn every_shader_example_compiles() {
    let wiki = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki");
    let mut found = 0;
    for language in ["ru", "en"] {
        for entry in std::fs::read_dir(wiki.join(language)).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            // Windows checks files out with ends of lines of its own.
            let text = text.replace("\r\n", "\n");
            for part in text.split("```wgsl\n").skip(1) {
                let source = part.split("```").next().unwrap();
                if let Err(error) = axiom_render::shader::CustomShader::new(source) {
                    panic!("{}: {error}", path.display());
                }
                found += 1;
            }
        }
    }
    assert!(found >= 2);
}

#[test]
fn every_script_example_runs() {
    let root = std::env::temp_dir().join(format!("axiom-wiki-{}", std::process::id()));
    let input = ProjectSettings::default().compile_input().unwrap();
    let mut count = 0;
    let mut failures = Vec::new();
    for (page, text) in pages() {
        let examples = examples(&page, &text);
        count += examples.len();
        // Examples of a page may use each other as libraries.
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for example in &examples {
            let file = root.join(&example.path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, &example.source).unwrap();
        }
        prefabs(&root).unwrap();
        modules(&root).unwrap();
        for example in examples {
            std::fs::write(root.join("Driver.rhai"), driver(&example.source)).unwrap();
            let run = || -> axiom_core::Result<()> {
                let mut project = project(&root, &example.source)?
                    .stage_script(PLAYER, Some(example.path.clone()))?
                    .stage_script(DRIVER, Some("Driver.rhai".into()))?;
                fill_fields(&mut project, &example.source)?;
                animate(&root, &mut project, &example.source)?;
                let playable = project.for_play(&root)?;
                let mut game = playable.project.start_project_game(&root, &input)?;
                // Examples of the network talk to nobody here.
                game.allow_network(axiom_game::NetworkAccess::Alone, "Test");
                for tick in 0..240 {
                    // Hold each key for a while.
                    let held = if (30..60).contains(&tick) { 1.0 } else { 0.0 };
                    for control in 0..input.slots.len() {
                        game.set_control(control as u16, held)?;
                    }
                    for key in ["E", "W", "Shift", "Space", "Escape"] {
                        game.set_key(key, held > 0.5);
                    }
                    let look = axiom_game::events::ViewCamera {
                        eye: [0.0, 3.0, 9.0],
                        target: [0.0; 3],
                        fov_degrees: 60.0,
                        up: [0.0, 1.0, 0.0],
                        orthographic: None,
                    };
                    game.set_pointer(axiom_game::events::PointerInput {
                        position: [400.0 + tick as f32, 300.0],
                        size: [800.0, 600.0],
                        inside: true,
                        buttons: [held > 0.5, false, false],
                        camera: Some(look),
                        ..Default::default()
                    });
                    game.advance(axiom_game::FIXED_DT)?;
                }
                game.shutdown()
            };
            if let Err(error) = run() {
                failures.push(format!("{page}.md:{}: {error}", example.line));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    assert!(count >= 30, "{count} examples");
}

/// Terrain that is dug, a road, a dungeon and a wall that breaks do what the
/// page says, all through the same means of scripts.
#[test]
fn the_mesh_examples_do_what_they_say() {
    use axiom_physics::queries::{raycast, Ray};
    let pages: BTreeMap<String, String> = pages().into_iter().collect();
    let input = ProjectSettings::default().compile_input().unwrap();
    let ray = |game: &GameRuntime, origin: [f32; 3], direction: [f32; 3]| {
        let ray: Ray = serde_json::from_value(serde_json::json!({
            "origin": origin, "direction": direction, "distance": 40.0,
            "filter": {"kind": "static"}
        }))
        .unwrap();
        raycast(game.game().world(), ray).unwrap()
    };
    let down = |game: &GameRuntime, x: f32, z: f32| {
        ray(game, [x, 20.0, z], [0.0, -1.0, 0.0]).map(|hit| hit.position[1] as f32)
    };
    for page in ["Примеры-мешей", "Mesh-Examples"] {
        let root = std::env::temp_dir().join(format!("axiom-meshes-{}-{page}", std::process::id()));
        prefabs(&root).unwrap();
        let sources = examples(page, &pages[page]);
        assert_eq!(sources.len(), 4);
        for example in &sources {
            std::fs::write(root.join(&example.path), &example.source).unwrap();
        }
        let helper = |code: &str| std::fs::write(root.join("Helper.rhai"), code).unwrap();
        // A ball at `ball` and a helper; the script stands where the scene
        // begins. In place of the ball there may be an agent.
        let play_with = |script: &str, ball: [f32; 3], agent: bool| {
            let node = |id: u32, name: &str, translation: [f32; 3]| Node {
                id,
                name: name.into(),
                parent: None,
                transform: Transform {
                    translation,
                    ..Transform::default()
                },
                asset: None,
            };
            let scene = Scene::new(Document {
                version: 1,
                nodes: vec![
                    node(1, "It", [0.0; 3]),
                    node(2, "Ball", ball),
                    node(3, "Helper", [0.0; 3]),
                ],
            });
            let mut project = Project::from_scene(&root, &scene.unwrap(), None, None).unwrap();
            project.empty_nodes.extend(1..=3);
            let sphere = BodySpec {
                node: 2,
                half_extents: [0.3; 3],
                shape: ColliderShape::Sphere,
                collision: CollisionFilter::default(),
                dynamic: true,
                physics: Default::default(),
                collider: Default::default(),
            };
            let mut project = project
                .stage_collider(2, Some(sphere))
                .and_then(|project| project.stage_script(1, Some(script.into())))
                .and_then(|project| project.stage_script(3, Some("Helper.rhai".into())))
                .unwrap();
            if script == "Wall.rhai" {
                let brick = "Prefabs/Brick.aprefab".into();
                project.scripts.get_mut(&1).unwrap()[0]
                    .fields
                    .insert("brick".into(), brick);
            }
            if agent {
                // The collider, then the Rigidbody.
                for _ in 0..2 {
                    project = project.stage_collider(2, None).unwrap();
                }
                let settings: axiom_game::navigation::NavMeshAgentSettings =
                    serde_json::from_value(serde_json::json!({"radius": 0.3, "speed": 8.0}))
                        .unwrap();
                project.navigation.agents.insert(2, settings);
            }
            let playable = project.for_play(&root).unwrap();
            playable.project.start_project_game(&root, &input).unwrap()
        };
        let play = |script: &str, ball: [f32; 3]| play_with(script, ball, false);
        let until = |game: &mut GameRuntime, what: &str, ready: &dyn Fn(&GameRuntime) -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !ready(game) {
                assert!(std::time::Instant::now() < end, "{page}: {what}");
                std::thread::sleep(std::time::Duration::from_millis(1));
                game.advance(axiom_game::FIXED_DT).unwrap();
            }
        };
        let place = |game: &GameRuntime, node: u32| game.game().node_world(node).unwrap().w_axis;

        // The ground is flat, then has a hole the ball falls into.
        helper("fn on_go(ctx, x) { ctx.find(\"It\").send(\"on_dig\", #{ point: vec3(10, 0, 10), radius: 4.0, depth: 2.0 }); }
                fn start(ctx) { ctx.after(1.0, \"on_go\", 1); }");
        let mut game = play("Digging.rhai", [10.2, 0.6, 10.0]);
        until(&mut game, "the ground", &|game| {
            down(game, 20.0, 20.0) == Some(0.0)
        });
        until(&mut game, "the hole", &|game| {
            down(game, 10.0, 10.0).is_some_and(|y| (y + 2.0).abs() < 0.01)
        });
        assert_eq!(down(&game, 20.0, 20.0), Some(0.0));
        until(&mut game, "the ball in the hole", &|game| {
            place(game, 2).y < -1.0
        });

        // An agent goes around a hole dug in its way, over ground there was
        // none of when the game began.
        helper("fn start(ctx) { ctx.after(0.5, \"dig\"); }
                fn dig(ctx) { ctx.find(\"It\").send(\"on_dig\", #{ point: vec3(16, 0, 16), radius: 5.0, depth: 9.0 }); ctx.after(0.5, \"all\"); }
                fn all(ctx) { ctx.build_nav_mesh(\"walk\"); }
                fn walk(ctx, done) { ctx.find(\"Ball\").go_to(vec3(16, 0, 28)); }");
        let mut game = play_with("Digging.rhai", [16.0, 0.0, 4.0], true);
        let mut aside = 0.0f32;
        let mut lowest = 0.0f32;
        for _ in 0..1200 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            game.advance(axiom_game::FIXED_DT).unwrap();
            let at = place(&game, 2);
            aside = aside.max((at.x - 16.0).abs());
            lowest = lowest.min(at.y);
        }
        let end = place(&game, 2);
        assert!((end.z - 28.0).abs() < 0.5, "{page}: across: {end}");
        assert!(aside > 3.0 && lowest > -1.5, "{page}: {aside} {lowest}");

        // The road goes through its points, with curbs beside it.
        helper("");
        let mut game = play("Road.rhai", [0.0, 9.0, 5.0]);
        until(&mut game, "the road", &|game| {
            down(game, 0.0, 5.0).is_some()
        });
        let near = |found: Option<f32>, y: f32| found.is_some_and(|found| (found - y).abs() < 0.12);
        assert!(
            near(down(&game, 0.0, 9.9), 0.0),
            "{:?}",
            down(&game, 0.0, 9.9)
        );
        assert!(
            near(down(&game, 6.0, 20.0), 1.0),
            "{:?}",
            down(&game, 6.0, 20.0)
        );
        assert!(near(down(&game, 16.0, 24.0), 2.0));
        let middle = down(&game, 0.0, 3.0).unwrap();
        let side = (10..30).filter_map(|x| down(&game, x as f32 * 0.1, 3.0));
        let curb = side.fold(f32::MIN, f32::max) - middle;
        assert!((curb - 0.15).abs() < 0.02, "the curb: {curb}");
        assert_eq!(down(&game, 10.0, 5.0), None);
        until(&mut game, "the ball on the road", &|game| {
            game.game().world().tick() > 120
        });
        assert!((place(&game, 2).y - 0.3).abs() < 0.2, "{}", place(&game, 2));

        // Every room of the dungeon is walled and can be walked to.
        let mut game = play("Dungeon.rhai", [0.0, 9.0, -20.0]);
        until(&mut game, "the dungeon", &|game| {
            (0..32).any(|at| down(game, at as f32 + 0.5, 16.5).is_some())
        });
        let open: Vec<bool> = (0..32 * 32)
            .map(|at| {
                let (x, z) = ((at % 32) as f32 + 0.5, (at / 32) as f32 + 0.5);
                down(&game, x, z) == Some(0.0)
            })
            .collect();
        let first = open.iter().position(|open| *open).unwrap();
        let mut seen = std::collections::BTreeSet::from([first]);
        let mut way = vec![first];
        while let Some(at) = way.pop() {
            for next in [at.wrapping_sub(1), at + 1, at.wrapping_sub(32), at + 32] {
                if open.get(next) == Some(&true) && seen.insert(next) {
                    way.push(next);
                }
            }
        }
        let count = open.iter().filter(|open| **open).count();
        assert!(count > 60, "{count}");
        assert_eq!(seen.len(), count, "all of it hangs together");
        for at in &seen {
            let from = [(at % 32) as f32 + 0.5, 1.0, (at / 32) as f32 + 0.5];
            for direction in [
                [1.0, 0.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ] {
                assert!(
                    ray(&game, from, direction).is_some(),
                    "a wall from {from:?}"
                );
            }
        }

        // An agent walks from the first room to each of the others.
        for seed in [7, 8, 9] {
            let code = std::fs::read_to_string(root.join("Dungeon.rhai")).unwrap();
            assert!(code.contains("seed: 7"));
            std::fs::write(
                root.join("Rooms.rhai"),
                code.replace("seed: 7", &format!("seed: {seed}")),
            )
            .unwrap();
            helper("fn start(ctx) { ctx.state.room = 0; ctx.after(0.5, \"next\"); }
                fn place(ctx) { let rooms = ctx.find(\"It\").component(\"Rooms\").rooms; let room = rooms[ctx.state.room]; vec3(room[0] + 0.5, 0, room[1] + 0.5) }
                fn next(ctx) { let agent = ctx.find(\"Ball\"); agent.position = ctx.invoke(\"place\"); }
                fn update(ctx) {
                    if ctx.state.room == 6 { return; }
                    let agent = ctx.find(\"Ball\");
                    if !agent.on_navmesh { return; }
                    let to = ctx.invoke(\"place\");
                    if distance(vec3(agent.x, 0, agent.z), to) < 0.5 { ctx.state.room += 1; ctx.save(\"rooms\", ctx.state.room); if ctx.state.room < 6 { agent.destination = ctx.invoke(\"place\"); } }
                }");
            let mut game = play_with("Rooms.rhai", [0.0, 0.0, -20.0], true);
            until(&mut game, &format!("the rooms of {seed}"), &|game| {
                let saves = game.game().take_changed_saves();
                saves.is_some_and(|saves| saves.get("rooms") == Some(&serde_json::json!(6)))
            });
        }

        // The ball knocks a hole into the wall, bricks fly out.
        helper("fn on_go(ctx, x) { let ball = ctx.find(\"Ball\"); ball.velocity = vec3(0, 1, 15); }
                fn start(ctx) { let ball = ctx.find(\"Ball\"); ball.gravity_scale = 0.0; ball.mass = 5.0; ctx.after(1.0, \"on_go\", 1); }");
        let mut game = play("Wall.rhai", [2.5, 0.4, -4.0]);
        let through = |game: &GameRuntime, x: f32| ray(game, [x, 1.1, -3.0], [0.0, 0.0, 1.0]);
        until(&mut game, "the wall", &|game| through(game, 2.4).is_some());
        let bodies = |game: &GameRuntime| {
            let bodies = game.game().world().components();
            let bodies = bodies.column::<axiom_physics::Body3d>(axiom_physics::BODY_COMPONENT);
            bodies
                .unwrap()
                .iter()
                .filter(|(_, body)| body.inverse_mass > 0.0)
                .count()
        };
        assert_eq!(bodies(&game), 1);
        until(&mut game, "a hole in the wall", &|game| {
            through(game, 2.4).is_none()
        });
        assert!(through(&game, 4.8).is_some(), "the rest stands");
        // Bricks that fall against the wall do not break more of it.
        for _ in 0..180 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        let out = bodies(&game) - 1;
        assert!((4..=16).contains(&out), "{page}: {out} bricks fell out");
        for (x, y) in [(4.8, 1.1), (0.1, 1.1), (1.1, 0.1), (2.4, 1.9)] {
            let stands = ray(&game, [x, y, -3.0], [0.0, 0.0, 1.0]).is_some();
            assert!(stands, "{page}: the wall at {x}, {y}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Waves of enemies, things of parts, a world of scenes and a level editor
/// do what the page says, all through the same means of scripts.
#[test]
fn the_object_examples_do_what_they_say() {
    use serde_json::{json, Value};
    let pages: BTreeMap<String, String> = pages().into_iter().collect();
    let input = ProjectSettings::default().compile_input().unwrap();
    for page in ["Примеры-объектов", "Object-Examples"] {
        let root =
            std::env::temp_dir().join(format!("axiom-objects-{}-{page}", std::process::id()));
        prefabs(&root).unwrap();
        let sources = examples(page, &pages[page]);
        assert_eq!(sources.len(), 4);
        for example in &sources {
            std::fs::write(root.join(&example.path), &example.source).unwrap();
        }
        let node = |id: u32, name: &str| Node {
            id,
            name: name.into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let project = |nodes: Vec<Node>| {
            let ids: Vec<u32> = nodes.iter().map(|node| node.id).collect();
            let scene = Scene::new(Document { version: 1, nodes }).unwrap();
            let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
            project.empty_nodes.extend(ids);
            project
        };
        // The script on "It" and a helper that tells what comes of it.
        let play = |script: &str, field: Option<(&str, Value)>, helper: &str, seconds: usize| {
            std::fs::write(root.join("Helper.rhai"), helper).unwrap();
            let mut project = project(vec![node(1, "It"), node(2, "Helper"), node(3, "Player")])
                .stage_script(1, Some(script.into()))
                .and_then(|project| project.stage_script(2, Some("Helper.rhai".into())))
                .unwrap();
            if let Some((name, value)) = field {
                let fields = &mut project.scripts.get_mut(&1).unwrap()[0].fields;
                fields.insert(name.into(), value);
            }
            let playable = project.for_play(&root).unwrap();
            let mut game = playable.project.start_project_game(&root, &input).unwrap();
            game.set_wait_for_background(true);
            let mut saves = BTreeMap::new();
            for _ in 0..seconds * 60 {
                game.advance(axiom_game::FIXED_DT)
                    .unwrap_or_else(|error| panic!("{page} {script}: {error}"));
                saves.extend(game.game().take_changed_saves().unwrap_or_default());
            }
            saves
        };

        let seen = play(
            "Waves.rhai",
            Some(("enemy", json!("Prefabs/Bullet.aprefab"))),
            r#"fn start(ctx) { ctx.state.most = 0; ctx.state.counts = []; }
            fn update(ctx) {
                let all = ctx.find_all("Bullet");
                if all.len() > 0 && ctx.state.most == 0 {
                    ctx.state.most = all.len();
                    ctx.state.counts.push(all.len());
                    ctx.save("counts", ctx.state.counts);
                    if ctx.find("Boss") != -1 { ctx.save("boss", ctx.find("Boss").light_intensity == 10.0); }
                    ctx.after(0.3, "kill");
                }
            }
            fn kill(ctx) {
                for id in ctx.find_all("Bullet") { id.destroy(); }
                if ctx.find("Boss") != -1 { ctx.find("Boss").destroy(); }
                ctx.after(0.1, "again");
            }
            fn again(ctx) { ctx.state.most = 0; }"#,
            9,
        );
        // The third has a boss among its eleven.
        assert_eq!(
            seen["counts"].as_array().unwrap()[..3],
            [5, 8, 10],
            "{page}"
        );
        assert_eq!(seen["boss"], true, "{page}");

        let seen = play(
            "Assembly.rhai",
            None,
            r#"fn start(ctx) {
                let it = ctx.find("It");
                it.send("on_build", [#{ part: "frame", at: vec3(0, 0, 0) }, #{ part: "wheel", at: vec3(1, 0, 1) },
                    #{ part: "wheel", at: vec3(-1, 0, 1) }, #{ part: "lamp", at: vec3(0, 0.4, 0) }]);
                ctx.after(0.2, "light");
                ctx.after(0.4, "twice");
                ctx.after(0.6, "look");
            }
            fn light(ctx) { ctx.find("It").send("on_light", false); }
            fn twice(ctx) { ctx.find("It").send("on_copy", vec3(30, 0, 0)); }
            fn look(ctx) {
                let all = ctx.find_all("Assembly");
                ctx.save("all", all.len());
                ctx.save("parts", all.map(|id| id.children.len()));
                ctx.save("mass", all.map(|id| id.mass));
                ctx.save("falls", all[0].y < -0.5 && all[1].y < -0.05);
                ctx.save("models", all[1].children.map(|id| id.model));
                let lamp = all[0].child("lamp");
                ctx.save("lamp", lamp.has_component("Light") && !lamp.component_enabled("Light"));
            }"#,
            1,
        );
        assert_eq!(seen["all"], 2, "{page}: {seen:?}");
        assert_eq!(seen["parts"], json!([4, 4]));
        assert_eq!(seen["mass"], json!([6.2, 6.2]));
        assert_eq!(
            seen["models"],
            json!(["Cube", "Cylinder", "Cylinder", "Sphere"])
        );
        assert_eq!(
            (&seen["falls"], &seen["lamp"]),
            (&json!(true), &json!(true))
        );

        std::fs::create_dir_all(root.join("Scenes")).unwrap();
        for x in -1..=6 {
            for z in -1..=1 {
                project(vec![node(1, "House")])
                    .save_new(
                        &root.join(format!("Scenes/World_{x}_{z}.ascene")),
                        &BTreeMap::new(),
                    )
                    .unwrap();
            }
        }
        let seen = play(
            "World.rhai",
            Some(("player", json!({"id": 3}))),
            r#"fn start(ctx) { ctx.state.most = 0; ctx.state.at = []; }
            fn update(ctx) {
                let player = ctx.find("Player");
                player.x = min(100.0, max(0.0, (ctx.time - 1.0) * 25.0));
                let houses = ctx.find_all("House");
                if houses.len() > ctx.state.most { ctx.state.most = houses.len(); ctx.save("most", houses.len()); }
                if ctx.frame == 50 { ctx.save("first", houses.len()); }
                if ctx.frame == 350 {
                    ctx.save("last", houses.len());
                    let low = 1000.0;
                    for id in houses { low = min(low, id.x); }
                    ctx.save("low", low);
                }
            }"#,
            6,
        );
        assert_eq!(seen["first"], 9, "{page}: {seen:?}");
        // Those just left behind stay for a while.
        assert_eq!((&seen["last"], &seen["low"]), (&json!(12), &json!(60.0)));
        assert!(seen["most"].as_i64().unwrap() <= 15, "{seen:?}");

        let seen = play(
            "Editor.rhai",
            None,
            r#"fn start(ctx) { ctx.after(0.1, "one"); ctx.after(0.3, "two"); ctx.after(0.5, "three"); ctx.after(0.7, "look"); }
            fn one(ctx) {
                let it = ctx.find("It");
                it.send("on_place", #{ model: "Cube", at: vec3(1.2, 0.1, 2.9) });
                it.send("on_place", #{ model: "Sphere", at: vec3(5, 0, 0) });
            }
            fn two(ctx) {
                let it = ctx.find("It");
                let cube = ctx.find("Cube");
                it.send("on_change", #{ id: cube, component: "Light", settings: #{ intensity: 6.0 } });
                it.send("on_change", #{ id: cube, component: "Box Collider", settings: #{ bounciness: 0.5 } });
                it.send("on_remove", ctx.find("Sphere"));
                ctx.after(0.1, "save");
            }
            fn save(ctx) { ctx.find("It").send("on_save", 0); }
            fn three(ctx) { let cube = ctx.find("Cube"); cube.x = 77.0; ctx.find("It").send("on_load", 0); }
            fn look(ctx) {
                let all = ctx.find_all_tag("placed");
                ctx.save("placed", all.len());
                ctx.save("at", [all[0].x, all[0].y, all[0].z]);
                ctx.save("light", all[0].light_intensity);
                ctx.save("bounce", all[0].component_settings("Box Collider").bounciness);
            }"#,
            1,
        );
        assert_eq!(seen["placed"], 1, "{page}: {seen:?}");
        assert_eq!(seen["at"], json!([1.0, 0.0, 3.0]));
        assert_eq!(
            (&seen["light"], &seen["bounce"]),
            (&json!(6.0), &json!(0.5))
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Every name a script can use is on the reference page of each language.
#[test]
fn the_reference_lists_everything_scripts_can_use() {
    use axiom_game::{CTX_KEYS, OBJECT_KEYS, REQUEST_KEYS};
    let pages: BTreeMap<String, String> = pages().into_iter().collect();
    let read = |name: &str| {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../axiom-game/src")
                .join(name),
        )
        .unwrap();
        text.split("#[cfg(test)]").next().unwrap().to_owned()
    };
    // Functions by the name they are registered under.
    let mut functions: Vec<String> = Vec::new();
    let sources = [
        "script_api.rs",
        "script_math.rs",
        "script_fields.rs",
        "script_mesh.rs",
        "script_modules.rs",
        "nav_build.rs",
        "script_growth.rs",
        "script_animation.rs",
        "script_ui.rs",
        "script_net.rs",
    ]
    .map(read);
    for text in &sources {
        for start in ["register_fn(", "method!(engine, cell, T, "] {
            for (index, found) in text.match_indices(start) {
                let rest = text[index + found.len()..].trim_start();
                let rest = rest.strip_prefix("engine,").unwrap_or(rest).trim_start();
                if let Some(name) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) {
                    if name.starts_with(|c: char| c.is_ascii_lowercase()) {
                        functions.push(name.to_owned());
                    }
                }
            }
        }
        // Tables of functions made alike: for (name, …) in [("find", …)].
        for table in text
            .split("for (")
            .skip(1)
            .chain(text.split("for key in [").skip(1))
        {
            let table = table.split(") {\n").next().unwrap_or_default();
            let table = table.split("] {").next().unwrap_or_default();
            if table.len() > 400 {
                continue;
            }
            functions.extend(
                table
                    .split('"')
                    .skip(1)
                    .step_by(2)
                    .filter(|name| {
                        name.len() > 1 && name.chars().all(|c| c == '_' || c.is_ascii_lowercase())
                    })
                    .map(str::to_owned),
            );
        }
    }
    functions.sort();
    functions.dedup();
    // Written by the language itself or kept for old scripts' sake.
    let own = ["to_string", "to_debug", "contains", "len", "triggers"];
    functions.retain(|name| !own.contains(&name.as_str()));
    assert!(functions.len() > 110, "{functions:?}");
    for (reference, fields) in [
        ("Справочник-ctx", "Поля-в-инспекторе"),
        ("ctx-Reference", "Inspector-Fields"),
    ] {
        let page = &pages[reference];
        let missing: Vec<_> = CTX_KEYS
            .iter()
            .chain(OBJECT_KEYS)
            .chain(REQUEST_KEYS)
            .filter(|name| !page.contains(&format!("`ctx.{name}`")))
            .collect();
        assert!(missing.is_empty(), "{reference}.md lacks {missing:?}");
        let told = [page.as_str(), &pages[fields]].concat();
        let missing: Vec<_> = functions
            .iter()
            .filter(|name| {
                ![
                    format!("{name}("),
                    format!("`{name}`"),
                    format!("`ctx.{name}`"),
                ]
                .iter()
                .any(|text| told.contains(text))
            })
            .collect();
        assert!(missing.is_empty(), "{reference}.md lacks {missing:?}");
    }
}

/// `[[Page]]` and `[[text|Page]]` lead somewhere, the sidebars have every
/// page, and each page leads to itself in the other language.
#[test]
fn links_lead_to_pages_in_both_languages() {
    let pages = pages();
    let targets = |text: &str| -> Vec<String> {
        text.split("[[")
            .skip(1)
            .map(|part| {
                let target = part.split("]]").next().unwrap();
                target.rsplit('|').next().unwrap().replace(' ', "-")
            })
            .collect()
    };
    let russian = |name: &str| name.chars().any(|c| ('А'..='я').contains(&c)) || name == "Home";
    let find = |name: &str| pages.iter().find(|(known, _)| known == name);
    let mut linked: BTreeMap<bool, Vec<String>> = BTreeMap::new();
    for (page, text) in &pages {
        for target in targets(text) {
            assert!(find(&target).is_some(), "{page}.md links to {target:?}");
            match page.as_str() {
                "_Sidebarru" | "Компоненты" => {
                    linked.entry(true).or_default().push(target)
                }
                "_Sidebaren" | "Components" => linked.entry(false).or_default().push(target),
                _ => {}
            }
        }
        if page.starts_with('_') {
            continue;
        }
        // The first line switches the language, there and back.
        let head = text
            .lines()
            .find(|line| !line.starts_with("<!--"))
            .unwrap_or_default();
        let other = targets(head).first().cloned().unwrap_or_default();
        assert!(
            head.contains("Русский") && head.contains("English") && !other.is_empty(),
            "{page}.md does not start with the language switch"
        );
        assert_ne!(russian(page), russian(&other), "{page}.md: {other}");
        let back = &find(&other).unwrap().1;
        assert!(
            targets(back.lines().find(|line| !line.starts_with("<!--")).unwrap()).contains(page),
            "{other}.md does not lead back to {page}"
        );
    }
    for (page, _) in pages.iter().filter(|(page, _)| !page.starts_with('_')) {
        assert!(
            linked[&russian(page)].contains(page),
            "no sidebar has {page}"
        );
    }
    let count = |of: bool| {
        pages
            .iter()
            .filter(|(page, _)| !page.starts_with('_') && russian(page) == of)
            .count()
    };
    assert_eq!(
        count(true),
        count(false),
        "the same pages in both languages"
    );
}

/// README, the notes for contributors and docs/ name files that exist.
#[test]
fn documents_lead_to_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("README.md"), root.join("AGENTS.md")];
    for entry in std::fs::read_dir(root.join("docs")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() > 5);
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for part in text.split("](").skip(1) {
            let target = part.split(')').next().unwrap();
            let target = target.split('#').next().unwrap();
            if target.is_empty() || target.contains("://") {
                continue;
            }
            assert!(
                file.parent().unwrap().join(target).exists(),
                "{} leads to {target}",
                file.display()
            );
        }
    }
    // The wiki pages README leads to.
    let known: Vec<String> = pages().into_iter().map(|(name, _)| name).collect();
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    for part in readme.split("axiom/wiki/").skip(1) {
        let page = part.split(')').next().unwrap();
        assert!(known.iter().any(|name| name == page), "README: {page}");
    }
}
