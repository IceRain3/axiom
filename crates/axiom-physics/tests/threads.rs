//! Heaps are solved on several threads: how many there are, and how busy, is
//! not to be seen in the result.
use axiom_physics::joint3d::{self, Joint3d, Motion};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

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
}

/// Layers of 12 by 12 boxes askew, near enough to be one large heap at once.
fn heap(count: usize) -> World {
    let mut world = world();
    add(
        &mut world,
        Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]),
    );
    let mut dice = Dice(7);
    for at in 0..count {
        let (layer, place) = (at / 144, at % 144);
        let mut body = Body3d::rotating_box(
            [
                ((place % 12) as f32 - 5.5) * 1.02 + dice.next() * 0.1,
                0.5 + layer as f32 * 1.02,
                ((place / 12) as f32 - 5.5) * 1.02 + dice.next() * 0.1,
            ],
            [0.5; 3],
        );
        let turn = Quat::from_rotation_y((dice.next() - 0.5) * 0.3);
        body.angular.as_mut().unwrap().orientation = turn.to_array();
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

/// Where everything is after some steps, to the last bit.
fn end(make: fn(usize) -> World, (count, steps): (usize, u32), threads: usize) -> Vec<[u32; 6]> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
    pool.build().unwrap().install(|| {
        let mut world = make(count);
        world.step(steps).unwrap();
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        let bits = |body: &Body3d| {
            let [x, y, z] = body.position.map(f32::to_bits);
            let [vx, vy, vz] = body.velocity.map(f32::to_bits);
            [x, y, z, vx, vy, vz]
        };
        bodies.values().iter().map(bits).collect()
    })
}

#[test]
fn a_heap_falls_the_same_on_any_number_of_threads() {
    let alone = end(heap, (432, 40), 1);
    for threads in [2, 3, 4, 4, 9] {
        assert!(alone == end(heap, (432, 40), threads), "{threads} threads");
    }
}

#[test]
fn ragdolls_fall_the_same_on_any_number_of_threads() {
    let alone = end(crowd, (50, 90), 1);
    for threads in [2, 4, 4] {
        assert!(alone == end(crowd, (50, 90), threads), "{threads} threads");
    }
}
