//! Boxes that lie, slide, hang together on joints and fall fast.
use axiom_physics::joint3d::{self, Joint3d, Motion};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

const DT: f32 = 1.0 / 60.0;

fn world() -> World {
    let mut world = World::default();
    axiom_physics::initialize(&mut world).unwrap();
    joint3d::initialize(&mut world).unwrap();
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

fn spin(body: &Body3d) -> f32 {
    Vec3::from_array(body.angular.unwrap().velocity).length()
}

fn floor(width: f32) -> Body3d {
    Body3d::fixed([0.0, -0.1, 0.0], [width / 2.0, 0.1, width / 2.0])
}

/// The joints objects have, with the settings they start with.
fn kinds() -> Vec<(&'static str, Joint3d)> {
    let joint = Joint3d::default();
    let radians = f32::to_radians;
    vec![
        (
            "fixed",
            Joint3d {
                angular: [Motion::Locked; 3],
                ..joint
            },
        ),
        (
            "hinge",
            Joint3d {
                angular: [Motion::Free, Motion::Locked, Motion::Locked],
                ..joint
            },
        ),
        (
            "character",
            Joint3d {
                angular: [Motion::Limited; 3],
                twist_low: radians(-20.0),
                twist_high: radians(70.0),
                swing_y: radians(40.0),
                swing_z: radians(40.0),
                ..joint
            },
        ),
    ]
}

/// Two boxes of half a metre, one over the other, held together.
fn pair(world: &mut World, joint: Joint3d, x: f32, upper: f32) -> [u32; 2] {
    let cube = |y: f32| {
        let mut cube = Body3d::rotating_box([x, y, x], [0.25; 3]);
        cube.angular_damping = 0.2;
        cube
    };
    let (a, b) = (add(world, cube(upper)), add(world, cube(upper - 0.7)));
    let joint = Joint3d {
        a,
        b,
        anchor_a: [0.0; 3],
        anchor_b: [0.0, 0.7, 0.0],
        ..joint
    };
    let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
    joint3d::attach(world, owner, joint).unwrap();
    [a, b]
}

#[test]
fn joined_boxes_lie_down_and_calm() {
    for (kind, joint) in kinds() {
        for (width, x, upper) in [(17.0, 1.0, 2.7), (6.0, 1.0, 1.9), (17.0, 0.0, 1.2)] {
            let mut world = world();
            add(&mut world, floor(width));
            let ids = pair(&mut world, joint, x, upper);
            run(&mut world, 60 * 6);
            let before = ids.map(|id| body(&world, id));
            run(&mut world, 60 * 2);
            for (before, id) in before.iter().zip(ids) {
                let now = body(&world, id);
                let place = Vec3::from_array(now.position);
                let moved = place.distance(Vec3::from_array(before.position));
                assert!(
                    place.y > 0.22,
                    "{kind} on {width} m from {upper}: in the floor, {place}"
                );
                assert!(
                    (place.x - x).abs() < 1.0 && (place.z - x).abs() < 1.0,
                    "{kind}: crept away, {place}"
                );
                assert!(
                    spin(&now) < 0.1 && moved < 0.05,
                    "{kind} from {upper}: spins {} moved {moved}",
                    spin(&now)
                );
            }
        }
    }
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

#[test]
fn fast_boxes_do_not_pass_through_floors() {
    for speed in [30.0, 40.0, 60.0, 150.0] {
        for turned in [0.0, 0.6] {
            for height in [1.0, 2.0] {
                let mut world = world();
                add(
                    &mut world,
                    Body3d::fixed([0.0, -height / 2.0, 0.0], [200.0, height / 2.0, 200.0]),
                );
                let mut cube = Body3d::rotating_box([0.3, 5.0, 0.2], [0.2; 3]);
                cube.velocity = [0.0, -speed, 0.0];
                cube.angular.as_mut().unwrap().orientation =
                    Quat::from_rotation_x(turned).to_array();
                let id = add(&mut world, cube);
                let plain = add(
                    &mut world,
                    Body3d {
                        angular: None,
                        position: [4.0, 5.0, 0.0],
                        ..cube
                    },
                );
                for _ in 0..600 {
                    world.step(1).unwrap();
                    for id in [id, plain] {
                        let y = body(&world, id).position[1];
                        assert!(y > 0.0, "{speed} m/s turned {turned}: {y}");
                    }
                }
                let y = body(&world, id).position[1];
                // The fastest one still tumbles about.
                assert!(
                    (y - 0.2).abs() < 0.03 || speed > 100.0,
                    "{speed} m/s turned {turned}: {y}"
                );
            }
        }
    }
}

/// A slope of triangles: 20×8 m, 20 cells along.
fn mesh_slope(world: &mut World, degrees: f32) -> u32 {
    use axiom_physics::shapes::{self, MeshShape, TriMesh, MESH_COMPONENT};
    shapes::initialize(world).unwrap();
    let turn = Quat::from_rotation_z(-degrees.to_radians());
    let half = Vec3::new(10.0, 0.2, 4.0);
    let corner = |index: usize| {
        let sign = |bit: usize| if index & bit == 0 { -1.0 } else { 1.0 };
        turn * (half * Vec3::new(sign(1), sign(2), sign(4)))
    };
    let vertices: Vec<[f32; 3]> = (0..8).map(|index| corner(index).to_array()).collect();
    let quads = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let triangles = quads
        .iter()
        .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
        .collect();
    let id = world.spawn("slope".into(), [0.0; 2], [0.0; 2]).unwrap();
    let mesh = TriMesh::new(vertices, triangles, false).unwrap();
    world
        .insert_component(id, MESH_COMPONENT, MeshShape(std::sync::Arc::new(mesh)))
        .unwrap();
    let mut slope = Body3d::fixed([0.0; 3], [10.0, 10.0, 4.0]);
    slope.shape = axiom_physics::ColliderShape::Mesh;
    slope.mesh = id;
    slope.friction = 1.0;
    world.insert_component(id, BODY_COMPONENT, slope).unwrap();
    id
}

/// A box on a slope, both with the friction: how far it is after 1 second
/// and after 6, along the slope.
fn ride(meshed: bool, degrees: f32, friction: f32, aligned: bool, rotates: bool) -> [f32; 2] {
    let turn = Quat::from_rotation_z(-degrees.to_radians());
    let mut world = world();
    if meshed {
        let id = mesh_slope(&mut world, degrees);
        let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
        bodies.unwrap().get_mut(id).unwrap().friction = friction;
    } else {
        let half = [10.0, 0.2, 4.0];
        let slope = Body3d::fixed_oriented_box([0.0; 3], half, turn.to_array()).unwrap();
        add(&mut world, Body3d { friction, ..slope });
    }
    // Just over the slope: aligned with it, or upright as it was made.
    let radians = degrees.to_radians();
    let lift = if aligned {
        0.3
    } else {
        0.3 * (radians.sin() + radians.cos())
    };
    let mut cube = Body3d::rotating_box(
        (turn * Vec3::new(-8.0, 0.21 + lift, 0.1)).to_array(),
        [0.3; 3],
    );
    (cube.friction, cube.restitution) = (friction, 0.0);
    if aligned {
        cube.angular.as_mut().unwrap().orientation = turn.to_array();
    }
    if !rotates {
        cube.locks = axiom_physics::lock::ALL_ROTATION;
        if !aligned {
            cube.angular = None;
        }
    }
    let id = add(&mut world, cube);
    [60, 300].map(|steps| {
        run(&mut world, steps);
        (turn.conjugate() * Vec3::from_array(body(&world, id).position)).x + 8.0
    })
}

#[test]
fn boxes_stand_and_slide_on_slopes_as_friction_says() {
    for meshed in [true, false] {
        for (aligned, rotates) in [(true, true), (true, false), (false, true), (false, false)] {
            for degrees in [15.0, 25.0, 35.0, 40.0] {
                let [early, late] = ride(meshed, degrees, 1.0, aligned, rotates);
                let what =
                    format!("mesh {meshed}, {degrees}°, aligned {aligned}, rotates {rotates}");
                assert!(
                    (late - early).abs() < 0.001 || degrees > 30.0,
                    "{what}: creeps {early} {late}"
                );
                if aligned || !rotates {
                    assert!(late.abs() < 0.01, "{what}: {late} m");
                } else if degrees < 30.0 {
                    // It only turns onto its side.
                    assert!(late.abs() < 0.3, "{what}: {late} m");
                } else {
                    // Steeper, a box put upright rolls on: what is left of
                    // its fall after a side has hit the slope, a sixteenth,
                    // is more than it takes to turn over the next edge.
                    assert!(late > 1.0, "{what}: {late} m");
                }
            }
        }
        for rotates in [true, false] {
            // Too steep for its friction: as fast as it should.
            for (degrees, friction) in [(25.0f32, 0.3), (40.0, 0.5)] {
                let [way, _] = ride(meshed, degrees, friction, true, rotates);
                let (sin, cos) = degrees.to_radians().sin_cos();
                let expected = 9.81 * (sin - friction * cos) * 0.5;
                assert!((way - expected).abs() < expected * 0.05, "mesh {meshed} {degrees}° friction {friction} rotates {rotates}: {way} of {expected}");
            }
        }
    }
}
