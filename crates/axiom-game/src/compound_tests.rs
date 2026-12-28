//! Colliders of children: they belong to the Rigidbody above them.
use crate::script_tests::*;
use crate::*;

const COUNTER: &str = r#"
fn told(ctx, what, other) { ctx.state.log = (ctx.state.log ?? "") + what + other + " "; }
fn on_trigger_enter(ctx, other) { told(ctx, "+", other); }
fn on_trigger_exit(ctx, other) { told(ctx, "-", other); }
fn on_collision_enter(ctx, other) { told(ctx, "hit", other); }
"#;

fn sized(node: u32, dynamic: bool, half: [f32; 3]) -> BodySpec {
    let mut spec = body(node, dynamic);
    spec.half_extents = half;
    spec.physics.rotate = true;
    spec
}

fn bare(node: u32) -> BodySpec {
    let mut spec = sized(node, true, [0.5; 3]);
    spec.shape = ColliderShape::None;
    spec
}

fn floor() -> BodySpec {
    sized(9, false, [20.0, 0.5, 20.0])
}

const FLOOR: Place = (9, "Floor", None, [0.0, -0.5, 0.0]);

#[test]
fn a_body_lies_on_the_colliders_of_its_children() {
    let mut game = game(
        &[
            FLOOR,
            (1, "Bar", None, [0.0, 2.0, 0.0]),
            (2, "Left", Some(1), [-1.0, 0.0, 0.0]),
            // Under an object without anything.
            (3, "Holder", Some(1), [0.0; 3]),
            (4, "Right", Some(3), [1.0, 0.0, 0.0]),
            (5, "Empty", None, [6.0, 2.0, 0.0]),
            (6, "Box", Some(5), [0.0; 3]),
        ],
        vec![
            floor(),
            sized(1, true, [0.6, 0.1, 0.1]),
            sized(2, false, [0.4; 3]),
            sized(4, false, [0.4; 3]),
            bare(5),
            sized(6, false, [0.5; 3]),
        ],
        &[script(1, "Bar", COUNTER), script(2, "Left", COUNTER)],
    );
    steps(&mut game, 300);
    for (node, height) in [(1, 0.4), (2, 0.4), (4, 0.4), (5, 0.5), (6, 0.5)] {
        let place = at(&game, node);
        assert!((place.y - height).abs() < 0.02, "{node}: {place}");
    }
    assert!((at(&game, 4) - at(&game, 2)).length() - 2.0 < 1e-3);
    // The child hears what it hits, and the object with the Rigidbody.
    assert!(text(&game, 2, "log").contains("hit9"));
    assert!(text(&game, 1, "log").contains("hit9"));
}

#[test]
fn a_child_with_a_rigidbody_of_its_own_is_a_body_of_its_own() {
    let mut game = game(
        &[
            FLOOR,
            (1, "Cart", None, [0.0, 2.0, 0.0]),
            (2, "Load", Some(1), [4.0, 0.0, 0.0]),
        ],
        vec![floor(), sized(1, true, [0.5; 3]), sized(2, true, [0.3; 3])],
        &[],
    );
    steps(&mut game, 200);
    assert!((at(&game, 1).y - 0.5).abs() < 0.02);
    assert!((at(&game, 2).y - 0.3).abs() < 0.02);
}

#[test]
fn a_child_trigger_does_not_hold_its_body_and_reports() {
    let mut zone = sized(2, false, [0.5; 3]);
    zone.physics.trigger = true;
    let mut game = game(
        &[
            FLOOR,
            (1, "Crate", None, [0.0, 3.0, 0.0]),
            (2, "Feet", Some(1), [0.0, -1.0, 0.0]),
        ],
        vec![floor(), sized(1, true, [0.5; 3]), zone],
        &[script(1, "Crate", COUNTER), script(2, "Feet", COUNTER)],
    );
    steps(&mut game, 200);
    assert!((at(&game, 1).y - 0.5).abs() < 0.02);
    assert_eq!(text(&game, 2, "log"), "+9 ");
    assert_eq!(text(&game, 1, "log"), "+9 hit9 ");
}

