//! What a tick of the whole game costs while boxes fall into a tray, and
//! with objects that only stand there. Run by hand: `cargo test --release -p
//! axiom-project --test fall_cost -- --ignored --nocapture`
use axiom_project::{Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::json;
use std::time::Instant;

fn node(id: u32, translation: [f32; 3], rotation: [f32; 3]) -> Node {
    Node {
        id,
        name: format!("Box {id}"),
        parent: None,
        transform: Transform {
            translation,
            rotation,
            ..Default::default()
        },
        asset: Some("__axiom_builtin__/cube.json".into()),
    }
}

fn tray(count: u32) -> Project {
    let mut nodes = vec![node(1, [0.0, -0.5, 0.0], [0.0; 3])];
    let mut bodies = vec![json!({"node": 1, "half_extents": [12.0, 0.5, 12.0], "dynamic": false})];
    let walls = [(12.5, 0.0), (-12.5, 0.0), (0.0, 12.5), (0.0, -12.5)];
    for (at, (x, z)) in (2..).zip(walls) {
        nodes.push(node(at, [x, 29.0, z], [0.0; 3]));
        let half = if x == 0.0 {
            [13.0, 30.0, 0.5]
        } else {
            [0.5, 30.0, 13.0]
        };
        bodies.push(json!({"node": at, "half_extents": half, "dynamic": false}));
    }
    for at in 0..count {
        let (layer, place) = (at / 64, at % 64);
        let turn = |by: u32| (at.wrapping_mul(by) % 360) as f32;
        let id = at + 6;
        nodes.push(node(
            id,
            [
                ((place % 8) as f32 - 3.5) * 1.6,
                3.0 + layer as f32 * 1.6,
                ((place / 8) as f32 - 3.5) * 1.6,
            ],
            [turn(47), turn(131), turn(89)],
        ));
        bodies.push(json!({"node": id, "half_extents": [0.5, 0.5, 0.5], "dynamic": true}));
    }
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(&std::env::temp_dir(), &scene, None, None).unwrap();
    let bodies = bodies
        .into_iter()
        .map(|own| serde_json::from_value(own).unwrap());
    project.rules = Some(axiom_game::Rules::physics_only(bodies.collect()));
    project
}

fn still(count: u32) -> Project {
    let nodes = (1..=count)
        .map(|id| {
            node(
                id,
                [(id % 300) as f32 * 2.0, 0.0, (id / 300) as f32 * 2.0],
                [0.0; 3],
            )
        })
        .collect();
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    Project::from_scene(&std::env::temp_dir(), &scene, None, None).unwrap()
}

#[test]
#[ignore = "a measurement"]
fn falling_in_a_game() {
    let only = std::env::var("FALL").ok();
    for (name, count, make) in [
        ("boxes", 500, tray as fn(u32) -> Project),
        ("boxes", 1000, tray),
        ("boxes", 2000, tray),
        ("still", 10_000, still),
        ("still", 50_000, still),
        ("walk", 50_000, still),
    ] {
        let name = format!("{name}{count}");
        if only
            .as_ref()
            .is_some_and(|only| !only.split(',').any(|own| own == name))
        {
            continue;
        }
        let root = std::env::temp_dir();
        let mut project = make(count);
        // Some script that does nothing with them, as every game has; or one
        // that moves one of them.
        let code = match name.starts_with("walk") {
            true => "fn update(ctx) { ctx.x += 0.05; }",
            false => "fn update(ctx) { }",
        };
        std::fs::write(root.join("FallIdle.rhai"), code).unwrap();
        project.scripts.insert(
            1,
            vec![axiom_project::ScriptComponent::new("FallIdle.rhai")],
        );
        let playable = project.for_play(&root).unwrap();
        let input = ProjectSettings::default().compile_input().unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        // As in a window: places between two ticks are wanted.
        game.set_smooth(true);
        let mut spans = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let ticks = if count > 5000 { 20 } else { 60 };
            for _ in 0..ticks {
                game.advance(axiom_game::FIXED_DT).unwrap();
            }
            spans.push(start.elapsed().as_secs_f64() * 1000.0 / f64::from(ticks));
        }
        let all = spans.iter().sum::<f64>() / spans.len() as f64;
        let spans: Vec<String> = spans.iter().map(|span| format!("{span:.2}")).collect();
        println!("{name}: {all:.3} ms a tick ({})", spans.join(", "));
    }
}
