//! What a wave of prefab instances costs the tick they come in, and what a
//! prefab costs that a script only names. Run by hand: `cargo test --release
//! -p axiom-project --test wave_cost -- --ignored --nocapture`
use axiom_animation::model::{Channel, Interpolation, ModelClip, Property};
use axiom_project::{AnimatorSettings, AudioSourceSettings, Prefab, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use std::path::Path;
use std::time::Instant;

const CUBE: &str = "__axiom_builtin__/cube.json";
const MAP: u32 = 1550;
/// Objects of a walker.
const PARTS: u32 = 90;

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

fn project(root: &Path, nodes: Vec<Node>) -> Project {
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    Project::from_scene(root, &scene, None, None).unwrap()
}

fn solid(id: u32, half: [f32; 3]) -> axiom_game::BodySpec {
    serde_json::from_value(serde_json::json!({"node": id, "half_extents": half})).unwrap()
}

/// A walker with an Animator, a sound and 90 objects.
fn walker(root: &Path) {
    let clip = ModelClip {
        version: 1,
        name: "Run".into(),
        duration: 1.0,
        channels: vec![Channel {
            path: "Body".into(),
            property: Property::Translation,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 0.5, 1.0],
            values: vec![[0.0; 4], [0.0, 0.2, 0.0, 0.0], [0.0; 4]],
        }],
        ..Default::default()
    };
    std::fs::write(root.join("Run.aanim"), clip.to_json().unwrap()).unwrap();
    let sound = axiom_audio_wav();
    std::fs::write(root.join("Step.wav"), sound).unwrap();
    std::fs::write(
        root.join("Walk.rhai"),
        "fn update(ctx) { ctx.state.t = ctx.time; }",
    )
    .unwrap();
    // Bones in chains with things on them.
    let mut nodes = vec![
        node(1, "Walker".into(), None, [0.0; 3], None),
        node(2, "Body".into(), Some(1), [0.0, 0.5, 0.0], Some(CUBE)),
    ];
    nodes.extend((3..=PARTS).map(|id| {
        let parent = if id % 8 == 3 { 2 } else { id - 1 };
        let asset = (id % 10 == 0).then_some(CUBE);
        node(id, format!("B{id}"), Some(parent), [0.0, 0.1, 0.0], asset)
    }));
    let mut one = project(root, nodes);
    one.empty_nodes
        .extend((1..=PARTS).filter(|id| *id != 2 && id % 10 != 0));
    let animator = AnimatorSettings {
        clips: vec!["Run.aanim".into()],
        ..Default::default()
    };
    one.animators.components.insert(1, animator);
    let sound = AudioSourceSettings {
        clip: Some("Step.wav".into()),
        ..Default::default()
    };
    one.audio.components.insert(1, sound);
    one.navigation.agents.insert(1, Default::default());
    let one = one.stage_script(1, Some("Walk.rhai".into())).unwrap();
    let clip = one.export_objects(&[1]).unwrap();
    Prefab {
        version: 1,
        clip,
        high_key: 0,
    }
    .save(root, "Walker.aprefab")
    .unwrap();
}

/// A tenth of a second of silence.
fn axiom_audio_wav() -> Vec<u8> {
    let data = vec![0u8; 9600];
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for half in [1u16, 1] {
        wav.extend(half.to_le_bytes());
    }
    wav.extend(48000u32.to_le_bytes());
    wav.extend(96000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}

fn run(root: &Path, script: &str, ticks: usize) -> Vec<f64> {
    std::fs::write(root.join("Main.rhai"), script).unwrap();
    let mut nodes = vec![node(1, "Floor".into(), None, [0.0, -0.5, 0.0], None)];
    nodes.extend((2..=MAP).map(|id| {
        let at = [(id % 40) as f32 * 2.5 - 50.0, 0.5, (id / 40) as f32 * -2.5];
        node(id, format!("N{id}"), None, at, Some(CUBE))
    }));
    let mut map = project(root, nodes);
    let mut bodies = vec![solid(1, [80.0, 0.5, 110.0])];
    bodies.extend((2..=MAP).step_by(4).map(|id| solid(id, [0.5; 3])));
    map.rules = Some(axiom_game::Rules::physics_only(bodies));
    map.navigation.agents.insert(MAP, Default::default());
    let map = map.stage_script(1, Some("Main.rhai".into())).unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    let playable = map.for_play(root).unwrap();
    let mut game = playable.project.start_project_game(root, &input).unwrap();
    game.set_real_time(true);
    let mut times = Vec::new();
    for _ in 0..ticks {
        let begin = Instant::now();
        game.advance(axiom_game::FIXED_DT).unwrap();
        times.push(begin.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    times
}

fn middle(times: &[f64]) -> f64 {
    let mut times = times.to_vec();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

#[test]
#[ignore = "a measurement"]
fn waves() {
    let root = std::env::temp_dir().join(format!("axiom-waves-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    walker(&root);
    for (name, path) in [("named", "\"Walker\""), ("a surprise", "\"Wal\" + \"ker\"")] {
        let script = format!(
            "fn update(ctx) {{ if ctx.frame == 100 || ctx.frame == 200 {{ for at in 0..30 {{ ctx.instantiate({path}, vec3(at * 1.5 - 20, 0, 4)); }} }} }}"
        );
        let times = run(&root, &script, 300);
        let mut slowest: Vec<(f64, usize)> = times.iter().copied().zip(0..).skip(5).collect();
        slowest.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!(
            "30 walkers, {name}: slowest ticks {:.1?}, usual {:.2} ms",
            &slowest[..4],
            middle(&times)
        );
    }
    // 226 objects, of which none is ever made.
    let mut nodes = vec![node(1, "House".into(), None, [0.0; 3], None)];
    nodes.extend((2..=226).map(|id| {
        let at = [(id % 15) as f32, 1.0, (id / 15) as f32];
        node(id, format!("Part {id}"), Some(1), at, Some(CUBE))
    }));
    let mut house = project(&root, nodes);
    let bodies = (2..=226).step_by(2).map(|id| solid(id, [0.5; 3]));
    house.rules = Some(axiom_game::Rules::physics_only(bodies.collect()));
    let clip = house.export_objects(&[1]).unwrap();
    Prefab {
        version: 1,
        clip,
        high_key: 0,
    }
    .save(&root, "House.aprefab")
    .unwrap();
    for (name, body) in [
        ("nothing is named", ""),
        (
            "a prefab of 226 is",
            "if ctx.time > 1e6 { ctx.instantiate(\"House\", vec3(0, 0, 0)); }",
        ),
        ("nothing again", ""),
    ] {
        let times = run(&root, &format!("fn update(ctx) {{ {body} }}"), 400);
        println!("{name}: {:.3} ms a tick", middle(&times[200..]));
    }
    std::fs::remove_dir_all(&root).unwrap();
}
