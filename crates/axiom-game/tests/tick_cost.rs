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
use glam::Vec3;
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

/// 25 rooms of 40 objects, all but one switched off, with bodies, scripts,
/// texts, events, an interface, constraints, agents and particles in them.
fn rooms(events: bool, constrained: bool, ui: bool) -> Game {
    use axiom_game::effects::{EffectComponents, EffectKind};
    use axiom_game::events::{EventComponentKind, EventComponents};
    use axiom_game::ui::{UiComponentKind, UiComponents};
    let mut nodes = Vec::new();
    let mut inactive = std::collections::BTreeSet::new();
    let mut bodies = Vec::new();
    let mut scripts = Vec::new();
    let mut constraints = ConstraintComponents::default();
    let mut effects = EffectComponents::default();
    let mut pointed = EventComponents::default();
    let mut canvas = UiComponents::default();
    let mut agents = axiom_game::navigation::NavComponents::default();
    let mut physics = PhysicsComponents::default();
    let mut meshes = BTreeMap::new();
    let mut id = 0;
    let mut add = |name: String, parent: Option<u32>, at: [f32; 3]| {
        id += 1;
        nodes.push(Node {
            id,
            name,
            parent,
            transform: Transform {
                translation: at,
                ..Transform::default()
            },
            asset: None,
        });
        id
    };
    let system = add("Events".into(), None, [0.0; 3]);
    let camera = add("Camera".into(), None, [0.0, 2.0, 12.0]);
    let screen = add("Screen".into(), None, [0.0; 3]);
    canvas
        .set(screen, UiComponentKind::Canvas, Some(None))
        .unwrap();
    for at in 0..20 {
        let button = add(format!("Button {at}"), Some(screen), [0.0; 3]);
        for kind in [
            UiComponentKind::RectTransform,
            UiComponentKind::Image,
            UiComponentKind::Button,
        ] {
            canvas.set(button, kind, Some(None)).unwrap();
        }
    }
    for room in 0..25 {
        let owner = add(format!("Room {room}"), None, [room as f32 * 30.0, 0.0, 0.0]);
        if room > 0 {
            inactive.insert(owner);
        }
        for item in 0..39u32 {
            let at = [(item % 8) as f32 * 1.5, 0.5 + (item / 8) as f32 * 1.2, 0.0];
            let id = add(format!("Item {item}"), Some(owner), at);
            match item % 13 {
                0..=3 => bodies.push(BodySpec {
                    node: id,
                    half_extents: [0.4; 3],
                    shape: ColliderShape::Box,
                    collision: Default::default(),
                    dynamic: item % 13 == 0,
                    physics: Default::default(),
                    collider: Default::default(),
                }),
                4 => scripts.push(ScriptSource {
                    node: id,
                    path: "Scripts/Load.rhai".into(),
                    source: SCRIPT.into(),
                    ..Default::default()
                }),
                5 if item == 5 => {
                    let follow = serde_json::json!({"sources": [{"object": id + 1}]});
                    let kind = ConstraintKind::Position;
                    constraints.set(id, kind, Some(Some(follow))).unwrap();
                }
                6 => effects.set(id, EffectKind::TextMesh, Some(None)).unwrap(),
                7 if item == 7 => pointed
                    .set(id, EventComponentKind::Trigger, Some(None))
                    .unwrap(),
                // Walkers, cars, curtains and doors of the other rooms.
                8 => {
                    agents.agents.insert(id, Default::default());
                }
                9 if item == 9 => {
                    physics.cloths.insert(id, ClothSettings::default());
                    meshes.insert(id, sheet());
                }
                10 if item == 10 => {
                    physics.character_controllers.insert(id, Default::default());
                }
                11 if item == 11 => {
                    let clip = serde_json::json!({"duration": 5.0});
                    let director = effects.set(id, EffectKind::Director, Some(Some(clip)));
                    director
                        .or_else(|_| effects.set(id, EffectKind::Director, Some(None)))
                        .unwrap();
                }
                _ => {}
            }
        }
    }
    let floor = axiom_game::navigation::NavSolid::Box {
        center: Vec3::new(360.0, -0.5, 0.0),
        axes: [Vec3::X * 380.0, Vec3::Y * 0.5, Vec3::Z * 5.0],
    };
    for (id, kind) in [
        (system, EventComponentKind::EventSystem),
        (system, EventComponentKind::InputModule),
        (camera, EventComponentKind::PhysicsRaycaster),
        (screen, EventComponentKind::GraphicRaycaster),
    ] {
        pointed.set(id, kind, Some(None)).unwrap();
    }
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    Game::with_setup(&scene, &Rules::physics_only(bodies), |setup| {
        setup.set_behaviors(&scripts)?;
        setup.set_objects(inactive.clone(), BTreeMap::new())?;
        setup.set_navigation(agents.clone(), std::slice::from_ref(&floor))?;
        setup.set_physics(&physics, &meshes, Vec::new())?;
        setup.set_media(&effects, &BTreeMap::new())?;
        if constrained {
            setup.set_constraints(constraints.clone())?;
        }
        if events {
            setup.set_events(
                pointed.clone(),
                BTreeMap::from([(camera, (60.0, None))]),
                BTreeMap::new(),
            )?;
        }
        if ui {
            setup.set_ui(canvas.clone())?;
        }
        Ok(())
    })
    .unwrap()
}

