//! What it costs to make physical objects from a script, and to have them
//! lie there. Run by hand: `cargo test --release -p axiom-project --test
//! crates_cost -- --ignored --nocapture`
use axiom_project::{Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene};
use std::time::Instant;

#[test]
#[ignore = "a measurement"]
fn crates_from_a_script() {
    let root = std::env::temp_dir().join(format!("axiom-crates-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let node = |id, name: &str| Node {
        id,
        name: name.into(),
        parent: None,
        transform: Default::default(),
        asset: None,
    };
    let floor: axiom_game::BodySpec = serde_json::from_value(serde_json::json!(
        {"node": 2, "half_extents": [100.0, 0.5, 100.0], "shape": "box", "dynamic": false}
    ))
    .unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    let make = |more: &str, all: usize| {
        format!(
            "fn update(ctx) {{ if ctx.frame % 60 != 30 || ctx.frame > {} {{ return; }}
            for i in 0..100 {{
                let o = ctx.create_object(\"Crate\", vec3(i % 10 * 1.2, 1 + ctx.frame / 60 * 1.1, i / 10 * 1.2));
                {more}
            }} }}",
            all * 60
        )
    };
    let model = "o.model = \"__axiom_builtin__/cube.json\";";
    let collider = "o.add_component(\"Box Collider\");";
    let body = "o.add_component(\"Rigidbody\");";
    for (name, more, times) in [
        ("create_object", String::new(), 1),
        ("and model", model.to_owned(), 1),
        ("and Box Collider", format!("{model}{collider}"), 1),
        ("and Rigidbody", format!("{model}{collider}{body}"), 1),
        ("500 of them", format!("{model}{collider}{body}"), 5),
    ] {
        std::fs::write(root.join("Main.rhai"), make(&more, times)).unwrap();
        let nodes = vec![node(1, "Main"), node(2, "Floor")];
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let project = Project::from_scene(&root, &scene, None, None)
            .and_then(|project| project.stage_collider(2, Some(floor.clone())))
            .and_then(|project| project.stage_script(1, Some("Main.rhai".into())))
            .unwrap();
        let playable = project.for_play(&root).unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        let mut ticks = Vec::new();
        for _ in 0..1500 {
            let begin = Instant::now();
            game.advance(1.0 / 60.0).unwrap();
            ticks.push(begin.elapsed().as_secs_f64() * 1000.0);
        }
        let worst = ticks[1..].iter().copied().fold(0.0, f64::max);
        let mut last = ticks[1400..].to_vec();
        last.sort_by(f64::total_cmp);
        println!(
            "{name}: the tick that makes them {worst:.2} ms, lying {:.3} ms",
            last[50]
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}
