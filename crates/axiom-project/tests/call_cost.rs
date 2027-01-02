//! What calls of the engine cost a script. A measurement: `cargo test
//! --release -p axiom-project --test call_cost -- --ignored --nocapture`.
use axiom_project::Project;
use axiom_scene::{Document, Node, Scene, Transform};
use std::time::Instant;

const TIMES: u32 = 1000;

/// A thousand boxes, and as many things without a collider.
fn field() -> Project {
    let nodes = (1..=2000).map(|id| {
        let (x, z) = ((id % 40) as f32 * 3.0, (id % 1000 / 40) as f32 * 3.0);
        Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform {
                translation: [x, if id > 1000 { 50.0 } else { 0.0 }, z],
                ..Transform::default()
            },
            asset: None,
        }
    });
    let nodes = nodes.collect();
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(&std::env::temp_dir(), &scene, None, None).unwrap();
    let bodies = (1..=1000).map(|id| {
        let body =
            serde_json::json!({"node": id, "half_extents": [0.5, 0.5, 0.5], "dynamic": false});
        serde_json::from_value(body).unwrap()
    });
    project.rules = Some(axiom_game::Rules::physics_only(bodies.collect()));
    project
}

/// Milliseconds a tick with a script on some objects.
fn tick(name: &str, code: &str, on: impl Iterator<Item = u32>) -> f64 {
    let root = std::env::temp_dir();
    let file = format!(
        "Cost{}.rhai",
        name.replace(|c: char| !c.is_alphanumeric(), "")
    );
    std::fs::write(root.join(&file), code).unwrap();
    let mut project = field();
    for id in on {
        let script = axiom_project::ScriptComponent::new(&file);
        project.scripts.insert(id, vec![script]);
    }
    let playable = project.for_play(&root).unwrap();
    let input = axiom_project::ProjectSettings::default()
        .compile_input()
        .unwrap();
    let mut game = playable.project.start_project_game(&root, &input).unwrap();
    let mut best = f64::INFINITY;
    for _ in 0..12 {
        let start = Instant::now();
        for _ in 0..5 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        best = best.min(start.elapsed().as_secs_f64() * 200.0);
    }
    best
}

#[test]
#[ignore = "a measurement"]
fn calls() {
    let only = std::env::var("FALL").ok();
    let wanted = |name: &str| {
        only.as_ref()
            .is_none_or(|only| only.split(',').any(|own| own == name))
    };
    let loops = |body: &str| {
        format!("fn start(ctx) {{ ctx.state.ids = []; for i in 0..{TIMES} {{ ctx.state.ids.push(1001 + i); }} }}\nfn update(ctx) {{ let from = vec3(-5.0, 0.2, 31.0); let way = vec3(1.0, 0.0, 0.03); let ids = ctx.state.ids; let t = ctx.time; for i in 0..{TIMES} {{ {body} }} }}")
    };
    let empty = tick("empty", &loops(""), 1..2);
    for (name, body) in [
        ("ray", "ctx.raycast(from, way, 200.0);"),
        ("miss", "ctx.raycast(vec3(0.0, 20.0, 0.0), way, 200.0);"),
        ("read", "ids[i].y;"),
        ("write", "ids[i].y = t;"),
        ("place", "ids[i].position = vec3(t, 1.0, 2.0);"),
        ("own", "ctx.y = t + i;"),
        ("index", "ids[i];"),
    ] {
        if wanted(name) {
            let all = tick(name, &loops(body), 1..2);
            println!(
                "{name}: {:.3} us a call",
                (all - empty) * 1000.0 / f64::from(TIMES)
            );
        }
    }
    let many = |body: &str| {
        format!("fn start(ctx) {{ ctx.state.ids = []; ctx.state.from = floats({TIMES} * 3); ctx.state.ways = floats({TIMES} * 3); for i in 0..{TIMES} {{ ctx.state.ids.push(1001 + i); ctx.state.from[i * 3] = -5.0; ctx.state.from[i * 3 + 1] = 0.2; ctx.state.from[i * 3 + 2] = 31.0 + i * 0.01; ctx.state.ways[i * 3] = 1.0; ctx.state.ways[i * 3 + 2] = 0.03; }} }}\nfn update(ctx) {{ let ids = ctx.state.ids; ctx.state.from[1] = ctx.time % 1.0; {body} }}")
    };
    let empty = tick("empty", &many(""), 1..2);
    for (name, body) in [
        (
            "rays",
            "ctx.raycast_many(ctx.state.from, ctx.state.ways, 200.0);",
        ),
        ("places", "ctx.set_positions(ids, ctx.state.from);"),
        ("reads", "ctx.get_positions(ids, ctx.state.ways);"),
    ] {
        if wanted(name) {
            let all = tick(name, &many(body), 1..2);
            println!(
                "{name} at once: {:.3} us each",
                (all - empty) * 1000.0 / f64::from(TIMES)
            );
        }
    }
    if wanted("update") {
        for (name, code) in [
            ("update, nothing in it", "fn update(ctx) { }"),
            ("update, a sum", "fn update(ctx) { let a = 1 + 2; }"),
        ] {
            let none = tick("none", "fn other(ctx) { }", 1001..=2000);
            let all = tick(name, code, 1001..=2000);
            println!("{name}: {:.3} us a call", all - none);
        }
    }
}
