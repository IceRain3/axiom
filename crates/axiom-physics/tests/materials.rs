//! How friction and bounciness of two colliders are put together.
use axiom_physics::{initialize, Body3d, Combine, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

fn run(bodies: [Body3d; 2], ticks: usize, mut see: impl FnMut(Body3d)) {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let ids = bodies.map(|body| {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    });
    for _ in 0..ticks {
        world.step(1).unwrap();
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
        see(*bodies.unwrap().get(ids[1]).unwrap());
    }
}

/// How high a ball of bounciness 1 comes back of 2 m from a floor of 0.2.
fn bounce(floor: Combine, ball: Combine) -> f32 {
    let mut ground = Body3d::fixed([0.0, -0.5, 0.0], [5.0, 0.5, 5.0]);
    (ground.restitution, ground.bounce_combine) = (0.2, floor);
    let mut thrown = Body3d::rolling_sphere([0.0, 2.5, 0.0], 0.5);
    (thrown.restitution, thrown.bounce_combine) = (1.0, ball);
    let mut highest = 0.0f32;
    let mut fell = false;
    run([ground, thrown], 110, |body| {
        fell |= body.velocity[1] > 0.0;
        if fell {
            highest = highest.max(body.position[1] - 0.5);
        }
    });
    highest
}

/// Whether a box with friction 2 stays on a slope of 0.1.
fn holds(degrees: f32, slope: Combine, load: Combine) -> bool {
    let turn = Quat::from_rotation_z(-degrees.to_radians());
    let mut ground =
        Body3d::fixed_oriented_box([0.0; 3], [20.0, 0.5, 5.0], turn.to_array()).unwrap();
    (ground.friction, ground.friction_combine) = (0.1, slope);
    let start = turn * Vec3::new(-5.0, 0.6, 0.0);
    let mut load_ = Body3d::rotating_box(start.to_array(), [0.4, 0.1, 0.4]);
    load_.angular.as_mut().unwrap().orientation = turn.to_array();
    (load_.friction, load_.friction_combine) = (2.0, load);
    let mut far = 0.0;
    run([ground, load_], 120, |body| {
        far = Vec3::from_array(body.position).distance(start);
    });
    far < 0.05
}

#[test]
fn bounciness_is_combined_as_chosen() {
    use Combine::*;
    // Of the speed e remains: e² of the height.
    for (floor, ball, share) in [
        (Old, Old, 0.2),
        (Average, Average, 0.6),
        (Minimum, Minimum, 0.2),
        (Multiply, Multiply, 0.2),
        (Maximum, Maximum, 1.0),
        // The later one counts, whoever has it.
        (Old, Average, 0.6),
        (Maximum, Average, 1.0),
        (Average, Minimum, 0.2),
    ] {
        let high = bounce(floor, ball);
        let wanted = share * share * 2.0;
        assert!(
            (high - wanted).abs() < 0.12,
            "{floor:?} {ball:?}: {high} {wanted}"
        );
    }
}

#[test]
fn friction_is_combined_as_chosen_and_may_be_more_than_1() {
    use Combine::*;
    // It holds up to the angle whose tangent it is.
    for (combine, friction) in [
        (Old, (0.2f32).sqrt()),
        (Average, 1.05),
        (Minimum, 0.1),
        (Multiply, 0.2),
        (Maximum, 2.0),
    ] {
        let angle = friction.atan().to_degrees();
        assert!(holds(angle - 2.0, combine, combine), "{combine:?} {angle}");
        assert!(!holds(angle + 3.0, combine, combine), "{combine:?} {angle}");
    }
    let mut wrong = Body3d::fixed([0.0; 3], [1.0; 3]);
    wrong.friction = 101.0;
    let error = wrong.validate().unwrap_err().0;
    assert!(error.contains("100") && error.contains("101"), "{error}");
}

/// Bodies written before there was a choice read as they were.
#[test]
fn old_bodies_keep_their_ways() {
    let body = Body3d::dynamic([0.0; 3], [0.5; 3]);
    let text = serde_json::to_string(&body).unwrap();
    assert!(!text.contains("combine"), "{text}");
    let read: Body3d = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (read.friction_combine, read.bounce_combine),
        (Combine::Old, Combine::Old)
    );
}
