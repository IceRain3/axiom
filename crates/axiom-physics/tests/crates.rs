//! Turning boxes lying on boxes: where they come to rest, and that they do.
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{EulerRot, Quat, Vec3};

fn world() -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    world
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn run(world: &mut World, ticks: usize) {
    for _ in 0..ticks {
        world.step(1).unwrap();
    }
}

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

fn turned(position: Vec3, half: [f32; 3], turn: Quat) -> Body3d {
    let mut body = Body3d::rotating_box(position.to_array(), half);
    body.angular.as_mut().unwrap().orientation = turn.to_array();
    body
}

/// Lies on one of its faces, its centre `height` above 0, and rests.
fn assert_lies(body: &Body3d, height: f32, what: &str) {
    let q = body.orientation();
    let flat = [Vec3::X, Vec3::Y, Vec3::Z]
        .map(|axis| (q * axis).y.abs())
        .into_iter()
        .fold(0.0, f32::max);
    let speed = Vec3::from_array(body.velocity).length();
    let spin = Vec3::from_array(body.angular.unwrap().velocity).length();
    assert!(
        (body.position[1] - height).abs() < 0.02 && flat > 0.999 && speed < 0.05 && spin < 0.05,
        "{what}: y {} instead of {height}, flat {flat}, speed {speed}, spin {spin}",
        body.position[1]
    );
}

#[test]
fn a_box_off_the_centre_lies_on_a_box_of_any_size() {
    for (size, shifts) in [
        (2.0, vec![0.0, 0.3, 0.5, 0.65]),
        (3.0, vec![0.6]),
        (4.0, vec![1.2]),
        (17.0, vec![0.0, 0.5, 3.0, 7.9]),
        (200.0, vec![0.0, 3.0, 60.0]),
    ] {
        for thick in [0.2, 2.0] {
            for &shift in &shifts {
                for spinning_floor in [false, true] {
                    let mut world = world();
                    let half = [size / 2.0, thick / 2.0, size / 2.0];
                    let mut floor = Body3d::fixed([0.0, -thick / 2.0, 0.0], half);
                    if spinning_floor {
                        floor.angular = Some(Default::default());
                    }
                    add(&mut world, floor);
                    let at = Vec3::new(shift, 1.0, shift * 0.5);
                    let id = add(&mut world, turned(at, [0.3; 3], Quat::IDENTITY));
                    run(&mut world, 150);
                    let body = get(&world, id);
                    let what = format!("floor {size}×{thick}, {shift} off");
                    assert_lies(&body, 0.3, &what);
                    let slid = Vec3::from_array(body.position) - at;
                    assert!(slid.x.hypot(slid.z) < 0.05, "{what}: slid by {slid}");
                }
            }
        }
    }
}

#[test]
fn turned_boxes_tip_over_and_lie_down() {
    for (index, turn) in [
        Quat::from_rotation_y(0.7),
        Quat::from_rotation_z(0.4),
        Quat::from_rotation_x(-0.6),
        Quat::from_euler(EulerRot::YXZ, 0.5, 0.6, 0.3),
        Quat::from_euler(EulerRot::YXZ, 1.9, -0.9, 0.7),
    ]
    .into_iter()
    .enumerate()
    {
        for floor_turn in [0.0, 0.5] {
            let mut world = world();
            let floor = Body3d::fixed_oriented_box(
                [0.0, -0.5, 0.0],
                [8.5, 0.5, 8.5],
                Quat::from_rotation_y(floor_turn).to_array(),
            );
            add(&mut world, floor.unwrap());
            let id = add(
                &mut world,
                turned(Vec3::new(3.0, 1.5, -2.0), [0.3; 3], turn),
            );
            run(&mut world, 300);
            assert_lies(
                &get(&world, id),
                0.3,
                &format!("turn {index}, floor {floor_turn}"),
            );
        }
    }
}

#[test]
fn a_box_past_the_edge_falls_off_and_one_on_a_slope_slides_or_holds() {
    let mut world_ = world();
    add(
        &mut world_,
        Body3d::fixed([0.0, -0.1, 0.0], [1.0, 0.1, 1.0]),
    );
    let id = add(
        &mut world_,
        turned(Vec3::new(1.15, 0.5, 0.0), [0.3; 3], Quat::IDENTITY),
    );
    run(&mut world_, 180);
    let body = get(&world_, id);
    assert!(body.position[1] < -3.0, "tips over the edge: {body:?}");
    // A slope of 20°: friction 0.6 holds, 0.1 does not.
    for (friction, slides) in [(0.6, false), (0.1, true)] {
        let tilt = Quat::from_rotation_z(-20f32.to_radians());
        let mut world = world();
        let mut slope =
            Body3d::fixed_oriented_box([0.0; 3], [10.0, 0.5, 4.0], tilt.to_array()).unwrap();
        slope.friction = friction;
        add(&mut world, slope);
        let start = tilt * Vec3::new(-4.0, 0.81, 0.0);
        let mut crate_ = turned(start, [0.3; 3], tilt);
        crate_.friction = friction;
        let id = add(&mut world, crate_);
        run(&mut world, 120);
        let body = get(&world, id);
        let moved = Vec3::from_array(body.position).distance(start);
        assert_eq!(moved > 1.0, slides, "friction {friction}: moved {moved}");
        let up = (tilt.inverse() * Vec3::from_array(body.position)).y;
        assert!((up - 0.8).abs() < 0.03, "stays on the slope: {up}");
    }
}

