//! What a step costs beside thousands of fixed colliders. Run by hand:
//! `cargo test --release -p axiom-physics --test scale_cost -- --ignored --nocapture`
//!
//! The printed sums change only when the simulation does.
use axiom_physics::contacts::{ContactConfig, ContactTracker};
use axiom_physics::guard::BodyGuard;
use axiom_physics::queries::{overlap_sphere, raycast, raycast_all, sphere_cast};
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use serde_json::json;
use std::time::Instant;

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("b".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn world() -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    world
}

/// Sum of all positions and turns, as bits.
fn sum(world: &World) -> u64 {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
    bodies.iter().fold(0u64, |sum, (id, body)| {
        let turn = body.angular.map_or([0.0; 4], |a| a.orientation);
        let all = body.position.iter().chain(&body.velocity).chain(&turn);
        all.fold(sum.rotate_left(5) ^ u64::from(id), |sum, v| {
            sum.wrapping_mul(1_099_511_628_211) ^ u64::from(v.to_bits())
        })
    })
}

fn run(name: &str, mut world: World, ticks: usize, turned: &[u32], tracked: bool) {
    let mut guard = BodyGuard::default();
    let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
    let mut events = 0;
    let mut tick = |world: &mut World, at: usize| {
        for id in turned {
            let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
            let body = bodies.unwrap().get_mut(*id).unwrap();
            let turn = glam::Quat::from_rotation_y(at as f32 * 0.02);
            body.angular
                .get_or_insert_with(Default::default)
                .orientation = turn.to_array();
        }
        guard.carry(world, 1.0 / 60.0, |_| false).unwrap();
        world.step(1).unwrap();
        guard.mend(world).unwrap();
        if tracked {
            tracker.sample(world).unwrap();
            events += tracker.events().len();
        }
    };
    for at in 0..20 {
        tick(&mut world, at);
    }
    let mut times: Vec<f64> = (20..20 + ticks)
        .map(|at| {
            let start = Instant::now();
            tick(&mut world, at);
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "{name}: {:.3} ms (worst {:.3}), sum {:016x}, events {events}",
        times[ticks / 2],
        times[ticks - 1],
        sum(&world)
    );
}

fn street(count: usize, along_z: bool) -> World {
    let mut world = world();
    let at = |along: f32, y: f32, across: f32| {
        if along_z {
            [across, y, along]
        } else {
            [along, y, across]
        }
    };
    for i in 0..count {
        let side = if i % 2 == 0 { -4.0 } else { 4.0 };
        let house = Body3d::fixed(at((i / 2) as f32 * 2.0, 0.95, side), [0.95; 3]);
        add(&mut world, house);
    }
    let mut walker = Body3d::dynamic(at(5.0, 3.0, 4.0), [0.3; 3]);
    walker.velocity = at(3.0, 0.0, 0.0);
    add(&mut world, walker);
    world
}

fn field(crates: usize) -> World {
    let mut world = world();
    for i in 0..8000 {
        let (x, z) = ((i % 90) as f32 * 3.0, (i / 90) as f32 * 3.0);
        add(&mut world, Body3d::fixed([x, 0.5, z], [0.5; 3]));
    }
    for i in 0..crates {
        let (x, z) = ((i % 10) as f32 * 3.0, (i / 10) as f32 * 3.0);
        let mut body = Body3d::rotating_box([x + 0.2, 1.6 + (i % 3) as f32, z], [0.4; 3]);
        body.angular.as_mut().unwrap().velocity = [0.3, 0.1 * (i % 7) as f32, 0.0];
        add(&mut world, body);
    }
    world
}

/// Whatever a script does with a fixed body among many, the next step, the
/// events and the rays know of it.
#[test]
fn fixed_bodies_moved_and_switched_are_noticed() {
    let mut world = street(400, true);
    let floor = add(&mut world, Body3d::fixed([50.0, 0.0, 0.0], [2.0, 0.5, 2.0]));
    let mut zone = Body3d::fixed([50.0, 3.0, 0.0], [1.0; 3]);
    zone.trigger = true;
    let zone = add(&mut world, zone);
    let ball = add(&mut world, Body3d::dynamic_sphere([50.0, 1.0, 0.0], 0.5));
    let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
    let mut step = |world: &mut World, ticks: u32| {
        world.step(ticks).unwrap();
        tracker.sample(world).unwrap();
        let pairs = tracker.pairs().iter();
        pairs
            .filter(|pair| pair.contains(ball))
            .map(|pair| if pair.a == ball { pair.b } else { pair.a })
            .collect::<Vec<_>>()
    };
    let down = |world: &World, x: f32| {
        let ray = json!({"origin": [x, 9.0, 0.0], "direction": [0, -1, 0], "distance": 20.0,
            "filter": {"kind": "static", "solid_only": true}});
        let hit = raycast(world, serde_json::from_value(ray).unwrap()).unwrap();
        hit.map(|hit| hit.id)
    };
    let edit = |world: &mut World, id: u32, edit: &dyn Fn(&mut Body3d)| {
        let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
        edit(bodies.unwrap().get_mut(id).unwrap());
    };
    assert_eq!(step(&mut world, 5), [floor]);
    // The zone comes down over the ball, and goes.
    edit(&mut world, zone, &|body| body.position[1] = 1.0);
    assert_eq!(step(&mut world, 1), [floor, zone]);
    edit(&mut world, zone, &|body| body.position[1] = 30.0);
    assert_eq!(step(&mut world, 1), [floor]);
    // The floor is switched off and on again, then moved away.
    assert_eq!(down(&world, 50.0), Some(floor));
    world.park(floor).unwrap();
    assert_eq!(down(&world, 50.0), None);
    assert!(step(&mut world, 2).is_empty());
    world.unpark(floor).unwrap();
    assert_eq!(down(&world, 50.0), Some(floor));
    assert_eq!(step(&mut world, 5), [floor]);
    edit(&mut world, floor, &|body| body.position[0] = 80.0);
    assert_eq!(
        (down(&world, 50.0), down(&world, 80.0)),
        (None, Some(floor))
    );
    assert!(step(&mut world, 5).is_empty());
    // A longer one reaches under it again.
    let height = |world: &World| {
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
        bodies.unwrap().get(ball).unwrap().position[1]
    };
    let before = height(&world);
    step(&mut world, 5);
    assert!(height(&world) < before, "nothing holds it");
    edit(&mut world, floor, &|body| {
        body.position = [50.0, -3.0, 0.0];
        body.half_extents = [40.0, 0.5, 40.0];
    });
    assert_eq!(step(&mut world, 120), [floor]);
    // A world gone back to an earlier state is the earlier one.
    let checkpoint = world.checkpoint().unwrap();
    edit(&mut world, floor, &|body| body.position[0] = 500.0);
    assert_eq!(down(&world, 50.0), None);
    world.rollback(checkpoint).unwrap();
    assert_eq!(down(&world, 50.0), Some(floor));
}

#[test]
#[ignore]
fn ticks() {
    for count in [500, 1000, 2000] {
        for along_z in [false, true] {
            let axis = if along_z { "Z" } else { "X" };
            for tracked in [false, true] {
                let name = format!("street {count} along {axis}, events {tracked}");
                run(&name, street(count, along_z), 60, &[], tracked);
            }
        }
    }
    let turned: Vec<u32> = (1..=20).map(|i| i * 37).collect();
    run("field 8000", field(0), 60, &[], false);
    run("field 8000 + 60 crates", field(60), 60, &[], false);
    run(
        "field + 60 crates + 20 turned",
        field(60),
        60,
        &turned,
        true,
    );
}

#[test]
#[ignore]
fn rays() {
    for count in [1000, 8000] {
        let mut world = world();
        for i in 0..count {
            let (x, z) = ((i % 90) as f32 * 3.0, (i / 90) as f32 * 3.0);
            add(&mut world, Body3d::fixed([x, 0.5, z], [0.5; 3]));
        }
        let ray = |i: usize| {
            json!({"origin": [i as f32 * 2.3, 0.7, -3.0 + i as f32],
                "direction": [(i % 5) as f32 - 2.0, -0.02, 1.0 + (i % 3) as f32], "distance": 60.0})
        };
        let time = |name: &str, one: &dyn Fn(usize) -> f64| {
            let start = Instant::now();
            let mut found = 0.0;
            for i in 0..100 {
                found += one(i);
            }
            let ms = start.elapsed().as_secs_f64() * 1e3;
            println!("{count} colliders, 100 {name}: {ms:.3} ms, sum {found}");
        };
        let parse = |i| serde_json::from_value(ray(i)).unwrap();
        for _ in 0..2 {
            time("raycast", &|i| {
                raycast(&world, parse(i))
                    .unwrap()
                    .map_or(0.0, |h| h.distance)
            });
        }
        time("raycast_all", &|i| {
            let hits = raycast_all(&world, parse(i)).unwrap();
            hits.iter().map(|h| h.distance + f64::from(h.id)).sum()
        });
        time("sphere_cast", &|i| {
            let mut ray = ray(i);
            ray["radius"] = json!(0.4);
            sphere_cast(&world, serde_json::from_value(ray).unwrap())
                .unwrap()
                .map_or(0.0, |h| h.distance)
        });
        time("overlap_sphere", &|i| {
            let query = json!({"center": [i, 1.0, i], "radius": 4.0});
            let found = overlap_sphere(&world, serde_json::from_value(query).unwrap()).unwrap();
            (found.total + found.ids.len()) as f64
        });
    }
}
