//! What a crowd costs: knights of 58 objects, 42 of them bones, with 15
//! meshes: six with a skin and nine things that hang on bones. Run by hand:
//! `cargo test --release -p axiom-project --test crowd_cost -- --ignored
//! --nocapture`. With `AXIOM_KEEP_GAME=<folder>` the scenes are left there
//! for a built player: `<count>.ascene`, `<count>-away.ascene` with the
//! camera turned away, `<count>-off.ascene` with the knights switched off, and
//! `<count>-cubes.ascene` with cubes that stand still.
use axiom_animation::model::{Channel, Influence, Interpolation, ModelClip, ModelSkin, Property};
use axiom_project::{AnimatorSettings, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

const BONES: u32 = 42;
const SKINNED: u32 = 6;
const THINGS: u32 = 9;
/// With the object itself.
const PARTS: u32 = 1 + BONES + SKINNED + THINGS;
const LIMB: u32 = 7;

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

fn knight(first: u32, at: [f32; 3]) -> Vec<Node> {
    let mut nodes = vec![node(first, format!("Knight {first}"), None, at, None)];
    for bone in 0..BONES {
        let (parent, place) = match bone % LIMB {
            0 => (first, [(bone / LIMB) as f32 * 0.2 - 0.5, 0.0, 0.0]),
            _ => (first + bone, [0.0, 0.25, 0.0]),
        };
        let name = format!("B{bone}");
        nodes.push(node(first + 1 + bone, name, Some(parent), place, None));
    }
    for part in 0..SKINNED {
        let id = first + 1 + BONES + part;
        let asset = Some(format!("Skin{part}.json"));
        nodes.push(node(
            id,
            format!("Skin{part}"),
            Some(first),
            [0.0; 3],
            asset,
        ));
    }
    for part in 0..THINGS {
        let id = first + 1 + BONES + SKINNED + part;
        let bone = first + 1 + part * 4;
        let asset = Some(format!("Thing{part}.json"));
        nodes.push(node(
            id,
            format!("Thing{part}"),
            Some(bone),
            [0.1; 3],
            asset,
        ));
    }
    nodes
}

fn path(bone: u32) -> String {
    let names = (bone / LIMB * LIMB..=bone).map(|bone| format!("B{bone}"));
    names.collect::<Vec<_>>().join("/")
}

fn files(root: &Path) {
    std::fs::write(root.join("white.ppm"), b"P6 1 1 255 \xff\xc0\x80").unwrap();
    for part in 0..SKINNED + THINGS {
        let (mut text, mut faces) = (String::new(), String::new());
        let mut influences = Vec::new();
        let x = part as f32 * 0.2 - 0.5;
        for ring in 0..15u32 {
            let y = ring as f32 / 14.0 * 1.5;
            for step in 0..8u32 {
                let (sin, cos) = (step as f32 / 8.0 * std::f32::consts::TAU).sin_cos();
                let (x, y) = if part < SKINNED {
                    (x, y)
                } else {
                    (0.0, y * 0.1)
                };
                writeln!(text, "v {} {y} {}", x + cos * 0.08, sin * 0.08).unwrap();
                writeln!(text, "vt 0 {y}\nvn {cos} 0 {sin}").unwrap();
                let bone = (part.min(SKINNED - 1) * LIMB + ring / 3) as u16;
                influences.push(Influence {
                    joints: [bone, bone + 1, 0, 0],
                    weights: [0.5, 0.5, 0.0, 0.0],
                });
                if ring > 0 {
                    let (a, b) = (ring * 8 + step + 1, ring * 8 + (step + 1) % 8 + 1);
                    for [a, b, c] in [[a, a - 8, b], [b, a - 8, b - 8]] {
                        writeln!(faces, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").unwrap();
                    }
                }
            }
        }
        let name = match part.checked_sub(SKINNED) {
            Some(thing) => format!("Thing{thing}"),
            None => format!("Skin{part}"),
        };
        std::fs::write(root.join(format!("{name}.obj")), text + faces.as_str()).unwrap();
        let mut asset = serde_json::json!({"mesh": format!("{name}.obj"),
            "texture": "white.ppm", "tint": [1, 1, 1, 1]});
        if part < SKINNED {
            asset["skin"] = format!("{name}.askin").into();
            let skin = ModelSkin {
                version: 1,
                joints: (0..BONES).map(path).collect(),
                inverse_binds: (0..BONES)
                    .map(|bone| {
                        let x = (bone / LIMB) as f32 * 0.2 - 0.5;
                        let y = (bone % LIMB) as f32 * 0.25;
                        glam::Mat4::from_translation(glam::Vec3::new(-x, -y, 0.0)).to_cols_array()
                    })
                    .collect(),
                influences,
            };
            let skin = serde_json::to_vec(&skin).unwrap();
            std::fs::write(root.join(format!("{name}.askin")), skin).unwrap();
        }
        std::fs::write(root.join(format!("{name}.json")), asset.to_string()).unwrap();
    }
    let turn = |key: u32| {
        let angle = (key as f32 / 30.0 * std::f32::consts::TAU).sin() * 0.1;
        glam::Quat::from_rotation_z(angle).to_array()
    };
    let clip = ModelClip {
        version: 1,
        name: "Idle".into(),
        duration: 1.0,
        channels: (0..BONES)
            .map(|bone| Channel {
                path: path(bone),
                property: Property::Rotation,
                interpolation: Interpolation::Linear,
                times: (0..=30).map(|key| key as f32 / 30.0).collect(),
                values: (0..=30).map(turn).collect(),
            })
            .collect(),
        skeleton: Vec::new(),
        avatar: None,
        ..Default::default()
    };
    std::fs::write(root.join("Idle.aanim"), clip.to_json().unwrap()).unwrap();
}

fn project(root: &Path, knights: u32, away: bool, off: bool) -> Project {
    let mut nodes = Vec::new();
    for at in 0..knights {
        let place = [
            (at % 20) as f32 * 1.5 - 14.0,
            0.0,
            (at / 20) as f32 * -1.5 - 4.0,
        ];
        nodes.extend(knight(at * PARTS + 1, place));
    }
    let eye = knights * PARTS + 1;
    let mut camera = node(eye, "Eye".into(), None, [0.0, 3.0, 6.0], None);
    if away {
        camera.transform.rotation = [0.0, std::f32::consts::PI, 0.0];
    }
    nodes.push(camera);
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    let bare = scene.document().nodes.iter();
    let bare = bare.filter(|node| node.asset.is_none()).map(|node| node.id);
    project.empty_nodes.extend(bare);
    let camera = axiom_project::CameraSettings::default();
    project.cameras.components.insert(eye, camera);
    project.cameras.main = Some(eye);
    for at in 0..knights {
        let settings = AnimatorSettings {
            clips: vec!["Idle.aanim".into()],
            ..Default::default()
        };
        let own = at * PARTS + 1;
        project.animators.components.insert(own, settings);
        if off {
            project.inactive.insert(own);
        }
    }
    project.rules = Some(axiom_game::Rules::physics_only(Vec::new()));
    project
}

fn cubes(root: &Path, count: u32, away: bool) -> Project {
    let cube = "__axiom_builtin__/cube.json";
    let wide = (count as f32).sqrt().ceil() as u32;
    let mut nodes: Vec<Node> = (0..count)
        .map(|at| {
            let (x, z) = ((at % wide) as f32, (at / wide) as f32);
            let place = [(x - wide as f32 / 2.0) * 1.5, 0.0, z * -1.5 - 4.0];
            node(at + 1, format!("Cube {at}"), None, place, Some(cube.into()))
        })
        .collect();
    let eye = count + 1;
    let mut camera = node(eye, "Eye".into(), None, [0.0, 30.0, 20.0], None);
    camera.transform.rotation = [-0.4, if away { std::f32::consts::PI } else { 0.0 }, 0.0];
    nodes.push(camera);
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    let camera = axiom_project::CameraSettings::default();
    project.empty_nodes.insert(eye);
    project.cameras.components.insert(eye, camera);
    project.cameras.main = Some(eye);
    project.rules = Some(axiom_game::Rules::physics_only(Vec::new()));
    project
}

#[test]
#[ignore = "a measurement"]
fn crowd_cost() {
    let keep = std::env::var_os("AXIOM_KEEP_GAME").map(std::path::PathBuf::from);
    let folder = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("axiom-crowd-{}", std::process::id()))
    });
    let root = folder.join("assets");
    std::fs::create_dir_all(&root).unwrap();
    files(&root);
    let input = ProjectSettings::default().compile_input().unwrap();
    for knights in [0, 100, 200, 300, 400] {
        for (name, away, off) in [
            ("", false, false),
            ("-away", true, false),
            ("-off", false, true),
        ] {
            let project = project(&root, knights, away, off);
            if keep.is_some() {
                let file = folder.join(format!("{knights}{name}.ascene"));
                let assets = project.validate_assets(&root).unwrap();
                project.save(&file, &assets).unwrap();
            }
            if away {
                continue;
            }
            let playable = project.for_play(&root).unwrap();
            let mut game = playable.project.start_project_game(&root, &input).unwrap();
            game.set_smooth(true);
            let mut times = Vec::new();
            for _ in 0..200 {
                let begin = Instant::now();
                game.advance(1.0 / 60.0).unwrap();
                times.push(begin.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(f64::total_cmp);
            println!("{knights}{name}: {:.2} ms a tick", times[100]);
        }
    }
    for (count, away) in [
        (2_000, false),
        (10_000, false),
        (30_000, false),
        (30_000, true),
    ] {
        let project = cubes(&root, count, away);
        if keep.is_some() {
            let name = if away { "-cubes-away" } else { "-cubes" };
            let file = folder.join(format!("{count}{name}.ascene"));
            let assets = project.validate_assets(&root).unwrap();
            project.save(&file, &assets).unwrap();
        }
        let playable = project.for_play(&root).unwrap();
        let mut game = playable.project.start_project_game(&root, &input).unwrap();
        game.set_smooth(true);
        let begin = Instant::now();
        for _ in 0..100 {
            game.advance(1.0 / 60.0).unwrap();
        }
        let tick = begin.elapsed().as_secs_f64() * 10.0;
        println!("{count} cubes: {tick:.2} ms a tick");
    }
    if keep.is_none() {
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
