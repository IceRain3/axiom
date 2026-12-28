//! What ragdolls and chains cost, and how they come to rest. The numbers:
//! `cargo test --release -p axiom-physics --test ragdolls -- --ignored
//! --nocapture`.
use axiom_physics::joint3d::{self, Drive, Joint3d, Motion};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};
use std::time::Instant;

fn world() -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    joint3d::initialize(&mut world).unwrap();
    add(
        &mut world,
        Body3d::fixed([0.0, -0.5, 0.0], [100.0, 0.5, 100.0]),
    );
    world
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

/// Join `a` to `b` at a point of the world, `axis` being the twist.
fn join(world: &mut World, a: u32, b: u32, at: Vec3, axis: Vec3, like: Joint3d) -> u32 {
    let side = axis.any_orthonormal_vector();
    let frame = Quat::from_mat3(&glam::Mat3::from_cols(axis, side, axis.cross(side)));
    let own = |id: u32| {
        if id == 0 {
            return (at.to_array(), frame.to_array());
        }
        let body = get(world, id);
        let back = body.orientation().conjugate();
        let place = back * (at - Vec3::from_array(body.position));
        (place.to_array(), (back * frame).to_array())
    };
    let ((anchor_a, frame_a), (anchor_b, frame_b)) = (own(a), own(b));
    let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
    let joint = Joint3d {
        a,
        b,
        anchor_a,
        anchor_b,
        frame_a,
        frame_b,
        ..like
    };
    joint3d::attach(world, owner, joint).unwrap();
    owner
}

/// The limits a new Character Joint has.
fn character() -> Joint3d {
    Joint3d {
        angular: [Motion::Limited; 3],
        twist_low: -20f32.to_radians(),
        twist_high: 70f32.to_radians(),
        swing_y: 40f32.to_radians(),
        swing_z: 0.0,
        ..Default::default()
    }
}

/// Thirteen bodies: a trunk of three, a head, arms and legs with hands and
/// feet left out.
fn ragdoll(world: &mut World, at: Vec3, turn: Quat) -> Vec<u32> {
    let mut parts: Vec<u32> = Vec::new();
    let mut part = |world: &mut World, place: Vec3, half: Vec3, round: bool| {
        let mut body = Body3d::rotating_box((at + turn * place).to_array(), half.to_array());
        body.angular.as_mut().unwrap().orientation = turn.to_array();
        body.angular_damping = 0.05;
        body.inverse_mass = 1.0 / (half.x * half.y * half.z * 8000.0).clamp(0.5, 20.0);
        if round {
            body.shape = ColliderShape::Capsule;
        }
        parts.push(add(world, body));
    };
    part(
        world,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.16, 0.1, 0.1),
        false,
    );
    part(
        world,
        Vec3::new(0.0, 1.25, 0.0),
        Vec3::new(0.15, 0.12, 0.1),
        false,
    );
    part(
        world,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(0.18, 0.12, 0.1),
        false,
    );
    part(
        world,
        Vec3::new(0.0, 1.78, 0.0),
        Vec3::new(0.1, 0.13, 0.1),
        true,
    );
    for side in [-1.0, 1.0] {
        part(
            world,
            Vec3::new(side * 0.25, 1.4, 0.0),
            Vec3::new(0.05, 0.16, 0.05),
            true,
        );
        part(
            world,
            Vec3::new(side * 0.25, 1.1, 0.0),
            Vec3::new(0.045, 0.15, 0.045),
            true,
        );
        part(
            world,
            Vec3::new(side * 0.1, 0.7, 0.0),
            Vec3::new(0.07, 0.21, 0.07),
            true,
        );
        part(
            world,
            Vec3::new(side * 0.1, 0.28, 0.0),
            Vec3::new(0.06, 0.21, 0.06),
            true,
        );
    }
    part(
        world,
        Vec3::new(0.0, 2.05, 0.0),
        Vec3::new(0.12, 0.08, 0.12),
        false,
    );
    let ids = parts;
    for (a, b, y, x) in [
        (1, 0, 1.12, 0.0),
        (2, 1, 1.38, 0.0),
        (3, 2, 1.64, 0.0),
        (4, 2, 1.55, -0.25),
        (5, 4, 1.25, -0.25),
        (6, 0, 0.91, -0.1),
        (7, 6, 0.49, -0.1),
        (8, 2, 1.55, 0.25),
        (9, 8, 1.25, 0.25),
        (10, 0, 0.91, 0.1),
        (11, 10, 0.49, 0.1),
        (12, 3, 1.93, 0.0),
    ] {
        let place = at + turn * Vec3::new(x, y, 0.0);
        join(world, ids[a], ids[b], place, turn * Vec3::X, character());
    }
    ids
}

