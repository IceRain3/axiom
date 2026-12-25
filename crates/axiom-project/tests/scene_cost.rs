//! What big scenes cost: reading, starting, a tick, a frame, writing. Run by
//! hand: `cargo test --release -p axiom-project --test scene_cost --
//! --ignored --nocapture`.
use axiom_project::Project;
use axiom_scene::{Document, Node, Scene, Transform};
use std::time::Instant;

fn scene(count: u32) -> Project {
    let nodes = (1..=count)
        .map(|id| Node {
            id,
            name: format!("Cube {id}"),
            // Every tenth holds the nine after it.
            parent: (id % 10 != 1).then(|| id - (id - 1) % 10),
            transform: Transform {
                translation: match id % 10 {
                    1 => [(id % 3000) as f32, 0.0, (id / 3000) as f32 * 4.0],
                    child => [child as f32 * 0.1, 0.0, 1.0],
                },
                ..Default::default()
            },
            asset: Some("__axiom_builtin__/cube.json".into()),
        })
        .collect();
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let root = std::env::temp_dir();
    let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
    // A collider on every fifth.
    let bodies = (1..=count).filter(|id| id % 5 == 1).map(|id| {
        serde_json::from_value(serde_json::json!(
            {"node": id, "half_extents": [0.5, 0.5, 0.5]}
        ))
        .unwrap()
    });
    project.rules = Some(axiom_game::Rules::physics_only(bodies.collect()));
    project
}

#[test]
#[ignore = "measures"]
fn scene_costs() {
    for count in [16_000, 50_000, 100_000] {
        let root = std::env::temp_dir();
        let text = serde_json::to_string(&scene(count)).unwrap();
        let mut last = Instant::now();
        let mut step = |what: &str, times: u32| {
            eprint!(
                "{what} {:.1} ms, ",
                last.elapsed().as_secs_f64() * 1000.0 / f64::from(times)
            );
            last = Instant::now();
        };
        eprint!("{count} ({} MiB): ", text.len() >> 20);
        let project = Project::from_json(text.as_bytes()).unwrap();
        step("read", 1);
        let playable = project.for_play(&root).unwrap().project;
        step("prepared", 1);
        let mut game = playable.start_game(&root).unwrap();
        game.set_smooth(true);
        step("started", 1);
        for _ in 0..60 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        step("tick", 60);
        for _ in 0..20 {
            std::hint::black_box(game.game().render_objects().count());
        }
        step("listed for a frame", 20);
        std::hint::black_box(serde_json::to_vec(&project).unwrap());
        step("written", 1);
        eprintln!();
    }
}
