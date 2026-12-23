//! Boxes that lie and slide.
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

const DT: f32 = 1.0 / 60.0;

fn world() -> World {
    let mut world = World::default();
    axiom_physics::initialize(&mut world).unwrap();
    world
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn run(world: &mut World, steps: u32) {
    for _ in 0..steps {
        world.step(1).unwrap();
    }
}

fn body(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

fn floor(width: f32) -> Body3d {
    Body3d::fixed([0.0, -0.1, 0.0], [width / 2.0, 0.1, width / 2.0])
}

#[test]
fn weak_forces_move_a_lying_box() {
    for force in [0.05, 0.5, 1.0, 1.3] {
        for late in [0, 120] {
            let mut world = world();
            add(
                &mut world,
                Body3d {
                    friction: 0.0,
                    ..floor(100.0)
                },
            );
            let id = add(
                &mut world,
                Body3d {
                    friction: 0.0,
                    ..Body3d::rotating_box([0.0, 0.3, 0.0], [0.3; 3])
                },
            );
            run(&mut world, late);
            for _ in 0..300 {
                let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
                let body = bodies.unwrap().get_mut(id).unwrap();
                body.apply_impulse_at(Vec3::X * force * DT, Vec3::from_array(body.position));
                world.step(1).unwrap();
            }
            let x = body(&world, id).position[0];
            let expected = force * 12.5;
            assert!(
                (x - expected).abs() < expected * 0.03,
                "force {force} after {late}: {x} m instead of {expected}"
            );
        }
    }
}

#[test]
fn stacks_stay_where_they_are_for_minutes() {
    let mut world = world();
    add(&mut world, floor(20.0));
    let ids: Vec<u32> = (0..6)
        .map(|at| {
            add(
                &mut world,
                Body3d::rotating_box([at as f32 * 0.02, 0.3 + 0.6 * at as f32, 0.0], [0.3; 3]),
            )
        })
        .collect();
    run(&mut world, 60);
    let before: Vec<_> = ids.iter().map(|&id| body(&world, id).position).collect();
    run(&mut world, 60 * 120);
    for (id, before) in ids.iter().zip(before) {
        let moved = Vec3::from_array(body(&world, *id).position).distance(Vec3::from_array(before));
        assert!(moved < 0.005, "{moved}");
    }
}

/// How far a box goes down a slope in 5 seconds.
fn slide(degrees: f32, friction: f32) -> f32 {
    let turn = Quat::from_rotation_z(-degrees.to_radians());
    let mut world = world();
    let slope = Body3d::fixed_oriented_box([0.0; 3], [50.0, 0.5, 5.0], turn.to_array()).unwrap();
    add(&mut world, Body3d { friction, ..slope });
    let mut cube = Body3d::rotating_box((turn * Vec3::new(-30.0, 0.8, 0.0)).to_array(), [0.3; 3]);
    cube.friction = friction;
    cube.angular.as_mut().unwrap().orientation = turn.to_array();
    let id = add(&mut world, cube);
    run(&mut world, 300);
    (turn.conjugate() * Vec3::from_array(body(&world, id).position)).x + 30.0
}

#[test]
fn friction_holds_boxes_on_slopes_it_can_hold() {
    for (degrees, friction) in [(25.0, 1.0), (40.0, 1.0), (25.0, 0.6), (10.0, 0.3)] {
        let way = slide(degrees, friction);
        assert!(
            way.abs() < 0.01,
            "{degrees}° with friction {friction}: {way} m"
        );
    }
    // Steeper than that they slide as they should.
    let (sin, cos) = 40.0f32.to_radians().sin_cos();
    let expected = 9.81 * (sin - 0.5 * cos) * 12.5;
    let way = slide(40.0, 0.5);
    assert!(
        (way - expected).abs() < expected * 0.05,
        "{way} instead of {expected}"
    );
}