#[test]
fn a_pair_on_a_joint_lands_and_a_bouncy_box_bounces() {
    use axiom_physics::joint3d::{self, Joint3d};
    let mut world_ = world();
    joint3d::initialize(&mut world_).unwrap();
    add(
        &mut world_,
        Body3d::fixed([0.0, -0.1, 0.0], [8.0, 0.1, 8.0]),
    );
    let a = add(
        &mut world_,
        turned(Vec3::new(3.0, 1.0, 0.0), [0.3; 3], Quat::IDENTITY),
    );
    let b = add(
        &mut world_,
        turned(Vec3::new(3.7, 1.0, 0.0), [0.3; 3], Quat::IDENTITY),
    );
    let owner = world_.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
    let joint = Joint3d {
        a,
        b,
        anchor_a: [0.35, 0.0, 0.0],
        anchor_b: [-0.35, 0.0, 0.0],
        ..Default::default()
    };
    joint3d::attach(&mut world_, owner, joint).unwrap();
    run(&mut world_, 300);
    for id in [a, b] {
        assert_lies(&get(&world_, id), 0.3, "joined");
    }
    let mut world = world();
    let mut floor = Body3d::fixed([0.0, -0.1, 0.0], [8.0, 0.1, 8.0]);
    floor.restitution = 0.8;
    add(&mut world, floor);
    let mut ball = turned(Vec3::new(3.0, 2.3, 0.0), [0.3; 3], Quat::IDENTITY);
    ball.restitution = 0.8;
    let id = add(&mut world, ball);
    let mut highest = 0.0f32;
    for tick in 0..110 {
        run(&mut world, 1);
        if tick > 45 {
            highest = highest.max(get(&world, id).position[1]);
        }
    }
    // 2 m of falling give 0.8² of it back.
    assert!((1.3..1.9).contains(&highest), "bounced to {highest}");
}

#[test]
fn a_table_of_several_boxes_stands_on_a_box() {
    let mut world = world();
    add(&mut world, Body3d::fixed([0.0, -0.1, 0.0], [8.0, 0.1, 8.0]));
    let top = Vec3::new(4.0, 1.3, 1.0);
    let table = add(&mut world, turned(top, [0.8, 0.05, 0.5], Quat::IDENTITY));
    for (x, z) in [(-0.7, -0.4), (0.7, -0.4), (-0.7, 0.4), (0.7, 0.4)] {
        let at = top + Vec3::new(x, -0.55, z);
        let leg = add(&mut world, Body3d::fixed(at.to_array(), [0.05, 0.5, 0.05]));
        axiom_physics::parts::attach(&mut world, leg, table).unwrap();
    }
    run(&mut world, 300);
    assert_lies(&get(&world, table), 1.05, "table");
}

#[test]
fn stacks_of_turning_boxes_stand() {
    let mut world = world();
    add(&mut world, Body3d::fixed([0.0, -0.5, 0.0], [8.0, 0.5, 8.0]));
    let mut ids = Vec::new();
    for level in 0..8 {
        let at = Vec3::new(
            2.0 + (level % 2) as f32 * 0.05,
            0.3 + level as f32 * 0.605,
            1.0,
        );
        let turn = Quat::from_rotation_y(level as f32 * 0.1);
        ids.push(add(&mut world, turned(at, [0.3; 3], turn)));
    }
    // A minute: slow creeping would show.
    run(&mut world, 3600);
    for (level, id) in ids.into_iter().enumerate() {
        let body = get(&world, id);
        let height = 0.3 + level as f32 * 0.6;
        let side = (body.position[0] - 2.0).hypot(body.position[2] - 1.0);
        assert!(
            (body.position[1] - height).abs() < 0.03 && side < 0.12,
            "level {level}: {:?}",
            body.position
        );
        let q = body.orientation() * Vec3::Y;
        assert!(q.y > 0.999, "level {level} leans: {q}");
    }
}