fn ragdolls(count: usize) -> (World, Vec<u32>) {
    let mut world = world();
    let mut all = Vec::new();
    for at in 0..count {
        let place = Vec3::new((at % 5) as f32 * 3.0, 0.5, (at / 5) as f32 * 3.0);
        let turn = Quat::from_rotation_y(at as f32) * Quat::from_rotation_x(0.3 + at as f32 * 0.1);
        all.extend(ragdoll(&mut world, place, turn));
    }
    (world, all)
}

/// Chains of twelve: boxes that fall on the floor, or balls that swing.
fn chains(count: usize, hang: bool) -> (World, Vec<u32>) {
    let mut world = world();
    let mut all = Vec::new();
    let free = Joint3d {
        angular: [Motion::Free; 3],
        ..Default::default()
    };
    for chain in 0..count {
        let start = Vec3::new(
            (chain % 10) as f32 * 8.0,
            if hang { 10.0 } else { 1.0 },
            (chain / 10) as f32 * 3.0,
        );
        let mut before = 0;
        for link in 0..12 {
            let at = start + Vec3::X * (link as f32 * 0.5 + 0.25);
            let body = if hang {
                Body3d::rolling_sphere(at.to_array(), 0.15)
            } else {
                Body3d::rotating_box(at.to_array(), [0.2, 0.1, 0.1])
            };
            let id = add(&mut world, body);
            if before != 0 || hang {
                let point = at - Vec3::X * 0.25;
                join(&mut world, id, before, point, Vec3::X, free);
            }
            before = id;
            all.push(id);
        }
    }
    (world, all)
}

/// The fastest of the bodies, moving or turning.
fn fastest(world: &World, ids: &[u32]) -> (f32, f32) {
    ids.iter().fold((0.0, 0.0), |(speed, spin), id| {
        let body = get(world, *id);
        let turning = Vec3::from_array(body.angular.unwrap().velocity).length();
        let moving = Vec3::from_array(body.velocity).length();
        (moving.max(speed), turning.max(spin))
    })
}

#[test]
#[ignore = "a measurement"]
fn joints() {
    for (name, (mut world, ids)) in [
        ("10 ragdolls", ragdolls(10)),
        ("20 chains on the floor", chains(20, false)),
        ("20 chains that hang", chains(20, true)),
        ("60 chains that hang", chains(60, true)),
    ] {
        let mut cost = |ticks: usize| {
            let start = Instant::now();
            for _ in 0..ticks {
                world.step(1).unwrap();
            }
            start.elapsed().as_secs_f64() * 1000.0 / ticks as f64
        };
        let first = cost(120);
        cost(480);
        let later = cost(60);
        let (speed, spin) = fastest(&world, &ids);
        let asleep = ids.iter().filter(|id| get(&world, **id).rest > 30).count();
        println!("{name}: {first:.2} ms, after 10 s {later:.2} ms; fastest {speed:.4} m/s, {spin:.4} rad/s; {asleep} of {} asleep", ids.len());
    }
}

fn run(world: &mut World, ticks: u32) {
    (0..ticks).for_each(|_| world.step(1).unwrap());
}

fn asleep(world: &World, ids: &[u32]) -> usize {
    ids.iter().filter(|id| get(world, **id).rest > 30).count()
}

fn change(world: &mut World, id: u32, change: impl Fn(&mut Body3d)) {
    let mut body = get(world, id);
    change(&mut body);
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
}

#[test]
fn ragdolls_lie_still_and_wake_when_hit() {
    let (mut world, ids) = ragdolls(3);
    run(&mut world, 600);
    assert_eq!(asleep(&world, &ids), ids.len());
    let lying: Vec<_> = ids.iter().map(|id| get(&world, *id).position).collect();
    world.step(60).unwrap();
    let later: Vec<_> = ids.iter().map(|id| get(&world, *id).position).collect();
    assert_eq!(lying, later);
    // The parts are still where the joints hold them, on the floor.
    for part in &ids {
        let body = get(&world, *part);
        assert!((0.0..1.5).contains(&body.position[1]), "{body:?}");
    }
    // A hit on one hand wakes the whole of it, and none of the others.
    change(&mut world, ids[5], |body| body.velocity = [0.0, 3.0, 0.0]);
    world.step(2).unwrap();
    assert_eq!(asleep(&world, &ids), 26);
    assert!(ids[..13].iter().all(|id| get(&world, *id).rest < 30));
    run(&mut world, 900);
    assert_eq!(asleep(&world, &ids), ids.len());
}

/// Two boxes on the floor, joined; the owner of the joint.
fn joined(joint: Joint3d) -> (World, [u32; 2], u32) {
    let mut world = world();
    let ids = [0.0, 0.5].map(|x| {
        let body = Body3d::rotating_box([x, 0.2, 0.0], [0.2; 3]);
        add(&mut world, body)
    });
    let owner = join(
        &mut world,
        ids[0],
        ids[1],
        Vec3::new(0.25, 0.2, 0.0),
        Vec3::X,
        joint,
    );
    (world, ids, owner)
}

