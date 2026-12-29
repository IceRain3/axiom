//! What hanging chains cost, and that they stay as they are:
//! `cargo test --release -p axiom-physics --test chain_cost -- --ignored --nocapture`.
use axiom_physics::joint3d::{self, Joint3d};
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use std::time::Instant;

#[test]
#[ignore = "a measurement"]
fn sixty_chains_of_twelve_balls() {
    for lean in [0.3f32, 1.0] {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        joint3d::initialize(&mut world).unwrap();
        let mut balls = Vec::new();
        for chain in 0..60 {
            let top = [(chain % 10) as f32 * 8.0, 20.0, (chain / 10) as f32 * 8.0];
            let mut above = 0;
            for link in 0..12 {
                let along = 0.5 * (link + 1) as f32;
                let at = [
                    top[0] + along * lean.sin(),
                    top[1] - along * lean.cos(),
                    top[2],
                ];
                let mut ball = Body3d::rolling_sphere(at, 0.2);
                ball.gravity_scale = 1.0;
                let id = world.spawn("ball".into(), [0.0; 2], [0.0; 2]).unwrap();
                world.insert_component(id, BODY_COMPONENT, ball).unwrap();
                let up = [-0.5 * lean.sin(), 0.5 * lean.cos(), 0.0];
                let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
                let joint = Joint3d {
                    a: id,
                    b: above,
                    angular: [joint3d::Motion::Free; 3],
                    anchor_a: up,
                    anchor_b: if link == 0 { top } else { [0.0; 3] },
                    ..Default::default()
                };
                joint3d::attach(&mut world, owner, joint).unwrap();
                above = id;
                balls.push(id);
            }
        }
        let mut times: Vec<f64> = Vec::new();
        for _ in 0..300 {
            let begin = Instant::now();
            world.step(1).unwrap();
            times.push(begin.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        let sum: f64 = balls
            .iter()
            .flat_map(|id| bodies.get(*id).unwrap().position)
            .map(f64::from)
            .sum();
        println!(
            "lean {lean}: median {:.2} ms, worst {:.2} ms, places {sum:.3}",
            times[150], times[299]
        );
    }
}
