//! Bodies of several colliders: what they lie on, and how they turn.
use axiom_physics::parts::{self, ColliderPart};
use axiom_physics::{initialize, AngularMotion, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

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

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

fn floor(world: &mut World) {
    add(world, Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]));
}

/// Without a collider of its own.
fn bare(at: [f32; 3]) -> Body3d {
    Body3d {
        shape: ColliderShape::None,
        ..Body3d::rotating_box(at, [0.5; 3])
    }
}

fn run(world: &mut World, ticks: usize) {
    for _ in 0..ticks {
        world.step(1).unwrap();
    }
}

#[test]
fn a_dumbbell_lies_on_its_ends() {
    let mut world = world();
    floor(&mut world);
    let bar = add(
        &mut world,
        Body3d::rotating_box([0.0, 2.0, 0.0], [0.6, 0.1, 0.1]),
    );
    let ends = [-1.0, 1.0].map(|x| {
        let end = add(&mut world, Body3d::fixed([x, 2.0, 0.0], [0.4; 3]));
        parts::attach(&mut world, end, bar).unwrap();
        end
    });
    run(&mut world, 300);
    let body = get(&world, bar);
    assert!((body.position[1] - 0.4).abs() < 0.02, "{body:?}");
    for (end, x) in ends.into_iter().zip([-1.0, 1.0]) {
        let end = get(&world, end).position;
        assert!(
            (end[1] - 0.4).abs() < 0.02 && (end[0] - x).abs() < 0.05,
            "{end:?}"
        );
    }
    assert!(Vec3::from_array(body.velocity).length() < 0.02);
}

#[test]
fn a_body_without_a_collider_has_those_of_its_parts_or_falls() {
    let mut world = world();
    floor(&mut world);
    let own = add(&mut world, bare([0.0, 2.0, 0.0]));
    let child = add(&mut world, Body3d::fixed([0.0, 2.0, 0.0], [0.5; 3]));
    parts::attach(&mut world, child, own).unwrap();
    let alone = add(&mut world, bare([5.0, 2.0, 0.0]));
    run(&mut world, 180);
    assert!((get(&world, own).position[1] - 0.5).abs() < 0.02);
    assert!(get(&world, alone).position[1] < -10.0);
    // It is a body for nobody else either.
    use axiom_physics::queries::{raycast, Filter, Ray};
    let at = get(&world, alone).position;
    let ray = Ray {
        origin: [at[0] - 3.0, at[1], at[2]],
        direction: [1.0, 0.0, 0.0],
        distance: 6.0,
        filter: Filter::default(),
    };
    assert_eq!(raycast(&world, ray).unwrap(), None);
    // Taken off, the child is a fixed collider and its body falls.
    parts::detach(&mut world, child).unwrap();
    run(&mut world, 60);
    assert!((get(&world, child).position[1] - 0.5).abs() < 0.02);
    assert!(get(&world, own).position[1] < -2.0);
}

#[test]
fn mass_and_inertia_are_those_of_all_colliders() {
    let mut world = world();
    // A cube of two halves is a cube.
    let mut half = bare([0.0, 0.0, 0.0]);
    half.gravity_scale = 0.0;
    half.inverse_mass = 0.5;
    let own = add(&mut world, half);
    for x in [0.75, 1.25] {
        let part = add(&mut world, Body3d::fixed([x, 0.0, 0.0], [0.25, 0.5, 0.5]));
        parts::attach(&mut world, part, own).unwrap();
    }
    // A zone weighs nothing.
    let mut zone = Body3d::fixed([-5.0, 0.0, 0.0], [2.0; 3]);
    zone.trigger = true;
    let zone = add(&mut world, zone);
    parts::attach(&mut world, zone, own).unwrap();
    world.step(1).unwrap();
    let body = get(&world, own);
    assert!(
        (body.centre_of_mass() - Vec3::X).length() < 1e-5,
        "{body:?}"
    );
    let mut whole = Body3d::rotating_box([0.0; 3], [0.5; 3]);
    whole.inverse_mass = 0.5;
    for axis in Vec3::AXES {
        let (one, other) = (
            body.inverse_inertia_vector(axis),
            whole.inverse_inertia_vector(axis),
        );
        assert!((one - other).length() < 1e-4, "{one} {other}");
    }
}

#[test]
fn a_thrown_club_turns_around_its_heavy_end() {
    let mut world = world();
    let mut club = Body3d::rotating_box([0.0; 3], [1.0, 0.05, 0.05]);
    club.gravity_scale = 0.0;
    club.velocity = [1.0, 0.0, 0.0];
    club.angular = Some(AngularMotion {
        velocity: [0.0, 0.0, 6.0],
        ..Default::default()
    });
    let club = add(&mut world, club);
    let head = add(&mut world, Body3d::fixed_sphere([1.0, 0.0, 0.0], 0.4));
    parts::attach(&mut world, head, club).unwrap();
    world.step(1).unwrap();
    let start = get(&world, club).centre_of_mass();
    assert!(start.x > 0.8, "{start}");
    for tick in 1..=240 {
        world.step(1).unwrap();
        let body = get(&world, club);
        let expected = start + Vec3::X * (tick as f32 / 60.0);
        let centre = body.centre_of_mass();
        assert!(
            (centre - expected).length() < 0.01,
            "{tick}: {centre} {expected}"
        );
        let head = Vec3::from_array(get(&world, head).position);
        let place = Vec3::from_array(body.position) + body.orientation() * Vec3::X;
        assert!((head - place).length() < 1e-4);
    }
}

#[test]
fn a_part_changes_its_body_and_its_place_in_it() {
    let mut world = world();
    floor(&mut world);
    let [one, other] = [0.0, 6.0].map(|x| add(&mut world, bare([x, 3.0, 0.0])));
    let part = add(&mut world, Body3d::fixed([0.0, 3.0, 0.0], [0.5; 3]));
    let turn = Quat::from_rotation_y(0.5);
    let link = |owner| ColliderPart {
        owner,
        position: [0.0, 0.5, 0.0],
        rotation: turn.to_array(),
    };
    parts::place(&mut world, part, link(one)).unwrap();
    assert_eq!(parts::owner(world.components(), part), one);
    parts::place(&mut world, part, link(other)).unwrap();
    run(&mut world, 120);
    assert!((get(&world, other).position[1]).abs() < 0.03);
    assert!(get(&world, one).position[1] < -5.0);
    assert!(get(&world, one).weight.is_none());
    let part = get(&world, part);
    assert!((part.position[0] - 6.0).abs() < 0.05 && (part.position[1] - 0.5).abs() < 0.03);
    assert!(part.orientation().dot(turn).abs() > 0.999);
    assert!(parts::place(&mut world, one, link(999)).is_err());
}