fn joint(world: &World, owner: u32) -> Joint3d {
    let joints = world
        .components()
        .column::<Joint3d>(joint3d::JOINT_COMPONENT);
    *joints.unwrap().get(owner).unwrap()
}

#[test]
fn a_changed_or_lost_joint_wakes_what_it_held() {
    let (mut world, ids, owner) = joined(Joint3d::default());
    world.step(120).unwrap();
    assert_eq!(asleep(&world, &ids), 2);
    let mut other = joint(&world, owner);
    other.angular = [Motion::Free; 3];
    world
        .insert_component(owner, joint3d::JOINT_COMPONENT, other)
        .unwrap();
    world.step(1).unwrap();
    assert_eq!(asleep(&world, &ids), 0);
    world.step(120).unwrap();
    assert_eq!(asleep(&world, &ids), 2);
    world.despawn(owner).unwrap();
    world.step(1).unwrap();
    assert_eq!(asleep(&world, &ids), 0);
    // A new joint wakes them too.
    world.step(120).unwrap();
    assert_eq!(asleep(&world, &ids), 2);
    join(
        &mut world,
        ids[0],
        ids[1],
        Vec3::new(0.25, 0.2, 0.0),
        Vec3::X,
        Joint3d::default(),
    );
    world.step(1).unwrap();
    assert_eq!(asleep(&world, &ids), 0);
}

#[test]
fn a_motor_keeps_its_bodies_awake_and_a_spring_does_not() {
    let drive = |spring, damper| Joint3d {
        angular: [Motion::Free; 3],
        angular_drive: Drive {
            spring,
            damper,
            max_force: 0.01,
        },
        ..Default::default()
    };
    let motor = Joint3d {
        target_angular_velocity: [1.0, 0.0, 0.0],
        ..drive(0.0, 1.0)
    };
    // Far too weak to turn a box that lies on its side.
    for (joint, wanted) in [(motor, 0), (drive(5.0, 1.0), 2)] {
        let (mut world, ids, _) = joined(joint);
        run(&mut world, 240);
        assert_eq!(asleep(&world, &ids), wanted);
    }
}

#[test]
fn what_hangs_on_a_moved_body_goes_with_it() {
    let mut world = world();
    let mut hook = Body3d::fixed([0.0, 5.0, 0.0], [0.1; 3]);
    let hook_at = add(&mut world, hook);
    let load = add(&mut world, Body3d::rotating_box([0.0, 4.0, 0.0], [0.2; 3]));
    let free = Joint3d {
        angular: [Motion::Free; 3],
        ..Default::default()
    };
    join(
        &mut world,
        load,
        hook_at,
        Vec3::new(0.0, 5.0, 0.0),
        Vec3::X,
        free,
    );
    world.step(120).unwrap();
    assert_eq!(asleep(&world, &[load]), 1);
    hook.position = [1.0, 5.0, 0.0];
    world
        .insert_component(hook_at, BODY_COMPONENT, hook)
        .unwrap();
    world.step(1).unwrap();
    assert_eq!(asleep(&world, &[load]), 0);
    run(&mut world, 600);
    let place = get(&world, load).position;
    assert!((place[0] - 1.0).abs() < 1.0, "{place:?}");
}

/// All it has: of motion and of height.
fn energy(world: &World, ids: &[u32]) -> f32 {
    let of = |id: &u32| {
        let body = get(world, *id);
        let spin = Vec3::from_array(body.angular.unwrap().velocity);
        let speed = Vec3::from_array(body.velocity);
        let turning = 0.4 * 0.15 * 0.15 * spin.length_squared();
        let moving = 0.5 * (speed.length_squared() + turning);
        (moving + 9.81 * (body.position[1] - 10.0)) / body.inverse_mass
    };
    ids.iter().map(of).sum()
}

/// The end of a swinging chain is as quick as a whip. It won speed from
/// nothing there, up to 60 m/s.
#[test]
fn a_swinging_chain_wins_no_speed() {
    let (mut world, ids) = chains(1, true);
    let mut most = f32::MIN;
    for _ in 0..600 {
        world.step(1).unwrap();
        most = most.max(energy(&world, &ids));
        let (speed, _) = fastest(&world, &ids);
        assert!(speed < 25.0, "{speed}");
    }
    // A fall of the whole chain by a metre is 118.
    assert!(most < 25.0, "{most}");
}

/// A thousand and more joints: there is no number that is too many.
#[test]
fn many_joints_all_hold() {
    let mut world = world();
    let mut all = Vec::new();
    for at in 0..1200 {
        let place = Vec3::new((at % 40) as f32 * 2.0, 5.0, (at / 40) as f32 * 2.0);
        let id = add(&mut world, Body3d::rotating_box(place.to_array(), [0.2; 3]));
        join(&mut world, id, 0, place, Vec3::X, Joint3d::default());
        all.push(id);
    }
    world.step(30).unwrap();
    for id in all {
        let height = get(&world, id).position[1];
        assert!((height - 5.0).abs() < 0.01, "{height}");
    }
}
