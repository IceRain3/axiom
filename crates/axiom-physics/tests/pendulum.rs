//! Joints with the anchor far from a light body, and chains.
use axiom_physics::joint3d::{self, Joint3d, Motion};
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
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

fn tie(world: &mut World, joint: Joint3d) {
    let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
    joint3d::attach(world, owner, joint).unwrap();
}

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

/// A ball let go level with its hinge: how much the arm grew at most, and
/// how high it still swings after 20 s (0 as at first, -1 not at all).
fn swing(length: f32, radius: f32, hinge: bool) -> (f32, f32) {
    let mut world = world();
    let body = add(
        &mut world,
        Body3d::rolling_sphere([length, 0.0, 0.0], radius),
    );
    let turn = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2).to_array();
    let angular = if hinge {
        [Motion::Free, Motion::Locked, Motion::Locked]
    } else {
        [Motion::Free; 3]
    };
    tie(
        &mut world,
        Joint3d {
            a: body,
            anchor_a: [-length, 0.0, 0.0],
            frame_a: turn,
            frame_b: turn,
            angular,
            ..Default::default()
        },
    );
    let (mut grown, mut highest) = (0.0f32, -length);
    for tick in 0..1440 {
        world.step(1).unwrap();
        let ball = get(&world, body);
        let anchor = Vec3::from_array(ball.position) + ball.orientation() * Vec3::X * -length;
        grown = grown.max(anchor.length());
        if tick >= 1200 {
            highest = highest.max(ball.position[1]);
        }
    }
    (grown, highest / length)
}

/// Ten links of a metre and a kilogram with a load: how long it hangs.
fn chain(load: f32) -> f32 {
    let mut world = world();
    let mut above = 0;
    for link in 0..10 {
        let at = [0.0, -0.5 - link as f32, 0.0];
        let mut body = Body3d::rotating_box(at, [0.1, 0.5, 0.1]);
        if link == 9 {
            body.inverse_mass = 1.0 / load;
        }
        let id = add(&mut world, body);
        tie(
            &mut world,
            Joint3d {
                a: id,
                b: above,
                anchor_a: [0.0, 0.5, 0.0],
                anchor_b: if above == 0 {
                    [0.0; 3]
                } else {
                    [0.0, -0.5, 0.0]
                },
                angular: [Motion::Free; 3],
                ..Default::default()
            },
        );
        above = id;
    }
    for _ in 0..600 {
        world.step(1).unwrap();
    }
    let last = get(&world, above);
    let end = Vec3::from_array(last.position) + last.orientation() * Vec3::Y * -0.5;
    end.length()
}

#[test]
fn a_far_anchor_neither_stretches_nor_stops_the_swing() {
    for hinge in [true, false] {
        for (length, radius, high) in [(2.0, 0.1, -0.5), (0.5, 0.1, -0.79), (2.0, 0.5, -0.5)] {
            let (grown, highest) = swing(length, radius, hinge);
            assert!(grown < 0.02, "{length} {radius} {hinge}: grew by {grown}");
            assert!(highest > high, "{length} {radius} {hinge}: {highest}");
            assert!(
                highest < 0.02,
                "{length} {radius} {hinge}: gained {highest}"
            );
        }
    }
}

#[test]
fn a_chain_holds_a_heavy_load() {
    for (load, most) in [(1.0, 10.02), (500.0, 10.4)] {
        let long = chain(load);
        assert!(long > 9.9 && long < most, "{load}: {long}");
    }
}

/// What a joint bears, which decides when it breaks: the weight of what
/// hangs still, and three times that at the bottom of a swing from level.
#[test]
fn a_joint_tells_the_force_it_bears() {
    for (start, wanted) in [(Vec3::NEG_Y, 1.0), (Vec3::X, 3.0)] {
        let mut world = world();
        let mut body = Body3d::rolling_sphere((start * 2.0).to_array(), 0.1);
        body.inverse_mass = 0.5;
        let body = add(&mut world, body);
        let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
        let joint = Joint3d {
            a: body,
            anchor_a: (start * -2.0).to_array(),
            angular: [Motion::Free; 3],
            ..Default::default()
        };
        joint3d::attach(&mut world, owner, joint).unwrap();
        let mut most = 0.0f32;
        for _ in 0..90 {
            world.step(1).unwrap();
            let joints = world
                .components()
                .column::<Joint3d>(joint3d::JOINT_COMPONENT);
            most = most.max(joints.unwrap().get(owner).unwrap().force);
        }
        let weight = 2.0 * 9.81;
        assert!(
            (most / weight - wanted).abs() < 0.05,
            "{start}: {}",
            most / weight
        );
    }
}
