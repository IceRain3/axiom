//! What it costs to create objects nobody counted. Run by hand:
//! `cargo test --release -p axiom-project --test growth_cost -- --ignored --nocapture`
use axiom_project::{Prefab, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use std::time::Instant;

#[test]
#[ignore = "a measurement"]
fn spawning_copies_components_and_scenes() {
    let root = std::env::temp_dir().join(format!("axiom-growth-cost-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Prefabs")).unwrap();
    std::fs::create_dir_all(root.join("Scenes")).unwrap();
    std::fs::write(
        root.join("Shot.rhai"),
        "fn update(ctx) { if ctx.y < -20.0 { ctx.destroy(); } }",
    )
    .unwrap();
    let body: axiom_game::BodySpec = serde_json::from_value(serde_json::json!(
        {"node": 1, "half_extents": [0.2, 0.2, 0.2], "shape": "sphere", "dynamic": true}
    ))
    .unwrap();
    let project = |count: u32| {
        let nodes = (1..=count)
            .map(|id| Node {
                id,
                name: format!("N{id}"),
                parent: None,
                transform: Transform {
                    translation: [id as f32 * 3.0, 0.0, 0.0],
                    ..Default::default()
                },
                asset: None,
            })
            .collect();
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        Project::from_scene(&root, &scene, None, None).unwrap()
    };
    let shot = project(1)
        .stage_collider(1, Some(body))
        .and_then(|project| project.stage_script(1, Some("Shot.rhai".into())))
        .unwrap();
    let clip = shot.export_objects(&[1]).unwrap();
    Prefab {
        version: 1,
        clip,
        high_key: 0,
    }
    .save(&root, "Prefabs/Shot.aprefab")
    .unwrap();
    project(2000)
        .save_new(&root.join("Scenes/Big.ascene"), &Default::default())
        .unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    let resident = || {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find(|line| line.starts_with("VmRSS:"));
        line.map_or(0, |line| {
            let digits: String = line.chars().filter(char::is_ascii_digit).collect();
            digits.parse::<usize>().unwrap() / 1024
        })
    };
    // A thousand objects a second, made and destroyed, a hundred times; and
    // all thousand of a wave in one tick.
    for (name, body) in [
        ("1000 a second", "for at in 0..17 { let it = if at % 2 == 0 { ctx.instantiate(\"Prefabs/Shot\", vec3(at * 2, 50, ctx.frame % 60 * 2)) } else { ctx.create_object(\"It\", vec3(at, 0, 0)) }; it.destroy(0.5); }"),
        ("1000 at once", "if ctx.frame % 60 == 1 { for at in 0..1000 { ctx.create_object(\"It\", vec3(at, 0, 0)).destroy(0.5); } }"),
    ] {
        std::fs::write(root.join("Main.rhai"), format!("fn update(ctx) {{ {body} }}")).unwrap();
        let project = project(10)
            .stage_script(1, Some("Main.rhai".into()))
            .unwrap();
        let playable = project.for_play(&root).unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        let mut times = Vec::new();
        let mut after = Vec::new();
        for tick in 0..6000 {
            let begin = Instant::now();
            game.advance(1.0 / 60.0).unwrap();
            times.push(begin.elapsed().as_secs_f64() * 1000.0);
            game.game().drain_growth();
            if tick % 1000 == 999 {
                after.push((resident(), game.game().stage_size()));
            }
        }
        let first = times[..60].iter().copied().fold(0.0, f64::max);
        times.sort_by(f64::total_cmp);
        println!(
            "{name}: median {:.2} ms, 99% {:.2} ms, worst {:.2} ms (first second {first:.2} ms); MB and objects each 1000 ticks: {after:?}",
            times[3000], times[5940], times[5999]
        );
    }
    for (name, scene, body) in [
        ("nothing", 1000, ""),
        ("5 prefabs a tick", 1000, "for at in 0..5 { ctx.instantiate(\"Prefabs/Shot\", vec3(at * 2, 5, ctx.frame % 40)); }"),
        ("a copy a tick", 1000, "let made = ctx.instantiate(ctx.find(\"N7\"), vec3(0, 9, 0)); made.destroy(1.0);"),
        ("a component a tick", 1000, "let o = ctx.find(\"N7\"); if o.has_component(\"Light\") { o.remove_component(\"Light\"); } else { o.add_component(\"Light\"); }"),
        ("a scene of 2000", 1000, "if ctx.frame % 120 == 60 { ctx.state.s = ctx.add_scene(\"Scenes/Big\"); } if ctx.frame % 120 == 119 { ctx.state.s.unload(); }"),
    ] {
        std::fs::write(root.join("Main.rhai"), format!("fn update(ctx) {{ {body} }}")).unwrap();
        let project = project(scene)
            .stage_script(1, Some("Main.rhai".into()))
            .unwrap();
        let playable = project.for_play(&root).unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        let mut times = Vec::new();
        for _ in 0..360 {
            let begin = Instant::now();
            game.advance(1.0 / 60.0).unwrap();
            times.push(begin.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        let news = game.game().drain_growth().len();
        times[1..].sort_by(f64::total_cmp);
        println!(
            "{name}: median {:.2} ms, 99% {:.2} ms, worst {:.2} ms, first {:.2} ms; {} objects, {news} joined",
            times[180], times[356], times[359], times[0], game.game().stage_size()
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}