#[test]
#[ignore = "a measurement"]
fn a_tick_of_a_scene_almost_all_switched_off() {
    for (name, events, constrained, ui) in [
        ("bodies and scripts", false, false, false),
        ("and constraints", false, true, false),
        ("and events", true, false, false),
        ("and interface", false, false, true),
        ("everything", true, true, true),
    ] {
        let mut game = rooms(events, constrained, ui);
        let mut ticks = Vec::new();
        let mut reads = Vec::new();
        for frame in 0..600 {
            game.set_pointer(axiom_game::events::PointerInput {
                position: [400.0 + (frame % 50) as f32, 300.0],
                size: [800.0, 600.0],
                inside: true,
                ..Default::default()
            });
            let start = Instant::now();
            game.step(Input::default()).unwrap();
            ticks.push(start.elapsed().as_secs_f64() * 1000.0);
            let start = Instant::now();
            assert!(game.render_objects().count() < 100);
            reads.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        let median = |part: &mut [f64]| {
            part.sort_by(f64::total_cmp);
            part[part.len() / 2]
        };
        println!(
            "{name:>20}: tick {:5.3} ms, reading {:5.3} ms; sum {:.4}",
            median(&mut ticks[100..]),
            median(&mut reads[100..]),
            sum(&game)
        );
    }
}

/// Fixed bodies in a street or a field, one that walks, crates and scripts.
fn town(street: bool, fixed: u32, crates: u32, scripts: u32, source: &str) -> Game {
    let at = |id: u32| match id {
        _ if id > fixed => [(id % 10) as f32 * 3.0, 2.5, (id % 6) as f32 * 3.0],
        _ if street => [(id % 2) as f32 * 8.0, 0.95, (id / 2) as f32 * 2.0],
        _ => [(id % 90) as f32 * 3.0, 0.5, (id / 90) as f32 * 3.0],
    };
    let nodes = (1..=fixed + crates).map(|id| Node {
        id,
        name: format!("N{id}"),
        parent: None,
        transform: Transform {
            translation: at(id),
            ..Transform::default()
        },
        asset: None,
    });
    let scene = Scene::new(Document {
        version: 1,
        nodes: nodes.collect(),
    });
    let bodies = (1..=fixed + crates).map(|id| BodySpec {
        node: id,
        half_extents: if street { [0.95; 3] } else { [0.5; 3] },
        shape: ColliderShape::Box,
        collision: Default::default(),
        dynamic: id > fixed,
        physics: Default::default(),
        collider: Default::default(),
    });
    let scripts: Vec<ScriptSource> = (1..=scripts)
        .map(|at| ScriptSource {
            node: at * 37,
            path: "Scripts/Town.rhai".into(),
            source: source.into(),
            ..Default::default()
        })
        .collect();
    let rules = Rules::physics_only(bodies.collect());
    Game::with_setup(&scene.unwrap(), &rules, |setup| {
        setup.set_behaviors(&scripts)
    })
    .unwrap()
}

#[test]
#[ignore = "a measurement"]
fn a_tick_of_a_town() {
    let turns = "fn update(ctx) { ctx.rotate(vec3(0, 60.0 * ctx.dt, 0)); }";
    let idle = "fn update(ctx) { }";
    let rays = "fn update(ctx) { for i in 0..100 { \
        ctx.raycast(vec3(i * 2.0, 0.6, 1.5), vec3(0.2, 0, 1), 60.0); } }";
    let one = "fn update(ctx) { }";
    for (name, mut game) in [
        ("street 2000", town(true, 2000, 1, 0, idle)),
        ("street 2000, a script", town(true, 2000, 1, 1, one)),
        ("field 8000", town(false, 8000, 1, 0, idle)),
        ("field, 60 crates", town(false, 8000, 60, 0, idle)),
        ("field, crates, 20 turn", town(false, 8000, 60, 20, turns)),
        ("field, 100 rays", town(false, 8000, 1, 1, rays)),
    ] {
        let mut costs: Vec<f64> = (0..120)
            .map(|_| {
                let start = Instant::now();
                game.step(Input::default()).unwrap();
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        let logs = game.drain_script_logs();
        assert!(logs.is_empty(), "{logs:?}");
        costs.sort_by(f64::total_cmp);
        println!("{name}: {:.2} ms, worst {:.2}", costs[60], costs[119]);
    }
}
