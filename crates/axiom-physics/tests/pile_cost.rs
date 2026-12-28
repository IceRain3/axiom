//! What piles of bodies cost while they fall and when they lie. A
//! measurement: `cargo test --release -p axiom-physics --test pile_cost --
//! --ignored --nocapture`.
use axiom_physics::contacts::{ContactConfig, ContactTracker};
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use std::time::Instant;

/// Layers of 100, a little apart and shifted against each other.
fn pile(count: usize, balls: bool, apart: f32) -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let mut add = |body: Body3d| {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
    };
    add(Body3d::fixed([0.0, -0.5, 0.0], [60.0, 0.5, 60.0]));
    for at in 0..count {
        let (layer, place) = if apart > 2.0 {
            (0, at)
        } else {
            (at / 100, at % 100)
        };
        let row = if apart > 2.0 { 40 } else { 10 };
        let shift = (layer % 3) as f32 * 0.17;
        let position = [
            ((place % row) as f32 - row as f32 / 2.0) * apart + shift,
            1.0 + layer as f32 * 1.2,
            ((place / row) as f32 - row as f32 / 2.0) * apart - shift,
        ];
        add(if balls {
            Body3d::rolling_sphere(position, 0.5)
        } else {
            Body3d::rotating_box(position, [0.5; 3])
        });
    }
    world
}

#[test]
#[ignore = "a measurement"]
fn piles() {
    let config = ContactConfig {
        max_pairs: axiom_physics::contacts::MAX_CONTACT_PAIRS,
        ..Default::default()
    };
    for (what, balls, apart) in [
        ("boxes", false, 1.1),
        ("balls", true, 1.1),
        ("boxes apart", false, 2.5),
    ] {
        let only = std::env::var("PILE").ok().and_then(|n| n.parse().ok());
        for count in [200, 500, 1000, 2000] {
            if only.is_some_and(|only: usize| only != count) {
                continue;
            }
            if apart > 2.0 && count > 1000 {
                continue;
            }
            let mut world = pile(count, balls, apart);
            let mut tracker = ContactTracker::new(config).unwrap();
            // Milliseconds a tick: the step, and the contacts told to scripts.
            let mut run = |ticks: usize| {
                let (mut step, mut told) = (0.0, 0.0);
                for _ in 0..ticks {
                    let start = Instant::now();
                    world.step(1).unwrap();
                    step += start.elapsed().as_secs_f64();
                    let start = Instant::now();
                    tracker.sample(&world).unwrap();
                    told += start.elapsed().as_secs_f64();
                }
                [step, told].map(|time| time * 1000.0 / ticks as f64)
            };
            let falling = run(120);
            run(480);
            let lying = run(60);
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
            let moving = bodies
                .values()
                .iter()
                .filter(|body| body.velocity.iter().map(|v| v * v).sum::<f32>() > 1e-4)
                .count();
            println!(
                "{count} {what}: falling {:.2} + {:.2} ms, lying {:.2} + {:.2} ms, {moving} still move",
                falling[0], falling[1], lying[0], lying[1]
            );
        }
    }
}