#[test]
fn a_collider_goes_from_body_to_body_and_off_with_its_object() {
    let places = [
        FLOOR,
        (1, "One", None, [0.0, 2.0, 0.0]),
        (2, "Other", None, [6.0, 2.0, 0.0]),
        (3, "Box", Some(1), [0.0; 3]),
        (4, "Hand", None, [0.0; 3]),
    ];
    let bodies = vec![floor(), bare(1), bare(2), sized(3, false, [0.5; 3])];
    let hand = |source: &str| script(4, "Hand", source);
    // Given to the other: the one falls, the other stands on it.
    let mut given = game(
        &places,
        bodies.clone(),
        &[hand(
            "fn start(ctx) { let box = ctx.find(\"Box\"); box.parent = ctx.find(\"Other\"); }",
        )],
    );
    steps(&mut given, 200);
    assert!(at(&given, 1).y < -5.0, "{}", at(&given, 1));
    let (other, part) = (at(&given, 2), at(&given, 3));
    assert!((part.y - 0.5).abs() < 0.05 || part.y > 0.4, "{part}");
    assert!(other.y > -5.0, "{other}");
    // Taken off in the middle of the game it stays, and its body falls.
    let mut taken = game(
        &places,
        bodies.clone(),
        &[hand(
            "fn update(ctx) { if ctx.time > 2.0 { let box = ctx.find(\"Box\"); box.parent = (); } }",
        )],
    );
    steps(&mut taken, 100);
    assert!((at(&taken, 1).y - 0.5).abs() < 0.02);
    steps(&mut taken, 100);
    assert!((at(&taken, 3).y - 0.5).abs() < 0.02);
    assert!(at(&taken, 1).y < -1.0);
    // Switched off it holds nothing.
    let mut off = game(
        &places,
        bodies,
        &[hand(
            "fn update(ctx) { if ctx.time > 2.0 && ctx.state.done == () { ctx.state.done = true; let box = ctx.find(\"Box\"); box.active = false; } }",
        )],
    );
    steps(&mut off, 200);
    assert!(at(&off, 1).y < -1.0, "{}", at(&off, 1));
}

#[test]
fn a_kinematic_body_carries_its_colliders_and_what_lies_on_them() {
    let mut lift = bare(1);
    lift.physics.kinematic = true;
    let mut zone = sized(4, false, [0.5; 3]);
    zone.physics.trigger = true;
    let mut game = game(
        &[
            (1, "Lift", None, [0.0; 3]),
            (2, "Floor", Some(1), [0.0; 3]),
            (3, "Crate", None, [0.0, 1.05, 0.0]),
            (4, "Zone", None, [3.0, 0.0, 0.0]),
        ],
        vec![
            lift,
            sized(2, false, [1.0, 0.5, 1.0]),
            sized(3, true, [0.5; 3]),
            zone,
        ],
        &[
            script(
                1,
                "Lift",
                &format!("{COUNTER}fn update(ctx) {{ ctx.x += 0.02; }}"),
            ),
            script(4, "Zone", COUNTER),
        ],
    );
    steps(&mut game, 150);
    let (lift, load) = (at(&game, 1), at(&game, 3));
    // It slips until it is as fast.
    assert!((load.x - lift.x).abs() < 0.2, "{lift} {load}");
    assert!((load.y - 1.0).abs() < 0.03, "{load}");
    // The zone is met by the collider of the child.
    assert!(text(&game, 1, "log").contains("+4"));
    assert!(text(&game, 4, "log").contains("+2"));
}

#[test]
fn hit_zones_on_bones_leave_a_character_alone() {
    let run = |zones: bool| {
        let mut components = crate::physics::PhysicsComponents::default();
        components
            .character_controllers
            .insert(1, Default::default());
        let mut bodies = vec![floor()];
        if zones {
            bodies.push(sized(3, false, [0.4, 0.3, 0.3]));
            bodies.push(sized(4, false, [0.2, 0.6, 0.2]));
        }
        let mut game = game_with(
            &scene(&[
                FLOOR,
                (1, "Hero", None, [0.0, 1.1, 0.0]),
                (2, "Hips", Some(1), [0.0, -0.2, 0.0]),
                (3, "Chest", Some(2), [0.0, 0.5, 0.0]),
                (4, "Leg", Some(2), [0.0, -0.5, 0.2]),
            ]),
            bodies,
            &[script(
                1,
                "Hero",
                "fn update(ctx) { ctx.move = [0.05, 0.0, 0.0]; }",
            )],
            |setup| setup.set_physics(&components, &BTreeMap::new(), Vec::new()),
        );
        steps(&mut game, 120);
        // They go with it and are hit by rays.
        (at(&game, 1), at(&game, 3))
    };
    let (alone, _) = run(false);
    let (hero, chest) = run(true);
    assert!(
        (hero - alone).length() < 1e-3 && hero.x > 4.0,
        "{hero} {alone}"
    );
    assert!((chest - hero - Vec3::Y * 0.3).length() < 1e-3);
}
