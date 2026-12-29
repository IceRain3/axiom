//! Work that may stop the frames: another scene of 2750 objects, and thirty
//! instances of a prefab nobody prepared. Run by hand: `AXIOM_KEEP_GAME=<folder>
//! cargo test --release -p axiom-project --test jerks -- --ignored
//! --nocapture` leaves a game for a built player there: it changes the scene
//! at tick 120 and makes the instances at tick 400.
use axiom_project::{Prefab, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

const LEVEL: u32 = 2750;
const MODELS: u32 = 60;
/// Vertices along a side of a model.
const SIDE: u32 = 130;

fn node(id: u32, name: String, parent: Option<u32>, at: [f32; 3], asset: Option<String>) -> Node {
    Node {
        id,
        name,
        parent,
        transform: Transform {
            translation: at,
            ..Default::default()
        },
        asset,
    }
}

/// A model of 33 000 triangles with a picture of its own.
fn model(root: &Path, number: u32) {
    let mut text = String::new();
    for row in 0..SIDE {
        for column in 0..SIDE {
            let across = (SIDE - 1) as f32;
            let (x, z) = (column as f32 / across - 0.5, row as f32 / across - 0.5);
            let y = (x * 7.0 + number as f32).sin() * (z * 9.0).cos() * 0.3;
            writeln!(text, "v {x} {y} {z}\nvn 0 1 0\nvt {} {}", x + 0.5, z + 0.5).unwrap();
        }
    }
    for row in 0..SIDE - 1 {
        for column in 0..SIDE - 1 {
            let at = row * SIDE + column + 1;
            let [a, b, c, d] =
                [at, at + SIDE, at + SIDE + 1, at + 1].map(|at| format!("{at}/{at}/{at}"));
            writeln!(text, "f {a} {b} {c}\nf {a} {c} {d}").unwrap();
        }
    }
    std::fs::write(root.join(format!("Model{number}.obj")), text).unwrap();
    let mut picture = b"P6 512 512 255 ".to_vec();
    picture.extend((0..512 * 512 * 3u32).map(|at| (at.wrapping_mul(number * 7 + 13) >> 7) as u8));
    std::fs::write(root.join(format!("Picture{number}.ppm")), picture).unwrap();
    let manifest = format!(
        r#"{{"mesh": "Model{number}.obj", "texture": "Picture{number}.ppm", "tint": [1, 1, 1, 1]}}"#
    );
    std::fs::write(root.join(format!("Model{number}.json")), manifest).unwrap();
}

/// Objects in groups: models, bare ones with colliders, some with a script.
fn project(root: &Path, count: u32, script: &str) -> Project {
    let mut nodes = Vec::new();
    for id in 1..=count {
        let place = [(id % 50) as f32 - 25.0, 0.0, (id / 50) as f32 * -1.5];
        let parent = (id % 5 != 1).then(|| id - (id - 1) % 5);
        let place = if parent.is_some() {
            [0.0, (id % 5) as f32 * 0.3, 0.0]
        } else {
            place
        };
        let asset = (id % 5 != 0).then(|| format!("Model{}.json", id % MODELS));
        nodes.push(node(id, format!("Object {id}"), parent, place, asset));
    }
    nodes.push(node(count + 1, "Eye".into(), None, [0.0, 3.0, 8.0], None));
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    project
        .empty_nodes
        .extend((1..=count).filter(|id| id % 5 == 0));
    project.empty_nodes.insert(count + 1);
    project
        .cameras
        .components
        .insert(count + 1, Default::default());
    project.cameras.main = Some(count + 1);
    let solid = (1..=count).filter(|id| id % 3 == 0).map(|id| {
        let body = serde_json::json!({"node": id, "half_extents": [0.4, 0.1, 0.4]});
        serde_json::from_value(body).unwrap()
    });
    project.rules = Some(axiom_game::Rules::physics_only(solid.collect()));
    std::fs::write(root.join("Spin.rhai"), "fn update(ctx) { ctx.yaw += 1.0; }").unwrap();
    for id in (1..=count).filter(|id| id % 25 == 1 && *id > 1) {
        project = project.stage_script(id, Some("Spin.rhai".into())).unwrap();
    }
    project
        .stage_script(count + 1, Some(script.into()))
        .unwrap()
}

#[test]
#[ignore = "a measurement"]
fn jerks() {
    let keep = std::env::var_os("AXIOM_KEEP_GAME").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("axiom-jerks-{}", std::process::id()))
    });
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    (0..MODELS).for_each(|number| model(&root, number));
    std::fs::write(
        root.join("First.rhai"),
        r#"fn update(ctx) { if ctx.frame == 120 { ctx.load_scene("Level"); } }"#,
    )
    .unwrap();
    std::fs::write(
        root.join("Level.rhai"),
        r#"fn update(ctx) {
            if ctx.frame == 280 {
                for at in 0..30 { ctx.instantiate("Crate", vec3(at - 15, 2, 0)); }
            }
            if ctx.frame == 340 {
                // Nothing knows of it before.
                for at in 0..30 { ctx.instantiate("Box" + "es", vec3(at - 15, 4, 0)); }
            }
        }"#,
    )
    .unwrap();
    // A prefab of 40 objects.
    std::fs::write(root.join("None.rhai"), "fn update(ctx) { }").unwrap();
    let crates = project(&root, 40, "None.rhai");
    let mut document = crates.scene.clone();
    for node in &mut document.nodes {
        if node.parent.is_none() && node.id > 1 {
            node.parent = Some(1);
        }
    }
    let mut crates = crates;
    crates.cameras = Default::default();
    crates.scene = document;
    let clip = crates.export_objects(&[1]).unwrap();
    let prefab = Prefab {
        version: 1,
        clip,
        high_key: 0,
    };
    prefab.save(&root, "Crate.aprefab").unwrap();
    prefab.save(&root, "Boxes.aprefab").unwrap();
    let level = project(&root, LEVEL, "Level.rhai");
    let assets = level.validate_assets(&root).unwrap();
    level.save(&root.join("Level.ascene"), &assets).unwrap();
    let first = project(&root, 300, "First.rhai");
    let assets = first.validate_assets(&root).unwrap();
    first.save(&folder.join("project.ascene"), &assets).unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    let playable = level.for_play(&root).unwrap();
    let mut game = playable.project.start_project_game(&root, &input).unwrap();
    game.set_real_time(true);
    let mut ticks: Vec<(f64, usize)> = (0..400)
        .map(|at| {
            let began = Instant::now();
            game.advance(axiom_game::FIXED_DT).unwrap();
            (began.elapsed().as_secs_f64() * 1e3, at)
        })
        .collect();
    ticks.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("slowest ticks: {:.1?}", &ticks[..5]);
    if keep.is_none() {
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
