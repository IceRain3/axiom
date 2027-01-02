//! What boxes that fall into a tray and ragdolls that fall on each other
//! cost. A measurement: `cargo test --release -p axiom-physics --test
//! fall_cost -- --ignored --nocapture`; FALL names a scene.
use axiom_physics::joint3d::{self, Joint3d, Motion};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};
use std::time::Instant;

fn world() -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    joint3d::initialize(&mut world).unwrap();
    world
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

/// Numbers that look random, the same each time.
struct Dice(u32);

impl Dice {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }

    fn turn(&mut self) -> Quat {
        let axis = Vec3::new(self.next() - 0.5, self.next() - 0.5, self.next() - 0.5);
        Quat::from_axis_angle(axis.normalize_or(Vec3::Y), self.next() * 6.0)
    }
}

/// Boxes in layers of 8 by 8 over a tray of 24 by 24 metres.
fn tray(count: usize) -> World {
    let mut world = world();
    add(
        &mut world,
        Body3d::fixed([0.0, -0.5, 0.0], [12.0, 0.5, 12.0]),
    );
    for (x, z) in [(12.5, 0.0), (-12.5, 0.0), (0.0, 12.5), (0.0, -12.5)] {
        let half = if x == 0.0 {
            [13.0, 30.0, 0.5]
        } else {
            [0.5, 30.0, 13.0]
        };
        add(&mut world, Body3d::fixed([x, 29.0, z], half));
    }
    let mut dice = Dice(7);
    for at in 0..count {
        let (layer, place) = (at / 64, at % 64);
        let mut body = Body3d::rotating_box(
            [
                ((place % 8) as f32 - 3.5) * 1.6,
                3.0 + layer as f32 * 1.6,
                ((place / 8) as f32 - 3.5) * 1.6,
            ],
            [0.5; 3],
        );
        body.angular.as_mut().unwrap().orientation = dice.turn().to_array();
        add(&mut world, body);
    }
    world
}

/// Ragdolls of eleven capsules, five by five in layers.
fn crowd(count: usize) -> World {
    let mut world = world();
    add(
        &mut world,
        Body3d::fixed([0.0, -0.5, 0.0], [50.0, 0.5, 50.0]),
    );
    for at in 0..count {
        let (layer, place) = (at / 25, at % 25);
        let origin = Vec3::new(
            ((place % 5) as f32 - 2.0) * 2.2,
            1.5 + layer as f32 * 2.6,
            ((place / 5) as f32 - 2.0) * 2.2,
        );
        let mut part = |[x, y]: [f32; 2], radius: f32, half: f32| {
            let mut body = Body3d::rotating_box(
                (origin + Vec3::new(x, y, 0.0)).to_array(),
                [radius, half, radius],
            );
            body.shape = ColliderShape::Capsule;
            body.inverse_mass = 0.2;
            add(&mut world, body)
        };
        let hips = part([0.0, 0.0], 0.13, 0.17);
        let chest = part([0.0, 0.42], 0.15, 0.22);
        let head = part([0.0, 0.82], 0.11, 0.14);
        let mut joints = vec![(hips, chest, [0.0, 0.19]), (chest, head, [0.0, 0.66])];
        for side in [-1.0, 1.0] {
            let arm = part([side * 0.28, 0.42], 0.05, 0.15);
            let hand = part([side * 0.28, 0.1], 0.045, 0.15);
            let thigh = part([side * 0.1, -0.4], 0.07, 0.21);
            let shin = part([side * 0.1, -0.84], 0.06, 0.21);
            joints.extend([
                (chest, arm, [side * 0.28, 0.58]),
                (arm, hand, [side * 0.28, 0.26]),
                (hips, thigh, [side * 0.1, -0.18]),
                (thigh, shin, [side * 0.1, -0.62]),
            ]);
        }
        let limit = 40f32.to_radians();
        for (a, b, [x, y]) in joints {
            let anchor = origin + Vec3::new(x, y, 0.0);
            let place = |world: &World, id: u32| {
                let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
                (anchor - Vec3::from_array(bodies.get(id).unwrap().position)).to_array()
            };
            let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
            let joint = Joint3d {
                a,
                b,
                anchor_a: place(&world, a),
                anchor_b: place(&world, b),
                angular: [Motion::Limited; 3],
                twist_low: -limit,
                twist_high: limit,
                swing_y: limit,
                swing_z: limit,
                ..Default::default()
            };
            joint3d::attach(&mut world, owner, joint).unwrap();
        }
    }
    world
}

#[test]
#[ignore = "a measurement"]
fn falling() {
    let only = std::env::var("FALL").ok();
    for (name, count, make) in [
        ("boxes", 500, tray as fn(usize) -> World),
        ("boxes", 1000, tray),
        ("boxes", 2000, tray),
        ("boxes", 5000, tray),
        ("dolls", 10, crowd),
        ("dolls", 50, crowd),
        ("dolls", 100, crowd),
    ] {
        let name = format!("{name}{count}");
        if only
            .as_ref()
            .is_some_and(|only| !only.split(',').any(|own| own == name))
        {
            continue;
        }
        let mut world = make(count);
        let ticks = if count == 5000 { 120 } else { 300 };
        let mut spans = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            world.step(ticks / 5).unwrap();
            spans.push(start.elapsed().as_secs_f64() * 1000.0 / (ticks / 5) as f64);
        }
        let all = spans.iter().sum::<f64>() / spans.len() as f64;
        let spans: Vec<String> = spans.iter().map(|span| format!("{span:.2}")).collect();
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        let high = bodies
            .values()
            .iter()
            .filter(|body| body.inverse_mass > 0.0);
        let high = high.map(|body| body.position[1]).fold(0.0, f32::max);
        println!(
            "{name}: {all:.2} ms a tick ({}), {high:.2} m high",
            spans.join(", ")
        );
    }
}
