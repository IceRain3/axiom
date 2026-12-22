//! What a tick of a big scene and the reading of it for a frame cost: about 970 objects, 290 bodies, 69
//! scripts and four cloths of 24×16. Run by hand:
//! `cargo test --release -p axiom-game --test tick_cost -- --ignored --nocapture`
//!
//! The printed sums change only when the simulation does.
use axiom_game::behaviors::ScriptSource;
use axiom_game::cloth::{Mesh, Vertex};
use axiom_game::constraints::{ConstraintComponents, ConstraintKind};
use axiom_game::physics::{ClothSettings, PhysicsComponents};
use axiom_game::*;
use axiom_physics::ColliderShape;
use axiom_scene::{Document, Node, Scene, Transform};
use std::collections::BTreeMap;
use std::time::Instant;

const OBJECTS: u32 = 970;
const BODIES: u32 = 290;
const SCRIPTS: u32 = 69;
const CLOTHS: u32 = 4;

const SCRIPT: &str = r#"
fn start(ctx) {
    ctx.state.list = [];
    for i in 0..20 { ctx.state.list.push(#{ id: i, at: vec3(i, 0, 0), name: "item" }); }
    ctx.state.angle = 0.0;
    ctx.state.count = 0;
    ctx.state.home = ctx.position;
}
fn update(ctx) {
    ctx.state.angle += ctx.dt * 2.0;
    ctx.state.count += 1;
    ctx.state.last = ctx.position;
    let home = ctx.state.home;
    ctx.position = home + vec3(sin(ctx.state.angle), 0.0, cos(ctx.state.angle)) * 0.5;
    if ctx.state.count % 30 == 0 { ctx.globals.beats = (ctx.globals.beats ?? 0) + 1; }
}
"#;

fn sheet() -> Mesh {
    let (w, h) = (24, 16);
    let mut vertices = Vec::new();
    for y in 0..=h {
        for x in 0..=w {
            let uv = [x as f32 / w as f32, y as f32 / h as f32];
            vertices.push(Vertex {
                position: [uv[0] * 2.4 - 1.2, 0.8 - uv[1] * 1.6, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv,
            });
        }
    }
    let mut indices = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * (w + 1) + x;
            indices.extend([i, i + w + 1, i + 1, i + 1, i + w + 1, i + w + 2]);
        }
    }
    Mesh { vertices, indices }
}

struct Load {
    bodies: bool,
    scripts: bool,
    cloths: bool,
    constraints: bool,
}

fn game(load: &Load) -> Game {
    let cloth = |id: u32| id > OBJECTS - CLOTHS;
    let scripted = |id: u32| id > BODIES && id <= BODIES + SCRIPTS;
    let nodes = (1..=OBJECTS)
        .map(|id| {
            let row = (id % 30) as f32;
            let line = (id / 30) as f32;
            let child = id > 400 && id % 4 != 0 && !cloth(id);
            Node {
                id,
                name: format!("N{id}"),
                parent: child.then_some(id - 1),
                transform: Transform {
                    translation: match id {
                        1 => [15.0, -0.5, 5.0],
                        _ if child => [0.2, 0.1, 0.0],
                        _ if cloth(id) => [row * 3.0, 3.0, -8.0],
                        _ if id <= BODIES => {
                            [(id % 10) as f32 * 1.5, 0.5 + (id / 100) as f32 * 1.05, line]
                        }
                        _ => [row, 4.0, 20.0 + line],
                    },
                    ..Transform::default()
                },
                asset: None,
            }
        })
        .collect();
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let bodies = (1..=if load.bodies { BODIES } else { 0 })
        .map(|id| BodySpec {
            node: id,
            half_extents: if id == 1 { [40.0, 0.5, 40.0] } else { [0.4; 3] },
            shape: if id % 5 == 0 && id != 1 {
                ColliderShape::Sphere
            } else {
                ColliderShape::Box
            },
            collision: Default::default(),
            dynamic: id > 1 && id % 3 != 0,
            physics: BodyPhysics {
                rotate: id % 2 == 0,
                ..Default::default()
            },
            collider: Default::default(),
        })
        .collect();
    let scripts: Vec<ScriptSource> = (1..=OBJECTS)
        .filter(|&id| load.scripts && scripted(id))
        .map(|node| ScriptSource {
            node,
            path: "Scripts/Load.rhai".into(),
            source: SCRIPT.into(),
            ..Default::default()
        })
        .collect();
    let mut physics = PhysicsComponents::default();
    let mut meshes = BTreeMap::new();
    for id in (1..=OBJECTS).filter(|&id| load.cloths && cloth(id)) {
        physics.cloths.insert(id, ClothSettings::default());
        meshes.insert(id, sheet());
    }
    Game::with_setup(&scene, &Rules::physics_only(bodies), |setup| {
        setup.set_behaviors(&scripts)?;
        if load.constraints {
            let mut constraints = ConstraintComponents::default();
            for id in [500, 600, 700] {
                let follow = serde_json::json!({"sources": [{"object": id + 1000 % 97}]});
                constraints.set(id, ConstraintKind::Position, Some(Some(follow)))?;
            }
            setup.set_constraints(constraints)?;
        }
        setup.set_physics(&physics, &meshes, Vec::new())
    })
    .unwrap()
}

/// Everything the simulation moved, in one number.
fn sum(game: &Game) -> f64 {
    let places: f64 = game
        .node_worlds(1..=OBJECTS)
        .into_iter()
        .map(|(id, world)| {
            let at = world.w_axis;
            f64::from(at.x + 2.0 * at.y + 3.0 * at.z) * f64::from(id)
        })
        .sum();
    let cloths: f64 = (OBJECTS - CLOTHS + 1..=OBJECTS)
        .filter_map(|id| game.cloth_vertices(id))
        .flat_map(|(vertices, _)| vertices)
        .map(|vertex| f64::from(vertex.position[1] + vertex.position[2]))
        .sum();
    places + cloths * 1000.0
}

#[test]
#[ignore = "a measurement"]
fn a_tick_of_a_big_scene() {
    let load = |bodies, scripts, cloths| Load {
        bodies,
        scripts,
        cloths,
        constraints: bodies && scripts,
    };
    for (name, load) in [
        ("nothing", load(false, false, false)),
        ("bodies", load(true, false, false)),
        ("scripts", load(false, true, false)),
        ("cloths", load(false, false, true)),
        ("everything", load(true, true, true)),
    ] {
        let mut game = game(&load);
        let mut costs = Vec::new();
        for _ in 0..300 {
            let start = Instant::now();
            game.step(Input::default()).unwrap();
            // What a window reads for its frame.
            let drawn = game.render_objects().count();
            for group in 0..4 {
                assert!(game.node_worlds([1, group + 2]).len() == 2);
            }
            assert!(drawn > 0 || !load.bodies);
            costs.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        let sum = sum(&game);
        // The scene is in motion at first and at rest after that.
        let median = |part: &mut [f64]| {
            part.sort_by(f64::total_cmp);
            part[part.len() / 2]
        };
        let (moving, resting) = costs.split_at_mut(150);
        println!(
            "{name:>10}: {:6.2} ms, then {:6.2} ms; sum {sum:.4}",
            median(moving),
            median(resting)
        );
    }
}
