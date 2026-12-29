//! What fighters with skeletons cost: ten of 95 objects each, with one
//! skinned mesh of 6000 vertices, in a scene of 1550 objects. Run by hand:
//! `cargo test --release -p axiom-project --test fighters_cost -- --ignored
//! --nocapture`. With `AXIOM_KEEP_GAME=<folder>` the last scene is left there
//! for a built player.
use axiom_animation::model::{Channel, Influence, Interpolation, ModelClip, ModelSkin, Property};
use axiom_project::{AnimatorSettings, Prefab, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

const FIGHTERS: u32 = 10;
const BONES: u32 = 64;
const PARTS: u32 = 95;
const SCENE: u32 = 1550;

/// Walks, aims a hand, looks for others.
const FIGHTER: &str = r#"
fn update(ctx) {
    if ctx.globals.run ?? true { ctx.play_animation("Run", 0.2); }
    ctx.move = vec3(sin(ctx.time) * 0.02, 0.0, 0.0);
    ctx.yaw = sin(ctx.time) * 40.0;
    let hand = ctx.child("B8/B9/B10");
    if hand != -1 { ctx.state.hand = hand.position; }
    let hit = ctx.raycast(ctx.position + vec3(0, 1.5, 0), ctx.forward, 30.0);
    ctx.state.sees = hit != ();
}"#;

fn node(id: u32, name: String, parent: Option<u32>, at: [f32; 3], asset: Option<&str>) -> Node {
    Node {
        id,
        name,
        parent,
        transform: Transform {
            translation: at,
            ..Default::default()
        },
        asset: asset.map(Into::into),
    }
}

/// Bones in chains of eight, a mesh and things in the hands.
fn fighter(first: u32, at: [f32; 3]) -> Vec<Node> {
    let mut nodes = vec![node(first, format!("Fighter {first}"), None, at, None)];
    for bone in 0..BONES {
        let parent = if bone % 8 == 0 { first } else { first + bone };
        let place = match bone % 8 {
            0 => [(bone / 8) as f32 * 0.2 - 0.7, 0.0, 0.0],
            _ => [0.0, 0.25, 0.0],
        };
        nodes.push(node(
            first + 1 + bone,
            format!("B{bone}"),
            Some(parent),
            place,
            None,
        ));
    }
    nodes.push(node(
        first + 1 + BONES,
        "Body".into(),
        Some(first),
        [0.0; 3],
        Some("Body.json"),
    ));
    for part in BONES + 2..PARTS {
        let hand = first + 8 * (1 + part % 8);
        nodes.push(node(
            first + part,
            format!("P{part}"),
            Some(hand),
            [0.0, 0.1, 0.0],
            None,
        ));
    }
    nodes
}

fn path(bone: u32) -> String {
    let names = (bone / 8 * 8..=bone).map(|bone| format!("B{bone}"));
    names.collect::<Vec<_>>().join("/")
}

fn files(root: &Path) {
    std::fs::create_dir_all(root.join("Prefabs")).unwrap();
    // Columns of rings around the chains.
    let (mut text, mut influences) = (String::new(), Vec::new());
    let mut faces = String::new();
    let mut count = 0;
    for column in 0..8u32 {
        let x = column as f32 * 0.2 - 0.7;
        for ring in 0..75u32 {
            for step in 0..10u32 {
                let angle = step as f32 / 10.0 * std::f32::consts::TAU;
                let (sin, cos) = angle.sin_cos();
                let y = ring as f32 / 75.0 * 2.0;
                writeln!(text, "v {} {y} {}", x + cos * 0.08, sin * 0.08).unwrap();
                writeln!(text, "vt {} {}\nvn {cos} 0 {sin}", step as f32 / 10.0, y).unwrap();
                let at = y / 0.25;
                let low = (at as u32).min(7);
                let high = (low + 1).min(7);
                let share = (at - low as f32).clamp(0.0, 1.0);
                influences.push(Influence {
                    joints: [(column * 8 + low) as u16, (column * 8 + high) as u16, 0, 0],
                    weights: [1.0 - share, share, 0.0, 0.0],
                });
                if ring > 0 {
                    let a = count + step + 1;
                    let b = count + (step + 1) % 10 + 1;
                    let (c, d) = (a - 10, b - 10);
                    for [a, b, c] in [[a, c, b], [b, c, d]] {
                        writeln!(faces, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").unwrap();
                    }
                }
            }
            count += 10;
        }
    }
    std::fs::write(root.join("Body.obj"), text + faces.as_str()).unwrap();
    std::fs::write(root.join("white.ppm"), b"P6 1 1 255 \xff\xc0\x80").unwrap();
    std::fs::write(
        root.join("Body.json"),
        r#"{"mesh":"Body.obj","texture":"white.ppm","tint":[1,1,1,1],"skin":"Body.askin"}"#,
    )
    .unwrap();
    let skin = ModelSkin {
        version: 1,
        joints: (0..BONES).map(path).collect(),
        inverse_binds: (0..BONES)
            .map(|bone| {
                let x = (bone / 8) as f32 * 0.2 - 0.7;
                let y = (bone % 8) as f32 * 0.25;
                glam::Mat4::from_translation(glam::Vec3::new(-x, -y, 0.0)).to_cols_array()
            })
            .collect(),
        influences,
    };
    std::fs::write(root.join("Body.askin"), serde_json::to_vec(&skin).unwrap()).unwrap();
    let turn = |angle: f32| glam::Quat::from_rotation_z(angle).to_array();
    let clip = ModelClip {
        version: 1,
        name: "Run".into(),
        duration: 1.0,
        channels: (0..BONES)
            .map(|bone| Channel {
                path: path(bone),
                property: Property::Rotation,
                interpolation: Interpolation::Linear,
                times: (0..=30).map(|key| key as f32 / 30.0).collect(),
                values: (0..=30)
                    .map(|key| turn((key as f32 / 30.0 * std::f32::consts::TAU).sin() * 0.1))
                    .collect(),
            })
            .collect(),
        skeleton: Vec::new(),
        avatar: None,
        ..Default::default()
    };
    std::fs::write(root.join("Run.aanim"), clip.to_json().unwrap()).unwrap();
}

fn project(root: &Path, fighters: u32, script: &str, full: bool) -> Project {
    std::fs::write(root.join("Main.rhai"), script).unwrap();
    let mut nodes = Vec::new();
    for at in 0..fighters {
        let place = [at as f32 * 2.0 - 9.0, 0.0, -6.0];
        nodes.extend(fighter(at * PARTS + 1, place));
    }
    for id in nodes.len() as u32 + 1..=SCENE {
        let at = [(id % 40) as f32 * 2.0 - 40.0, -1.0, (id / 40) as f32 * -2.0];
        nodes.push(node(
            id,
            format!("N{id}"),
            None,
            at,
            Some("__axiom_builtin__/cube.json"),
        ));
    }
    nodes.push(node(SCENE + 1, "Eye".into(), None, [0.0, 1.0, 5.0], None));
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    let eye = axiom_project::CameraSettings::default();
    project.cameras.components.insert(SCENE + 1, eye);
    project.cameras.main = Some(SCENE + 1);
    for at in 0..fighters {
        let settings = AnimatorSettings {
            clips: vec!["Run.aanim".into()],
            play_on_start: false,
            ..Default::default()
        };
        project
            .animators
            .components
            .insert(at * PARTS + 1, settings);
    }
    // Every other thing of the map is solid; fighters have parts to be hit
    // and walk with a Character Controller.
    let body = |id: u32, half: f32| -> axiom_game::BodySpec {
        let half = [half; 3];
        serde_json::from_value(serde_json::json!({"node": id, "half_extents": half})).unwrap()
    };
    let mut bodies: Vec<_> = (fighters * PARTS + 1..=SCENE)
        .step_by(2)
        .map(|id| body(id, 0.5))
        .collect();
    for at in (0..fighters).filter(|_| full) {
        let first = at * PARTS + 1;
        bodies.extend((0..8).map(|part| {
            let mut zone = body(first + 4 + part * 8, 0.08);
            zone.physics.trigger = true;
            zone
        }));
        let walker = axiom_game::physics::CharacterControllerSettings::default();
        let walkers = &mut project.physics.character_controllers;
        walkers.insert(first, walker);
    }
    project.rules = Some(axiom_game::Rules::physics_only(bodies));
    let mut project = project
        .stage_script(SCENE, Some("Main.rhai".into()))
        .unwrap();
    if full {
        std::fs::write(root.join("Fighter.rhai"), FIGHTER).unwrap();
        for at in 0..fighters {
            project = project
                .stage_script(at * PARTS + 1, Some("Fighter.rhai".into()))
                .unwrap();
        }
    }
    project
}

#[test]
#[ignore = "a measurement"]
fn fighters_cost() {
    let keep = std::env::var_os("AXIOM_KEEP_GAME").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("axiom-fighters-{}", std::process::id()))
    });
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    files(&root);
    let alone = project(&root, 1, "", true);
    for at in 0..5 {
        let clip = alone.export_objects(&[1]).unwrap();
        let prefab = Prefab {
            version: 1,
            clip,
            high_key: 0,
        };
        prefab
            .save(&root, &format!("Prefabs/Bot{at}.aprefab"))
            .unwrap();
    }
    let input = ProjectSettings::default().compile_input().unwrap();
    let unused = |count: u32| {
        (0..count).fold(
            String::from("fn update(ctx) {}\nfn never(ctx) {\n"),
            |text, at| {
                text + format!("ctx.instantiate(\"Prefabs/Bot{at}\", vec3(0, 0, 0));\n").as_str()
            },
        ) + "}"
    };
    let all = "fn start(ctx) { for at in 0..10 { (at * 95 + 1).play_animation(\"Run\"); } }";
    let ticks = if std::env::var_os("AXIOM_ONLY").is_some() {
        5000
    } else {
        400
    };
    let nothing = "fn update(ctx) {}".to_owned();
    let still = "fn start(ctx) { ctx.globals.run = false; }".to_owned();
    for (name, fighters, script, full) in [
        ("nobody", 0, nothing.clone(), false),
        ("one prefab in stock", 0, unused(1), false),
        ("five prefabs in stock", 0, unused(5), false),
        ("ten that stand", FIGHTERS, nothing.clone(), false),
        ("ten that run", FIGHTERS, all.to_owned(), false),
        ("ten that walk stiffly and fight", FIGHTERS, still, true),
        ("ten that run and fight", FIGHTERS, nothing, true),
    ] {
        // One of them alone, for a profile.
        if std::env::var("AXIOM_ONLY").is_ok_and(|only| only != name) {
            continue;
        }
        let project = project(&root, fighters, &script, full);
        let playable = project.for_play(&root).unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        game.set_smooth(true);
        let mut times = Vec::new();
        for _ in 0..ticks {
            let begin = Instant::now();
            game.advance(1.0 / 60.0).unwrap();
            times.push(begin.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{name}: {:.2} ms a tick, 99% {:.2} ms, {} objects",
            times[ticks / 2],
            times[ticks * 99 / 100],
            game.game().stage_size()
        );
        if keep.is_some() {
            project
                .save(
                    &folder.join("project.ascene"),
                    &project.validate_assets(&root).unwrap(),
                )
                .unwrap();
        }
    }
    if keep.is_none() {
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

/// A crowd far larger than what was prepared is there within one tick, and
/// what it is made of is read once.
#[test]
fn a_crowd_is_created_at_once() {
    let folder = std::env::temp_dir().join(format!("axiom-many-{}", std::process::id()));
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    files(&root);
    let clip = project(&root, 1, "", true).export_objects(&[1]).unwrap();
    Prefab {
        version: 1,
        clip,
        high_key: 0,
    }
    .save(&root, "Prefabs/Bot.aprefab")
    .unwrap();
    let script = "fn update(ctx) { if ctx.frame == 2 {
        for at in 0..40 { ctx.instantiate(\"Prefabs/Bot\", vec3(at * 2, 0, 0)); } } }";
    let input = ProjectSettings::default().compile_input().unwrap();
    let playable = project(&root, 0, script, true).for_play(&root).unwrap();
    let mut runtime = playable.project.start_project_game(&root, &input).unwrap();
    let read = |path: &str| {
        let mut store = axiom_assets::AssetStore::default();
        let id = store.load(&root, Path::new(path)).unwrap();
        store.get(id).unwrap()
    };
    // The game has the model: nobody reads it again.
    assert!(std::sync::Arc::ptr_eq(
        &read("Body.json"),
        &read("Body.json")
    ));
    let count = |runtime: &axiom_game::runtime::GameRuntime| {
        runtime
            .game()
            .render_objects()
            .filter(|it| it.asset == Some("Body.json"))
            .count()
    };
    assert_eq!(count(&runtime), 0);
    for _ in 0..3 {
        runtime.advance(axiom_game::FIXED_DT).unwrap();
    }
    assert_eq!(count(&runtime), 40);
    runtime.shutdown().unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A script gives an Animator a clip of the project while the game runs, and
/// plays it on some of the bones once it is read.
#[test]
fn clips_are_added_while_the_game_runs() {
    let folder = std::env::temp_dir().join(format!("axiom-added-{}", std::process::id()));
    let root = folder.join("assets");
    std::fs::create_dir_all(root.join("Weapons")).unwrap();
    files(&root);
    let run = std::fs::read_to_string(root.join("Run.aanim")).unwrap();
    std::fs::write(
        root.join("Weapons/Reload.aanim"),
        run.replace("\"Run\"", "\"Reload\""),
    )
    .unwrap();
    std::fs::write(root.join("Weapons/Broken.aanim"), "{").unwrap();
    let script = r#"fn update(ctx) {
        let bot = 1;
        if ctx.frame == 1 {
            bot.play_animation("Run");
            ctx.state.first = bot.add_animation("Weapons/Reload");
            bot.add_animation("Weapons/Broken");
            bot.set_animation_layer("Upper", #{ bones: ["B8"], weight: 0.5 });
            ctx.state.waits = bot.play_animation("Reload", 0.0, #{ layer: "Upper", speed: 2.0, looping: true });
            bot.animation_speed = 0.5;
        }
        if ctx.frame == 40 {
            ctx.state.there = bot.add_animation("Weapons/Reload.aanim");
            let upper = bot.animation_layer("Upper");
            ctx.state.seen = `${upper.clip} ${upper.playing} ${upper.weight} ${bot.animation_speed} ${bot.animation_layer("Legs")}`;
            ctx.state.moved = upper.time > 0.0;
            ctx.state.wrong = "";
            for what in 0..5 {
                try {
                    switch what {
                        0 => bot.play_animation("Run", 0.1, #{ layer: "Legs" }),
                        1 => bot.play_animation("Run", 0.1, #{ colour: 1 }),
                        2 => bot.set_animation_layer("Upper", #{ bones: ["Tail"] }),
                        3 => bot.set_animation_layer("Upper", #{ weight: 2 }),
                        4 => ctx.add_animation("Weapons/Reload"),
                    }
                    ctx.state.wrong += "taken ";
                } catch (error) { ctx.state.wrong += error + "; "; }
            }
            bot.stop_animation("Upper", 0.1);
        }
        if ctx.frame == 60 {
            print(`first ${ctx.state.first} waits ${ctx.state.waits} there ${ctx.state.there} moved ${ctx.state.moved}`);
            print(`seen ${ctx.state.seen}`);
            print(ctx.state.wrong);
            print(`left ${bot.animation_layer("Upper").clip == ()}`);
        }
    }"#;
    let project = project(&root, 1, script, true);
    let files = project.resource_files(&root).unwrap();
    assert!(
        files.contains("Weapons/Reload.aanim") && files.contains("Body.askin"),
        "{files:?}"
    );
    let input = ProjectSettings::default().compile_input().unwrap();
    let mut runtime = project.start_project_game(&root, &input).unwrap();
    let mut told = Vec::new();
    for _ in 0..70 {
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        told.extend(runtime.game().drain_script_logs());
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let told: Vec<String> = told.into_iter().map(|line| line.text).collect();
    let told = told.join("\n");
    for part in [
        "Weapons/Broken",
        "first false waits false there true moved true",
        "seen Reload true 0.5 0.5",
        "no layer Legs",
        "colour",
        "Tail",
        "0..1",
        "no Animator",
        "left true",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert!(!told.contains("taken"), "{told}");
    // Asked for before it was there: that is no mistake of the name.
    let waits =
        "has no clip Reload yet, Weapons/Broken.aanim, Weapons/Reload.aanim is still being read";
    assert_eq!(told.matches(waits).count(), 1, "{told}");
    assert!(!told.contains("has no clip Reload;"), "{told}");
    runtime.shutdown().unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

/// One that is switched off and on again, like after a death, has the layers
/// a script made for it.
#[test]
fn layers_outlive_being_switched_off() {
    let folder = std::env::temp_dir().join(format!("axiom-revived-{}", std::process::id()));
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    files(&root);
    let script = r#"fn update(ctx) {
        let bot = 1;
        if ctx.frame == 1 {
            bot.set_animation_layer("Upper", #{ bones: ["B8"], weight: 0.5 });
            bot.play_animation("Run", 0.0, #{ layer: "Upper", looping: true });
        }
        if ctx.frame == 5 { bot.active = false; }
        if ctx.frame == 10 {
            bot.active = true;
            let upper = bot.animation_layer("Upper");
            let plays = bot.play_animation("Run", 0.0, #{ layer: "Upper" });
            print(`${upper.weight} ${upper.clip == ()} ${plays} ${bot.animation_layer("Upper").clip}`);
        }
    }"#;
    let input = ProjectSettings::default().compile_input().unwrap();
    let project = project(&root, 1, script, true);
    let mut runtime = project.start_project_game(&root, &input).unwrap();
    for _ in 0..12 {
        runtime.advance(axiom_game::FIXED_DT).unwrap();
    }
    let told: Vec<String> = runtime
        .game()
        .drain_script_logs()
        .into_iter()
        .map(|line| line.text)
        .collect();
    assert_eq!(told, ["0.5 true true Run"]);
    runtime.shutdown().unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Many fighters created in one tick, also in the very first one.
#[test]
#[ignore = "a measurement"]
fn many_fighters_at_once() {
    let folder = std::env::temp_dir().join(format!("axiom-crowd-{}", std::process::id()));
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    files(&root);
    let clip = project(&root, 1, "", true).export_objects(&[1]).unwrap();
    Prefab {
        version: 1,
        clip,
        high_key: 0,
    }
    .save(&root, "Prefabs/Bot.aprefab")
    .unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    for frame in [1, 60] {
        for count in [1, 5, 10, 30] {
            let script = format!(
                "fn update(ctx) {{ if ctx.frame == {frame} {{
                    for at in 0..{count} {{ ctx.instantiate(\"Prefabs/Bot\", vec3(at * 2, 0, 0)); }} }} }}"
            );
            let began = Instant::now();
            let playable = project(&root, 0, &script, true).for_play(&root).unwrap();
            let mut runtime = playable.project.start_project_game(&root, &input).unwrap();
            let loaded = began.elapsed().as_secs_f64() * 1e3;
            runtime.set_real_time(true);
            let ticks: Vec<f64> = (0..120)
                .map(|_| {
                    let began = Instant::now();
                    runtime.advance(axiom_game::FIXED_DT).unwrap();
                    began.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            let mut slow: Vec<(usize, f64)> = ticks.into_iter().enumerate().collect();
            slow.sort_by(|a, b| b.1.total_cmp(&a.1));
            eprintln!(
                "frame {frame}, {count:2} fighters: loaded {loaded:.0} ms, slowest ticks {:.1?}",
                &slow[..4]
            );
            runtime.shutdown().unwrap();
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}
