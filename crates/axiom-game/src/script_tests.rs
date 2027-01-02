//! Scripts in a running scene: what they change happens in the game.
use crate::behaviors::{LogKind, ScriptSource};
use crate::*;
use axiom_scene::{Document, Node, Transform};
use rhai::Dynamic;

/// (id, name, parent, position).
pub(crate) type Place = (u32, &'static str, Option<u32>, [f32; 3]);

pub(crate) fn scene(places: &[Place]) -> Scene {
    Scene::new(Document {
        version: 1,
        nodes: places
            .iter()
            .map(|(id, name, parent, at)| Node {
                id: *id,
                name: (*name).into(),
                parent: *parent,
                transform: Transform {
                    translation: *at,
                    ..Transform::default()
                },
                asset: None,
            })
            .collect(),
    })
    .unwrap()
}

pub(crate) fn body(node: u32, dynamic: bool) -> BodySpec {
    BodySpec {
        node,
        half_extents: [0.5; 3],
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic,
        physics: BodyPhysics::default(),
        collider: Default::default(),
    }
}

pub(crate) fn script(node: u32, name: &str, source: &str) -> ScriptSource {
    ScriptSource {
        node,
        path: format!("Scripts/{name}.rhai"),
        source: source.into(),
        ..Default::default()
    }
}

pub(crate) fn game_with(
    scene: &Scene,
    bodies: Vec<BodySpec>,
    scripts: &[ScriptSource],
    configure: impl Fn(&mut GameSetup<'_>) -> Result<()>,
) -> Game {
    Game::with_setup(scene, &Rules::physics_only(bodies), |setup| {
        setup.set_behaviors(scripts)?;
        configure(setup)
    })
    .unwrap()
}

pub(crate) fn game(places: &[Place], bodies: Vec<BodySpec>, scripts: &[ScriptSource]) -> Game {
    game_with(&scene(places), bodies, scripts, |_| Ok(()))
}

pub(crate) fn steps(game: &mut Game, count: usize) {
    for _ in 0..count {
        game.step(Input::default()).unwrap();
    }
}

pub(crate) fn state(game: &Game, node: u32, key: &str) -> Dynamic {
    game.behaviors
        .as_ref()
        .unwrap()
        .instances
        .iter()
        .find(|script| script.node == node && script.state.contains_key(key))
        .map_or(Dynamic::UNIT, |script| script.state[key].clone())
}

pub(crate) fn text(game: &Game, node: u32, key: &str) -> String {
    state(game, node, key).to_string()
}

pub(crate) fn at(game: &Game, node: u32) -> Vec3 {
    game.node_world(node).unwrap().w_axis.truncate()
}

pub(crate) fn lines(game: &Game) -> Vec<String> {
    game.drain_script_logs()
        .into_iter()
        .map(|line| line.text)
        .collect()
}

#[test]
fn ctx_need_not_be_returned_and_helpers_change_it() {
    let mut game = game(
        &[(1, "Hero", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "Hero",
            "fn shift(ctx) { ctx.x += 1.0; ctx.temp = 5; }
             fn update(ctx) { shift(ctx); ctx.z = ctx.x * 2; ctx.state.temp = ctx.temp; }
             fn late_update(ctx) { ctx.state.gone = ctx.temp == (); ctx }",
        )],
    );
    steps(&mut game, 2);
    assert_eq!(at(&game, 1), Vec3::new(2.0, 0.0, 4.0));
    assert_eq!(text(&game, 1, "temp"), "5");
    assert_eq!(text(&game, 1, "gone"), "true", "lives for one call");
}

#[test]
fn ids_are_objects_and_changes_are_seen_at_once() {
    let mut game = game(
        &[
            (1, "Hero", None, [0.0; 3]),
            (2, "Door", None, [5.0, 0.0, 0.0]),
        ],
        vec![],
        &[
            script(
                1,
                "Hero",
                r##"fn update(ctx) {
                    let door = ctx.find("Door");
                    door.y += 1.0;
                    door.position += vec3(0, 0, 2);
                    door.name = "Gate";
                    door.tag = "exit";
                    door.color = color("#ff0000");
                    ctx.state.y = door.y;
                    ctx.state.found = ctx.find("Gate") == door && ctx.find_tag("exit") == door;
                    ctx.state.far = ctx.distance_to(door);
                    ctx.state.nobody = ctx.find("Door");
                    door.name = "Door";
                }"##,
            ),
            script(2, "Door", "fn update(ctx) { ctx.state.seen = ctx.y; }"),
        ],
    );
    steps(&mut game, 1);
    assert_eq!(at(&game, 2), Vec3::new(5.0, 1.0, 2.0));
    assert_eq!(text(&game, 1, "y"), "1.0");
    assert_eq!(text(&game, 1, "found"), "true");
    assert_eq!(text(&game, 1, "nobody"), "-1");
    // The other script runs later in the same phase and sees it.
    assert_eq!(text(&game, 2, "seen"), "1.0");
    let far = state(&game, 1, "far").as_float().unwrap();
    assert!((far - 30.0_f32.sqrt()).abs() < 1e-4);
    assert_eq!(game.look(2).unwrap().color, Some([1.0, 0.0, 0.0]));
    game.reset().unwrap();
    assert_eq!(at(&game, 2), Vec3::new(5.0, 0.0, 0.0));
    assert!(game.look(2).is_none(), "reset restores looks");
}

#[test]
fn wrong_ids_and_types_stop_with_the_place_in_the_script() {
    let fails = |source: &str| {
        let mut game = game(
            &[(1, "Hero", None, [0.0; 3])],
            vec![],
            &[script(1, "Hero", source)],
        );
        game.step(Input::default()).unwrap_err().to_string()
    };
    let error = fails("fn update(ctx) {\n let e = ctx.find(\"Nobody\");\n e.x = 1.0;\n}");
    assert!(error.contains("Scripts/Hero.rhai (node 1)"), "{error}");
    assert!(error.contains("line 3") && error.contains("-1"), "{error}");
    assert!(fails("fn update(ctx) { ctx.x = \"a\"; }").contains("finite number"));
    assert!(fails("fn update(ctx) { ctx.time = 1.0; }").contains("only be read"));
    assert!(fails("fn update(ctx) { ctx.vx = 1.0; }").contains("Rigidbody"));
    assert!(fails("fn update(ctx) { ctx.y = 1.0e9; }").contains("at most 100 km"));
    // The library loses the line: the loops it may be are named.
    let endless = fails(
        "fn hunt() {\n let x = 0; // while it lasts\n loop { x += 1; }\n}\nfn rest() { for a in 0..2 {} }\nfn update(ctx) { hunt(); }",
    );
    for part in [
        "update took more than 10000000 operations",
        "in hunt (line 3)",
        "Build Settings",
    ] {
        assert!(endless.contains(part), "{part}: {endless}");
    }
    assert!(!endless.contains("rest") && !endless.contains("line 2"));
    assert!(fails("fn update(ctx) { ctx.instantiate(\"Bullet\", vec3()); }").contains("prefabs()"));
    assert!(fails("fn update(ctx) { ctx.light_on = true; }").contains("no light"));
}

#[test]
fn transforms_turn_scale_and_follow_the_hierarchy() {
    let mut game = game(
        &[
            (1, "Arm", None, [1.0, 0.0, 0.0]),
            (2, "Hand", Some(1), [0.0, 0.0, 2.0]),
            (3, "Free", None, [0.0, 0.0, 10.0]),
        ],
        vec![],
        &[script(
            1,
            "Arm",
            r##"fn start(ctx) {
                ctx.state.ahead = ctx.forward;
                ctx.state.side = ctx.right;
                ctx.rotate(vec3(0, 90, 0));
                ctx.state.turned = ctx.forward;
                ctx.state.yaw = ctx.yaw;
                let hand = ctx.child("Hand");
                ctx.state.hand = hand.position;
                ctx.state.children = ctx.children.len();
                ctx.state.top = hand.root == ctx.id;
                hand.parent = ctx.find("Free");
                ctx.state.kept = hand.position;
                ctx.state.child = hand.is_child_of(ctx.find("Free"));
                hand.parent = -1;
                hand.local_position = vec3(7, 0, 0);
                hand.scale = 2;
                ctx.look_at(vec3(1, 0, -5));
                ctx.state.look = ctx.forward;
                ctx.state.inside = ctx.to_local(ctx.to_world(vec3(1, 2, 3)));
            }"##,
        )],
    );
    steps(&mut game, 1);
    let near = |key: &str, to: Vec3| {
        let value = state(&game, 1, key).cast::<Vec3>();
        assert!(value.abs_diff_eq(to, 1e-4), "{key}: {value}");
    };
    near("ahead", Vec3::Z);
    near("side", Vec3::NEG_X);
    near("turned", Vec3::X);
    near("hand", Vec3::new(3.0, 0.0, 0.0));
    near("kept", Vec3::new(3.0, 0.0, 0.0));
    near("look", Vec3::NEG_Z);
    near("inside", Vec3::new(1.0, 2.0, 3.0));
    assert!((state(&game, 1, "yaw").as_float().unwrap() - 90.0).abs() < 1e-3);
    for key in ["top", "child"] {
        assert_eq!(text(&game, 1, key), "true", "{key}");
    }
    assert_eq!(text(&game, 1, "children"), "1");
    assert_eq!(at(&game, 2), Vec3::new(7.0, 0.0, 0.0));
    let scale = game
        .node_world(2)
        .unwrap()
        .to_scale_rotation_translation()
        .0;
    assert!(scale.abs_diff_eq(Vec3::splat(2.0), 1e-4));
    game.reset().unwrap();
    assert_eq!(at(&game, 2), Vec3::new(1.0, 0.0, 2.0), "back under the arm");
}

#[test]
fn a_scripted_child_moves_with_its_parent() {
    let mut game = game(
        &[
            (1, "Ship", None, [0.0; 3]),
            (2, "Gun", Some(1), [0.0, 1.0, 0.0]),
        ],
        vec![],
        &[
            script(1, "Ship", "fn update(ctx) { ctx.x += 1.0; }"),
            script(2, "Gun", "fn update(ctx) { ctx.yaw += 10.0; }"),
        ],
    );
    steps(&mut game, 3);
    assert_eq!(at(&game, 2), Vec3::new(3.0, 1.0, 0.0));
}

#[test]
fn prefabs_spawn_awake_live_and_return_to_their_pool() {
    let places: Vec<Place> = vec![
        (1, "Gun", None, [0.0, 1.0, 0.0]),
        (2, "Bullet", None, [0.0; 3]),
        (3, "Trail", Some(2), [0.0, 0.5, 0.0]),
        (4, "Bullet", None, [0.0; 3]),
        (5, "Trail", Some(4), [0.0, 0.5, 0.0]),
    ];
    let bullet = r##"
        fn fields() { #{ damage: 1 } }
        fn awake(ctx) { ctx.state.born = ctx.time; print("awake " + ctx.fields.damage); }
        fn on_enable(ctx) { print("enable"); }
        fn start(ctx) { print("start " + ctx.state.power); }
        fn update(ctx) { ctx.state.age = ctx.time - ctx.state.born; }
        fn on_destroy(ctx) { print("destroy"); }"##;
    let scripts = [
        script(
            1,
            "Gun",
            r##"fn start(ctx) {
                ctx.state.left = ctx.prefabs_left("Prefabs/Bullet");
                let b = ctx.instantiate("Prefabs/Bullet.aprefab", ctx.position + vec3(0, 0, 1), vec3(0, 90, 0));
                let own = b.component("Bullet"); own.power = 7;
                b.velocity = vec3(0, 0, 30);
                b.name = "First";
                b.destroy(0.1);
                ctx.state.id = b;
                let c = ctx.instantiate("Prefabs/Bullet", vec3(9, 0, 0));
                ctx.state.other = c;
                ctx.state.none = ctx.instantiate("Prefabs/Bullet");
                c.destroy();
            }"##,
        ),
        script(2, "Bullet", bullet),
        script(4, "Bullet", bullet),
    ];
    let pools = vec![Pool {
        path: "Prefabs/Bullet.aprefab".into(),
        roots: vec![2, 4],
    }];
    let mut game = game_with(
        &scene(&places),
        vec![body(2, true), body(4, true)],
        &scripts,
        |setup| setup.set_pools(pools.clone()),
    );
    assert!(game.node_world(2).is_none(), "waits in the pool");
    assert_eq!(game.render_objects().count(), 0);
    for round in 0..2 {
        steps(&mut game, 1);
        assert_eq!(text(&game, 1, "left"), "2");
        assert_eq!(text(&game, 1, "id"), "2");
        assert_eq!(text(&game, 1, "none"), "-1");
        let log = lines(&game);
        assert_eq!(
            log,
            [
                "awake 1",
                "enable",
                "awake 1",
                "enable",
                "instantiate: every prepared Prefabs/Bullet.aprefab is in the game; ask for more with \
                 fn prefabs() { #{ \"Prefabs/Bullet.aprefab\": 200 } }",
                "start 7",
                "start ",
                "destroy",
            ],
            "round {round}"
        );
        assert!(at(&game, 2).z > 1.4, "flies");
        assert!(at(&game, 3).abs_diff_eq(at(&game, 2) + Vec3::Y * 0.5, 1e-4));
        assert_eq!(game.incarnation(2), Some(game.stage.incarnations[1]));
        assert!(game.node_world(4).is_none(), "returned");
        steps(&mut game, 8);
        assert!(game.node_world(2).is_none(), "destroyed after 0.1 s");
        assert_eq!(game.stage.pool_size("Prefabs/Bullet.aprefab").0, 2);
        assert_eq!(lines(&game), ["destroy"]);
        game.reset().unwrap();
        lines(&game);
    }
}

#[test]
fn a_reused_object_is_as_the_prefab_has_it() {
    let places: Vec<Place> = vec![
        (1, "Maker", None, [0.0; 3]),
        (2, "Coin", None, [0.0, 3.0, 0.0]),
    ];
    let scripts = [
        script(
            1,
            "Maker",
            r##"fn update(ctx) {
                if ctx.state.coin != () { ctx.state.coin.destroy(); ctx.state.coin = (); return; }
                let coin = ctx.instantiate("Coin");
                ctx.state.coin = coin;
                ctx.state.seen = [coin.name, coin.y, coin.color.r, coin.mass, coin.vy, coin.component("Coin").worth];
                coin.name = "Used"; coin.y = 50.0; coin.color = [0, 0, 0]; coin.mass = 9.0; coin.vy = -4.0;
                let own = coin.component("Coin");
                own.worth = 100;
                own.state.extra = 1;
            }"##,
        ),
        script(2, "Coin", "fn fields() { #{ worth: 5 } }"),
    ];
    let mut game = game_with(&scene(&places), vec![body(2, true)], &scripts, |setup| {
        setup.set_pools(vec![Pool {
            path: "Coin.aprefab".into(),
            roots: vec![2],
        }])
    });
    for _ in 0..4 {
        steps(&mut game, 1);
        assert_eq!(text(&game, 1, "seen"), "[\"Coin\", 3.0, 1.0, 1.0, 0.0, 5]");
        assert!(game.is_active(2));
        steps(&mut game, 1);
        assert!(!game.is_active(2));
    }
}

#[test]
fn switched_off_objects_leave_the_game_with_their_children() {
    let mut game = game_with(
        &scene(&[
            (1, "Switch", None, [0.0; 3]),
            (2, "Lamp", None, [3.0, 5.0, 0.0]),
            (3, "Bulb", Some(2), [0.0; 3]),
            (4, "Hidden", None, [8.0, 0.0, 0.0]),
        ]),
        vec![body(2, true), body(4, false)],
        &[
            script(
                1,
                "Switch",
                r##"fn update(ctx) { let o3 = 3; let o4 = 4;
                    let lamp = 2;
                    if ctx.frame == 3 { lamp.active = false; ctx.state.off = lamp.active; }
                    if ctx.frame == 6 { lamp.set_active(true); o4.active = true; }
                    ctx.state.bulb = o3.in_game;
                    ctx.state.own = o3.active;
                }"##,
            ),
            script(
                3,
                "Bulb",
                "fn awake(ctx) { print(\"awake\"); } fn on_enable(ctx) { print(\"on\"); }
                 fn on_disable(ctx) { print(\"off\"); } fn update(ctx) { ctx.state.n = (ctx.state.n ?? 0) + 1; }",
            ),
        ],
        |setup| setup.set_objects(BTreeSet::from([4]), BTreeMap::from([(2, "lamp".into())])),
    );
    assert!(!game.is_active(4));
    steps(&mut game, 3);
    let height = game.stage.objects[1].matrix.w_axis.y;
    assert!(!game.is_active(2) && !game.is_active(3));
    assert_eq!(text(&game, 1, "off"), "false");
    assert_eq!(text(&game, 1, "bulb"), "false");
    assert_eq!(text(&game, 1, "own"), "true", "its own switch stays on");
    steps(&mut game, 2);
    assert_eq!(text(&game, 3, "n"), "2", "no updates while off");
    steps(&mut game, 1);
    assert!(game.is_active(2) && game.is_active(3) && game.is_active(4));
    assert!(at(&game, 2).y <= height && at(&game, 2).y > 4.8, "falls on");
    assert_eq!(lines(&game), ["awake", "on", "off", "on"]);
    game.reset().unwrap();
    assert!(game.is_active(2) && !game.is_active(4));
}

#[test]
fn destroying_takes_children_and_ids_go_stale() {
    let mut game = game(
        &[
            (1, "Boss", None, [0.0; 3]),
            (2, "Crate", None, [1.0, 0.0, 0.0]),
            (3, "Lid", Some(2), [0.0, 1.0, 0.0]),
        ],
        vec![],
        &[
            script(
                1,
                "Boss",
                "fn update(ctx) { let o2 = 2; if ctx.frame == 1 { o2.destroy(); } ctx.state.exists = ctx.exists(2); }",
            ),
            script(3, "Lid", "fn on_destroy(ctx) { print(\"lid gone\"); }"),
        ],
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "exists"), "true", "until the phase ends");
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "exists"), "false");
    assert!(!game.is_active(3));
    assert_eq!(lines(&game), ["lid gone"]);
}

#[test]
fn rays_and_spheres_find_objects_by_layer() {
    let mut wall = body(2, false);
    wall.collision.layers = 2;
    let mut zone = body(3, false);
    zone.physics.trigger = true;
    let mut game = game(
        &[
            (1, "Eye", None, [0.0; 3]),
            (2, "Wall", None, [5.0, 0.0, 0.0]),
            (3, "Zone", None, [3.0, 0.0, 0.0]),
            (4, "Prize", None, [9.0, 0.0, 0.0]),
        ],
        vec![body(1, false), wall, zone, body(4, false)],
        &[script(
            1,
            "Eye",
            r##"fn update(ctx) {
                let right = vec3(1, 0, 0);
                let hit = ctx.raycast(ctx.position, right, 100);
                ctx.state.first = hit.id;
                ctx.state.solid = ctx.raycast(ctx.id, right, 100, #{ triggers: false }).id;
                let wall = ctx.raycast(ctx.position, right, 100, #{ layers: 2 });
                ctx.state.wall = [wall.id, wall.distance, wall.point.x, wall.normal.x];
                ctx.state.all = ctx.raycast_all(ctx.position, right, 100).map(|h| h.id);
                ctx.state.miss = ctx.raycast(ctx.position, vec3(0, 1, 0), 100) == ();
                ctx.state.near = ctx.overlap_sphere(vec3(4, 0, 0), 0.6);
                ctx.state.ball = ctx.sphere_cast(ctx.position, 0.25, right, 100).distance;
                ctx.state.sees = [ctx.can_see(2), ctx.can_see(4)];
            }"##,
        )],
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "first"), "3", "not its own collider");
    assert_eq!(text(&game, 1, "solid"), "2");
    assert_eq!(text(&game, 1, "wall"), "[2, 4.5, 4.5, -1.0]");
    assert_eq!(text(&game, 1, "all"), "[3, 2, 4]");
    assert_eq!(text(&game, 1, "miss"), "true");
    assert_eq!(text(&game, 1, "near"), "[2, 3]");
    assert_eq!(text(&game, 1, "ball"), "2.25");
    assert_eq!(text(&game, 1, "sees"), "[true, false]");
}

#[test]
fn bodies_are_pushed_and_reconfigured() {
    let mut game = game(
        &[
            (1, "Pusher", None, [0.0; 3]),
            (2, "Ball", None, [0.0, 50.0, 0.0]),
            (3, "Heavy", None, [10.0, 50.0, 0.0]),
        ],
        vec![body(2, true), body(3, true)],
        &[script(
            1,
            "Pusher",
            r##"fn start(ctx) { let o2 = 2; let o3 = 3;
                o2.gravity_scale = 0.0;
                o2.add_impulse(vec3(3, 0, 0));
                o3.mass = 10.0;
                o3.gravity_scale = 0.0;
                o3.add_force(vec3(0, 0, 5), "velocity");
                o3.add_impulse(vec3(10, 0, 0));
                ctx.state.speeds = [o2.vx, o3.vx, o3.vz];
                o2.freeze_rotation = false;
                o2.angular_velocity = vec3(0, 180, 0);
            }
            fn update(ctx) { let o3 = 3;
                if ctx.frame == 30 { o3.kinematic = true; ctx.state.mass = o3.mass; ctx.state.z = o3.z; }
                if ctx.frame == 40 { ctx.state.held = o3.z == ctx.state.z; o3.kinematic = false; ctx.state.back = o3.mass; }
            }"##,
        )],
    );
    steps(&mut game, 60);
    assert_eq!(text(&game, 1, "speeds"), "[3.0, 1.0, 5.0]");
    let ball = game.node_world(2).unwrap();
    assert!((ball.w_axis.x - 3.0).abs() < 0.05 && (ball.w_axis.y - 50.0).abs() < 1e-3);
    assert!(ball.z_axis.z < -0.9, "half a turn: {:?}", ball.z_axis);
    assert_eq!(text(&game, 1, "mass"), "10.0");
    assert_eq!(text(&game, 1, "held"), "true");
    assert_eq!(text(&game, 1, "back"), "10.0");
}

#[test]
fn a_hit_tells_the_speed_before_it_at_any_speed_and_shape() {
    for shape in [ColliderShape::Box, ColliderShape::Sphere] {
        for speed in [3.0, 15.0, 40.0] {
            let mut ball = body(1, true);
            (ball.shape, ball.half_extents) = (shape, [0.3; 3]);
            ball.physics.gravity_scale = 0.0;
            ball.physics.rotate = true;
            let mut wall = body(2, false);
            wall.half_extents = [0.25, 4.0, 4.0];
            let source = "fn start(ctx) { ctx.velocity = vec3(SPEED, 0, 0); }
                fn on_collision_enter(ctx, other) { ctx.state.hit = ctx.contact_with(other).velocity.x; }";
            let mut game = game(
                &[
                    (1, "Ball", None, [-3.03, 0.0, 0.0]),
                    (2, "Wall", None, [0.0; 3]),
                ],
                vec![ball, wall],
                &[script(
                    1,
                    "Ball",
                    &source.replace("SPEED", &speed.to_string()),
                )],
            );
            steps(&mut game, 80);
            let hit = state(&game, 1, "hit").as_float();
            let near = hit.is_ok_and(|hit| (hit - speed).abs() < speed * 0.02);
            eprintln!("{near} {shape:?} at {speed}: {hit:?}");
        }
    }
}

#[test]
fn contacts_tell_where_and_how_fast() {
    let mut game = game(
        &[
            (1, "Box", None, [0.0, 2.0, 0.0]),
            (2, "Floor", None, [0.0, 0.0, 0.0]),
        ],
        vec![body(1, true), body(2, false)],
        &[script(
            1,
            "Box",
            r##"fn on_collision_enter(ctx, other) {
                let c = ctx.contact;
                ctx.state.hit = [other, c.id, c.normal.y, c.point.y > 0.3 && c.point.y < 0.7];
                other.color = [0, 1, 0];
            }"##,
        )],
    );
    steps(&mut game, 60);
    assert_eq!(text(&game, 1, "hit"), "[2, 2, 1.0, true]");
    assert_eq!(game.look(2).unwrap().color, Some([0.0, 1.0, 0.0]));
}

#[test]
fn timers_and_routines_follow_game_time() {
    let mut game = game(
        &[(1, "Clock", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "Clock",
            r##"fn start(ctx) {
                ctx.after(0.5, "once", 42);
                ctx.every(0.25, "tick");
                ctx.run("blink");
                ctx.after(0.9, "stop");
            }
            fn once(ctx, value) { ctx.state.once = [value, ctx.time]; }
            fn tick(ctx) { ctx.state.ticks = (ctx.state.ticks ?? 0) + 1; }
            fn stop(ctx) { ctx.cancel("tick"); ctx.state.waiting = [ctx.is_waiting("tick"), ctx.is_waiting("blink")]; }
            fn blink(ctx, step) {
                ctx.state.steps = step;
                if step < 3 { return 0.1; }
            }"##,
        )],
    );
    steps(&mut game, 20);
    assert_eq!(text(&game, 1, "steps"), "3");
    steps(&mut game, 60);
    let once = state(&game, 1, "once").cast::<rhai::Array>();
    assert_eq!(once[0].as_int().unwrap(), 42);
    assert!((once[1].as_float().unwrap() - 0.5).abs() < 0.03);
    assert_eq!(text(&game, 1, "ticks"), "3");
    assert_eq!(text(&game, 1, "waiting"), "[false, false]");
    // A reset forgets them.
    game.reset().unwrap();
    steps(&mut game, 10);
    assert_eq!(text(&game, 1, "ticks"), "");
}

#[test]
fn time_scale_slows_pauses_and_speeds_the_game() {
    let mut game = game(
        &[
            (1, "Time", None, [0.0; 3]),
            (2, "Stone", None, [0.0, 90.0, 0.0]),
        ],
        vec![body(2, true)],
        &[script(
            1,
            "Time",
            r##"fn update(ctx) { let o2 = 2;
                ctx.state.updates = (ctx.state.updates ?? 0) + 1;
                ctx.x += 6.0 * ctx.dt;
                if ctx.frame == 60 { ctx.time_scale = 0.5; }
                if ctx.frame == 120 { ctx.time_scale = 0.0; }
                if ctx.frame == 121 { ctx.state.y = o2.y; }
                if ctx.frame == 180 { ctx.state.still = o2.y == ctx.state.y; ctx.time_scale = 4.0; }
            }"##,
        )],
    );
    steps(&mut game, 60);
    assert!((game.time() - 1.0).abs() < 1e-6);
    steps(&mut game, 60);
    assert!((game.time() - 1.5).abs() < 1e-6, "{}", game.time());
    steps(&mut game, 60);
    assert!((game.time() - 1.5).abs() < 1e-6, "paused");
    assert_eq!(text(&game, 1, "still"), "true");
    steps(&mut game, 15);
    assert!((game.time() - 2.5).abs() < 1e-6);
    // Scripts ran on through the pause; speed × time stays right.
    assert_eq!(text(&game, 1, "updates"), (180 + 60).to_string());
    assert!((at(&game, 1).x - 15.0).abs() < 0.2, "{}", at(&game, 1).x);
    game.reset().unwrap();
    steps(&mut game, 30);
    assert!((game.time() - 0.5).abs() < 1e-6, "normal speed again");
}

#[test]
fn scripts_call_each_other_directly() {
    let mut game = game(
        &[
            (1, "Sword", None, [0.0; 3]),
            (2, "Enemy", None, [1.0, 0.0, 0.0]),
        ],
        vec![],
        &[
            script(
                1,
                "Sword",
                r##"fn start(ctx) { let o2 = 2;
                    ctx.state.left = o2.invoke("hit", 30);
                    let health = o2.component("Health");
                    health.hp -= 20;
                    ctx.state.after = [health.hp, health.armor, health.invoke("alive")];
                    ctx.state.none = o2.component("Mana") == ();
                }"##,
            ),
            script(
                2,
                "Health",
                "fn fields() { #{ armor: 5 } }
                 fn awake(ctx) { ctx.state.hp = 100; }
                 fn hit(ctx, damage) { ctx.state.hp -= damage - ctx.fields.armor; ctx.state.hp }
                 fn alive(ctx) { ctx.state.hp > 0 }",
            ),
        ],
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "left"), "75");
    assert_eq!(text(&game, 1, "after"), "[55, 5, true]");
    assert_eq!(text(&game, 1, "none"), "true");
    // Endless mutual calls end with an error, not a crash.
    let ping = "fn update(ctx) { ctx.invoke(\"update\"); }";
    let mut game = self::game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(1, "Ping", ping)],
    );
    let error = game.step(Input::default()).unwrap_err().to_string();
    assert!(error.contains("too deep"), "{error}");
}

#[test]
fn keys_mouse_and_cursor_reach_scripts_once_per_press() {
    use events::{PointerInput, ViewCamera};
    let mut game = game(
        &[
            (1, "Player", None, [0.0; 3]),
            (2, "Target", None, [0.0, 0.0, -5.0]),
        ],
        vec![body(2, false)],
        &[script(
            1,
            "Player",
            r##"fn awake(ctx) { ctx.state.downs = 0; ctx.state.clicks = 0; ctx.state.dx = 0.0; }
            fn update(ctx) {
                if ctx.key_down("W") { ctx.state.downs += 1; }
                if ctx.key_up("w") { ctx.state.up = true; }
                ctx.state.held = [ctx.key("KeyW"), ctx.key("Shift"), ctx.key("Up")];
                if ctx.mouse_down(0) { ctx.state.clicks += 1; ctx.state.under = ctx.mouse_hit().id; }
                ctx.state.dx += ctx.mouse_dx;
                ctx.state.where = ctx.to_screen(2);
                ctx.cursor_locked = true;
                ctx.cursor_visible = false;
            }"##,
        )],
    );
    game.set_key("KeyW", true);
    game.set_key("ShiftLeft", true);
    let pointer = |x: f32, down: bool| PointerInput {
        position: [x, 300.0],
        size: [800.0, 600.0],
        inside: true,
        buttons: [down, false, false],
        camera: Some(ViewCamera {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            fov_degrees: 60.0,
            up: [0.0, 1.0, 0.0],
            orthographic: None,
        }),
        ..Default::default()
    };
    game.set_pointer(pointer(380.0, false));
    game.set_pointer(pointer(400.0, true));
    steps(&mut game, 3);
    assert_eq!(text(&game, 1, "downs"), "1");
    assert_eq!(text(&game, 1, "held"), "[true, true, false]");
    assert_eq!(text(&game, 1, "clicks"), "1");
    assert_eq!(text(&game, 1, "under"), "2");
    assert_eq!(text(&game, 1, "dx"), "20.0");
    let place = state(&game, 1, "where").cast::<Vec3>();
    assert!(
        place.abs_diff_eq(Vec3::new(400.0, 300.0, 5.0), 1e-2),
        "{place}"
    );
    game.clear_keys();
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "up"), "true");
    let cursor = game.cursor();
    assert!(cursor.locked && !cursor.visible);
}

#[test]
fn saves_globals_and_requests_reach_the_host() {
    let places: &[Place] = &[(1, "Menu", None, [0.0; 3])];
    let source = r##"fn start(ctx) {
        ctx.state.best = ctx.load("best", 0);
        ctx.state.spot = ctx.load("spot");
        ctx.save("best", ctx.state.best + 10);
        ctx.save("spot", vec3(1, 2.5, 3));
        ctx.save("bag", #{ gold: 5, items: ["axe"] });
        ctx.globals.level = (ctx.globals.level ?? 0) + 1;
        ctx.load_scene("Scenes/Level2");
        ctx.quit();
        warn("careful");
        error("broken");
        ctx.draw_line(vec3(), vec3(0, 1, 0), color(1, 0, 0), 0.1);
    }"##;
    let mut first = game(places, vec![], &[script(1, "Menu", source)]);
    steps(&mut first, 1);
    assert_eq!(
        first.drain_host_requests(),
        [
            HostRequest::LoadScene("Scenes/Level2".into()),
            HostRequest::Quit
        ]
    );
    let kinds: Vec<_> = first
        .drain_script_logs()
        .into_iter()
        .map(|line| (line.kind, line.text, line.line))
        .collect();
    assert_eq!(kinds[0], (LogKind::Warning, "careful".into(), Some(10)));
    assert_eq!(kinds[1].0, LogKind::Error);
    assert_eq!(first.debug_lines().len(), 1);
    steps(&mut first, 10);
    assert!(first.debug_lines().is_empty());
    let saves = first.take_changed_saves().unwrap();
    assert!(first.take_changed_saves().is_none(), "told once");
    // Another run reads them from the disk; another scene keeps both.
    let saves = serde_json::from_str(&serde_json::to_string(&saves).unwrap()).unwrap();
    let mut second = game(places, vec![], &[script(1, "Menu", source)]);
    second.set_saves(saves);
    steps(&mut second, 1);
    assert_eq!(text(&second, 1, "best"), "10");
    assert_eq!(
        state(&second, 1, "spot").cast::<Vec3>(),
        Vec3::new(1.0, 2.5, 3.0)
    );
    let mut third = game(places, vec![], &[script(1, "Menu", source)]);
    third.restore_script_memory(second.script_memory());
    steps(&mut third, 1);
    assert_eq!(text(&third, 1, "best"), "20");
    let memory = third.script_memory();
    third.restore_script_memory(memory);
    third.reset().unwrap();
    steps(&mut third, 1);
    assert_eq!(text(&third, 1, "best"), "30", "a restart keeps saves");
}

#[test]
fn a_line_without_a_time_is_seen_until_the_next_tick() {
    let source = "fn update(ctx) {
        if ctx.frame % 2 == 1 { ctx.draw_line(vec3(), vec3(0, 1, 0)); }
        ctx.time_scale = 0.0;
    }";
    let mut game = game(
        &[(1, "Ruler", None, [0.0; 3])],
        vec![],
        &[script(1, "Ruler", source)],
    );
    let seen: Vec<usize> = (0..6)
        .map(|_| {
            steps(&mut game, 1);
            game.debug_lines().len()
        })
        .collect();
    // On a pause too, where time stands still.
    assert!(
        seen == [1, 0, 1, 0, 1, 0] || seen == [0, 1, 0, 1, 0, 1],
        "{seen:?}"
    );
}

#[test]
fn random_numbers_repeat_from_a_seed() {
    let places: &[Place] = &[(1, "Dice", None, [0.0; 3])];
    let source = "fn start(ctx) { ctx.state.rolls = [random_int(1, 6), random(), random(5, 6), random_of([1, 2, 3])]; }";
    let run = |seed: u64| {
        let mut game = game(places, vec![], &[script(1, "Dice", source)]);
        game.set_random_seed(seed);
        steps(&mut game, 1);
        text(&game, 1, "rolls")
    };
    assert_eq!(run(5), run(5));
    assert_ne!(run(5), run(6));
}

#[test]
fn lights_cameras_and_sounds_are_changed_by_scripts() {
    let light = LightLook {
        on: true,
        color: [1.0; 3],
        intensity: 2.0,
        range: 10.0,
        spot_angle: 30.0,
    };
    let looks = BTreeMap::from([
        (
            1,
            Look {
                light: Some(light),
                ..Look::default()
            },
        ),
        (
            2,
            Look {
                camera: Some(CameraLook {
                    fov: 60.0,
                    ..Default::default()
                }),
                audio: Some(AudioLook {
                    group: "sounds".into(),
                    volume: 1.0,
                    pitch: 1.0,
                    clip: None,
                }),
                ..Look::default()
            },
        ),
    ]);
    let mut game = game_with(
        &scene(&[
            (1, "Lamp", None, [0.0; 3]),
            (2, "Eye", None, [0.0, 0.0, 5.0]),
        ]),
        vec![],
        &[script(
            1,
            "Lamp",
            r##"fn update(ctx) { let o2 = 2;
                ctx.light_intensity += 1;
                ctx.light_color = color(1, 0, 0);
                o2.fov = 40;
                o2.background = "#0000ff";
                o2.volume = 0.5;
                o2.pitch = 2;
                o2.look_at(ctx.id);
                ctx.state.ahead = o2.forward;
                ctx.visible = false;
                ctx.play_one_shot(0.5);
            }"##,
        )],
        |setup| setup.set_looks(looks.clone()),
    );
    steps(&mut game, 1);
    let lamp = game.look(1).unwrap();
    assert_eq!(lamp.light.unwrap().intensity, 3.0);
    assert_eq!(lamp.light.unwrap().color, [1.0, 0.0, 0.0]);
    assert!(lamp.hidden);
    let eye = game.look(2).unwrap().clone();
    assert_eq!(eye.camera.unwrap().fov, 40.0);
    assert_eq!(eye.camera.unwrap().background, Some([0.0, 0.0, 1.0]));
    assert_eq!(eye.audio.unwrap().volume, 0.5);
    // A camera looks along −Z.
    let ahead = state(&game, 1, "ahead").cast::<Vec3>();
    assert!(ahead.abs_diff_eq(Vec3::NEG_Z, 1e-4), "{ahead}");
    assert_eq!(
        game.drain_one_shots(),
        [OneShot {
            node: 1,
            volume: 0.5
        }]
    );
    game.reset().unwrap();
    assert_eq!(game.look(1).unwrap().light, Some(light));
}

#[test]
fn spawnable_prefabs_are_read_from_the_source() {
    use behaviors::script_prefabs;
    let found = script_prefabs(
        "fn prefabs() { #{ \"Prefabs/Bullet\": 200 } }
         fn update(ctx) { ctx.instantiate(\"Fx/Boom.aprefab\", ctx.position); }",
    )
    .unwrap();
    assert_eq!(found["Prefabs/Bullet.aprefab"], 200);
    assert_eq!(found["Fx/Boom.aprefab"], 0);
    // Pieces of a path are no names; whole ones beside them are.
    let pieces = r#"fn f(n) { "Prefabs/" + n + ".aprefab"; "Prefabs/Gun_" + n + "_big.aprefab"; "A/" + "B.aprefab" }
        fn g() { ["Prefabs/Box.aprefab", "Prefabs/.aprefab"] }"#;
    let found = script_prefabs(pieces).unwrap();
    assert_eq!(found.keys().collect::<Vec<_>>(), ["Prefabs/Box.aprefab"]);
    assert_eq!(script_prefabs("fn prefabs() { [\"A\"] }").unwrap().len(), 1);
    assert!(script_prefabs("fn prefabs() { 5 }").is_err());
    assert!(script_prefabs("fn prefabs() { #{ a: 1000000 } }").is_err());
}

/// Not a check: `cargo test -p axiom-game --release --lib -- --ignored
/// --nocapture script_speed` prints the time of a busy scene's tick.
#[test]
#[ignore]
fn script_speed() {
    let places: Vec<Place> = (1..=500)
        .map(|id| (id, "Bee", None, [id as f32 * 3.0, 0.0, 0.0]))
        .collect();
    let scripts: Vec<ScriptSource> = (1..=500)
        .map(|id| {
            script(
                id,
                "Bee",
                "fn fields() { #{ speed: 2.0 } }
                 fn start(ctx) { ctx.state.t = random(0, 6); }
                 fn update(ctx) {
                     ctx.state.t += ctx.dt * ctx.fields.speed;
                     ctx.y = ctx.state.t.sin();
                     ctx.yaw += 90.0 * ctx.dt;
                     if ctx.pressed.jump ?? false { ctx.play_sound(); }
                 }",
            )
        })
        .collect();
    let mut game = game(&places, vec![], &scripts);
    steps(&mut game, 1);
    let started = std::time::Instant::now();
    steps(&mut game, 60);
    eprintln!(
        "{:.3} ms per tick",
        started.elapsed().as_secs_f64() * 1000.0 / 60.0
    );
}

#[test]
fn a_turning_box_tells_how_fast_it_landed() {
    let crate_ = BodySpec {
        physics: BodyPhysics {
            rotate: true,
            bounciness: 0.5,
            ..Default::default()
        },
        ..body(1, true)
    };
    // Every height comes to the floor at another part of the tick.
    for drop in 0..12 {
        let height = 3.0 + drop as f32 * 0.013;
        let mut game = game(
            &[
                (1, "Box", None, [0.0, height, 0.0]),
                (2, "Floor", None, [0.0; 3]),
            ],
            vec![crate_.clone(), body(2, false)],
            &[script(
                1,
                "Box",
                r##"fn on_collision_enter(ctx, other) {
                    if ctx.state.speed == () { ctx.state.speed = -ctx.contact.velocity.y; ctx.state.at = ctx.time; }
                }"##,
            )],
        );
        steps(&mut game, 60);
        // 2 m of falling: 6.3 m/s after 0.64 s.
        let speed = state(&game, 1, "speed").as_float().unwrap_or(0.0);
        assert!((6.0..6.7).contains(&speed), "height {height}: {speed}");
        let time = state(&game, 1, "at").as_float().unwrap();
        assert!((0.6..0.7).contains(&time), "height {height}: {time}");
    }
}

/// Counts what its object is told about triggers and collisions.
const COUNTER: &str = r##"fn told(ctx, what, other) {
    ctx.state.log = (ctx.state.log ?? "") + what + other + " ";
}
fn on_trigger_enter(ctx, other) { told(ctx, "+", other); }
fn on_trigger_stay(ctx, other) { ctx.state.stayed = (ctx.state.stayed ?? 0) + 1; }
fn on_trigger_exit(ctx, other) { told(ctx, "-", other); }
fn on_collision_enter(ctx, other) { told(ctx, "hit", other); }
"##;

fn mover(source: &str) -> String {
    format!("{COUNTER}{source}")
}

fn kinematic(node: u32) -> BodySpec {
    BodySpec {
        physics: BodyPhysics {
            kinematic: true,
            ..Default::default()
        },
        ..body(node, true)
    }
}

fn trigger(node: u32) -> BodySpec {
    BodySpec {
        physics: BodyPhysics {
            trigger: true,
            ..Default::default()
        },
        ..body(node, false)
    }
}

#[test]
fn a_kinematic_body_passes_a_trigger_and_both_hear_of_it() {
    let mut game = game(
        &[
            (1, "Lift", None, [-3.0, 0.0, 0.0]),
            (2, "Zone", None, [0.0; 3]),
            (3, "Wall", None, [0.0; 3]),
            (4, "Other lift", None, [0.0, 0.0, 0.5]),
        ],
        vec![kinematic(1), trigger(2), body(3, false), kinematic(4)],
        &[
            script(1, "Lift", &mover("fn update(ctx) { ctx.x += 0.1; }")),
            script(2, "Zone", COUNTER),
            script(3, "Wall", COUNTER),
            script(4, "Other", COUNTER),
        ],
    );
    steps(&mut game, 60);
    // Two kinematic bodies, or one and a wall, never collide.
    assert_eq!(text(&game, 1, "log"), "+2 -2 ");
    let stayed = state(&game, 1, "stayed").as_int().unwrap();
    assert!((15..25).contains(&stayed), "{stayed}");
    // The other one stood in the zone from the start.
    assert_eq!(text(&game, 2, "log"), "+4 +1 -1 ");
    assert_eq!(text(&game, 4, "log"), "+2 ");
    // Fixed colliders do not see each other, triggers or not.
    assert_eq!(text(&game, 3, "log"), "");
}

#[test]
fn a_body_made_kinematic_by_a_script_still_meets_triggers() {
    let mut game = game(
        &[
            (1, "Crate", None, [-2.0, 0.0, 0.0]),
            (2, "Zone", None, [0.0; 3]),
        ],
        vec![body(1, true), trigger(2)],
        &[
            script(
                1,
                "Crate",
                &mover("fn start(ctx) { ctx.kinematic = true; } fn update(ctx) { ctx.x += 0.1; }"),
            ),
            script(2, "Zone", COUNTER),
        ],
    );
    steps(&mut game, 60);
    assert_eq!(text(&game, 1, "log"), "+2 -2 ");
    assert_eq!(text(&game, 2, "log"), "+1 -1 ");
}

#[test]
fn a_character_passes_a_trigger_but_not_its_own() {
    let mut components = crate::physics::PhysicsComponents::default();
    components
        .character_controllers
        .insert(1, Default::default());
    let mut game = game_with(
        &scene(&[
            (1, "Hero", None, [-3.0, 0.0, 0.0]),
            (2, "Zone", None, [0.0; 3]),
            (3, "Reach", Some(1), [0.0, 0.0, 0.3]),
        ]),
        vec![trigger(2), trigger(3)],
        &[
            script(
                1,
                "Hero",
                &mover("fn update(ctx) { ctx.move = [0.1, 0.0, 0.0]; }"),
            ),
            script(2, "Zone", COUNTER),
            script(3, "Reach", COUNTER),
        ],
        |setup| setup.set_physics(&components, &BTreeMap::new(), Vec::new()),
    );
    steps(&mut game, 70);
    assert_eq!(text(&game, 1, "log"), "+2 -2 ");
    assert_eq!(text(&game, 2, "log"), "+1 -1 ");
    assert_eq!(text(&game, 3, "log"), "");
}

#[test]
fn state_is_kept_by_value_and_checked_to_its_depth() {
    let mut game = game(
        &[(1, "Bag", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "Bag",
            r##"fn update(ctx) {
                ctx.state.items = [#{ hp: 1 }, vec3(1, 2, 3), "text"];
                let copy = ctx.state;
                copy.items[0].hp = 9;                 // only the copy
                ctx.state.kept = ctx.state.items[0].hp;
                ctx.state.items[0].hp = 5;
                ctx.state.changed = ctx.state.items[0].hp;
                ctx.globals.list = [1, [2, [3]]];
                ctx.state.deep = ctx.globals.list[1][1][0];
                ctx.state.refused = 0;
                try { ctx.state.bad = [1, [2, 0.0 / 0.0]]; } catch { ctx.state.refused += 1; }
                try { ctx.state.bad = [ctx]; } catch { ctx.state.refused += 1; }
                let deep = 0;
                for i in 0..9 { deep = [deep]; }
                try { ctx.state.bad = deep; } catch { ctx.state.refused += 1; }
                ctx.state.bad_kept = "bad" in ctx.state;
            }"##,
        )],
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "kept"), "1");
    assert_eq!(text(&game, 1, "changed"), "5");
    assert_eq!(text(&game, 1, "deep"), "3");
    assert_eq!(text(&game, 1, "refused"), "3");
    assert_eq!(text(&game, 1, "bad_kept"), "false");
}

#[test]
fn names_in_state_are_counted_in_letters_and_a_long_one_is_named() {
    let russian = "я".repeat(64);
    let long = "дверь".repeat(13);
    let places: &[Place] = &[(1, "Bag", None, [0.0; 3])];
    let run = |source: String| {
        let mut game = game(places, vec![], &[script(1, "Bag", &source)]);
        game.step(Input::default()).map(|()| text(&game, 1, "ok"))
    };
    for map in ["state", "globals"] {
        let kept = run(format!(
            "fn update(ctx) {{ ctx.{map}[\"{russian}\"] = 1; ctx.{map}.deep = #{{ \"{russian}\": 2 }}; ctx.state.ok = 1; }}"
        ));
        assert_eq!(kept.unwrap(), "1");
        for value in [
            format!("ctx.{map}[\"{long}\"] = 1;"),
            format!("ctx.{map}.deep = [#{{ \"{long}\": 1 }}];"),
        ] {
            let error = run(format!("fn update(ctx) {{ {value} }}")).unwrap_err().0;
            for part in [&long, "64", "65", map] {
                assert!(error.contains(part), "{part}: {error}");
            }
        }
    }
}

#[test]
fn switching_kinematic_leaves_the_object_where_it_is() {
    for parent in [None, Some(3)] {
        for rotate in [false, true] {
            let mut scene = scene(&[
                (3, "Room", None, [4.0, 1.0, -2.0]),
                (1, "Crate", parent, [0.0, 3.0, 0.0]),
                (2, "Judge", None, [0.0; 3]),
            ])
            .document()
            .clone();
            scene.nodes[0].transform.rotation = [0.3, 0.8, -0.2];
            let scene = Scene::new(scene).unwrap();
            let crate_ = BodySpec {
                physics: BodyPhysics {
                    rotate,
                    ..Default::default()
                },
                ..body(1, true)
            };
            // Flies and turns for half a second, is held while its room
            // moves and turns, and let go.
            let mut game = game_with(
                &scene,
                vec![crate_],
                &[script(
                    2,
                    "Judge",
                    r##"fn update(ctx) {
                        let box = 1; let room = 3;
                        if ctx.frame == 1 { box.velocity = vec3(2, 1, 0.5); }
                        if ctx.frame == 1 && ctx.globals.turns { box.angular_velocity = vec3(40, 90, 10); }
                        if ctx.frame == 30 { box.kinematic = true; }
                        if ctx.frame == 40 { room.x += 1.0; room.rotate(vec3(0, 30, 0)); }
                        if ctx.frame == 50 { box.kinematic = false; }
                    }
                    fn awake(ctx) { ctx.globals.turns = ROTATE; }"##
                        .replace("ROTATE", if rotate { "true" } else { "false" })
                        .as_str(),
                )],
                |_| Ok(()),
            );
            let what = format!("parent {parent:?}, rotate {rotate}");
            let pose = |game: &Game| game.node_world(1).unwrap();
            // How far one switch throws it, beyond a tick of its flight.
            let same = |a: Mat4, b: Mat4, far: f32| {
                let turned = (a.x_axis - b.x_axis).length() + (a.y_axis - b.y_axis).length();
                a.w_axis.distance(b.w_axis) < far && turned < 0.1
            };
            steps(&mut game, 29);
            let flying = pose(&game);
            assert!(
                flying
                    .w_axis
                    .distance(game.stage.objects[1].authored.matrix.w_axis)
                    > 0.7
            );
            steps(&mut game, 1);
            let held = pose(&game);
            assert!(same(held, flying, 0.1), "{what}: {flying} {held}");
            steps(&mut game, 9);
            assert!(same(pose(&game), held, 1e-4), "{what}: stays");
            steps(&mut game, 9);
            let carried = pose(&game);
            let moved = carried.w_axis.distance(held.w_axis);
            assert_eq!(
                moved > 0.5,
                parent.is_some(),
                "{what}: comes with its room, {moved}"
            );
            steps(&mut game, 2);
            let free = pose(&game);
            assert!(same(free, carried, 0.02), "{what}: {carried} {free}");
            steps(&mut game, 20);
            assert!(
                pose(&game).w_axis.y < carried.w_axis.y - 0.3,
                "{what}: falls"
            );
        }
    }
}

#[test]
fn a_button_tells_the_function_which_button_it_is() {
    use crate::events::{EventComponentKind, PointerInput};
    use crate::ui::UiComponentKind;
    let mut ui = crate::ui::UiComponents::default();
    ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
    // Two buttons beside each other call the same function of object 4.
    for (id, x) in [(2, -100), (3, 100)] {
        let rect = serde_json::json!({"size_delta": [100, 80], "anchored_position": [x, 0]});
        let click = serde_json::json!({"on_click": [{"target": 4, "function": "pressed"}]});
        for (kind, settings) in [
            (UiComponentKind::RectTransform, rect),
            (UiComponentKind::Image, serde_json::json!({})),
            (UiComponentKind::Button, click),
        ] {
            ui.set(id, kind, Some(Some(settings))).unwrap();
        }
    }
    let mut events = crate::events::EventComponents::default();
    for (id, kind) in [
        (5, EventComponentKind::EventSystem),
        (5, EventComponentKind::InputModule),
        (1, EventComponentKind::GraphicRaycaster),
    ] {
        events.set(id, kind, Some(None)).unwrap();
    }
    let mut game = game_with(
        &scene(&[
            (1, "Canvas", None, [0.0; 3]),
            (2, "Left", Some(1), [0.0; 3]),
            (3, "Right", Some(1), [0.0; 3]),
            (4, "Menu", None, [0.0; 3]),
            (5, "Events", None, [0.0; 3]),
        ]),
        vec![],
        &[script(
            4,
            "Menu",
            "fn pressed(ctx, button) { ctx.state.log = (ctx.state.log ?? \"\") + button.name + \" \"; }",
        )],
        |setup| {
            setup.set_ui(ui.clone())?;
            setup.set_events(events.clone(), BTreeMap::new(), BTreeMap::new())
        },
    );
    for x in [500.0, 300.0] {
        for down in [false, true, false, false] {
            game.set_pointer(PointerInput {
                position: [x, 300.0],
                size: [800.0, 600.0],
                inside: true,
                buttons: [down, false, false],
                ..PointerInput::default()
            });
            steps(&mut game, 1);
        }
    }
    assert_eq!(text(&game, 4, "log"), "Right Left ");
}

/// A box on a plate a script moves by `ctx.position`.
#[test]
fn boxes_ride_lifts_and_platforms() {
    use axiom_physics::ColliderShape::{Box, Sphere};
    let ride = |speed: Vec3, thick: f32, rotate: bool, shape: ColliderShape, rigid: bool| {
        let mut plate = body(1, rigid);
        plate.half_extents = [1.0, thick / 2.0, 1.0];
        plate.physics.kinematic = rigid;
        let mut load = body(2, true);
        load.half_extents = [0.3; 3];
        load.shape = shape;
        load.physics.rotate = rotate;
        let source = format!(
            "fn update(ctx) {{ if ctx.time >= 1.0 {{ ctx.position += vec3({}, {}, {}) * ctx.dt; }} }}",
            speed.x, speed.y, speed.z
        );
        let mut game = game(
            &[
                (1, "Plate", None, [0.0, -thick / 2.0, 0.0]),
                (2, "Load", None, [0.3, 0.31, 0.0]),
            ],
            vec![plate, load],
            &[script(1, "Lift", &source)],
        );
        steps(&mut game, 60 * 4);
        let above = at(&game, 2) - at(&game, 1) - Vec3::Y * thick / 2.0;
        let going = Vec3::from_array(game.stage.body(1).unwrap().velocity);
        (above, going)
    };
    for down in [0.05, 0.5, 1.5, 4.0, -0.5, -1.5, -4.0] {
        for thick in [0.2, 1.0] {
            for (shape, rotate) in [(Box, true), (Box, false), (Sphere, false)] {
                for rigid in [true, false] {
                    let speed = Vec3::new(0.0, -down, 0.0);
                    let (above, going) = ride(speed, thick, rotate, shape, rigid);
                    let what = format!("{shape:?} turning {rotate}, {down} m/s down, {thick} m");
                    assert!((above.y - 0.3).abs() < 0.03, "{what}: {above} above");
                    assert!((above.x - 0.3).abs() < 0.05, "{what}: {above} beside");
                    assert!((going - speed).length() < 0.3, "{what}: goes at {going}");
                }
            }
        }
    }
    // Sideways, friction takes it along; a jump elsewhere does not.
    let (above, going) = ride(Vec3::X, 0.2, true, Box, true);
    assert!((above.x - 0.3).abs() < 0.1, "{above}");
    assert!((going.x - 1.0).abs() < 0.1, "{going}");
    let (above, going) = ride(Vec3::X * 90.0, 0.2, true, Box, true);
    assert!(above.x < -100.0 && going.x.abs() < 0.5, "{above} {going}");
}

/// Two boxes joined with what the editor sets fall on a floor.
#[test]
fn objects_on_every_joint_lie_down() {
    use crate::physics::PhysicsKind;
    for kind in [
        PhysicsKind::FixedJoint,
        PhysicsKind::HingeJoint,
        PhysicsKind::SpringJoint,
        PhysicsKind::CharacterJoint,
        PhysicsKind::ConfigurableJoint,
    ] {
        for (width, drop, turned) in [(17.0, 0.0, 0.0), (6.0, -0.8, 0.0), (17.0, 0.3, 0.7)] {
            let mut document = scene(&[
                (1, "Floor", None, [0.0, -0.1, 0.0]),
                (2, "Upper", None, [1.0, 2.7 + drop, 1.0]),
                (3, "Lower", None, [1.0, 2.0 + drop, 1.0]),
            ])
            .document()
            .clone();
            document.nodes[1].transform.rotation = [turned, 0.0, turned];
            let mut floor = body(1, false);
            floor.half_extents = [width / 2.0, 0.1, width / 2.0];
            let cube = |id: u32| {
                let mut cube = body(id, true);
                cube.half_extents = [0.25; 3];
                cube.physics.rotate = true;
                cube.physics.angular_damping = 0.2;
                cube
            };
            let mut components = physics::PhysicsComponents::default();
            let mut settings = kind.defaults();
            settings["connected_body"] = serde_json::json!(3);
            components.set(2, kind, Some(settings)).unwrap();
            let mut game = game_with(
                &Scene::new(document).unwrap(),
                vec![floor, cube(2), cube(3)],
                &[],
                |setup| setup.set_physics(&components, &BTreeMap::new(), Vec::new()),
            );
            steps(&mut game, 60 * 7);
            let before = [2, 3].map(|id| at(&game, id));
            steps(&mut game, 60);
            for (id, before) in [2, 3].into_iter().zip(before) {
                let now = at(&game, id);
                let what = format!("{kind:?} on {width} m turned {turned}, object {id}: {now}");
                let spin = game.stage.body(id as usize - 1).unwrap().angular.unwrap();
                let spin = Vec3::from_array(spin.velocity).length();
                assert!(now.y > 0.2, "{what} in the floor");
                assert!(
                    (now - Vec3::new(1.0, now.y, 1.0)).length() < 1.5,
                    "{what} crept away"
                );
                assert!(
                    spin < 0.1 && now.distance(before) < 0.02,
                    "{what} spins {spin}, was at {before}"
                );
            }
        }
    }
}

/// A box put on a turned box, both with friction 1.
#[test]
fn friction_holds_objects_on_slopes() {
    for (degrees, aligned) in [(25.0f32, true), (40.0, true), (25.0, false), (40.0, false)] {
        for rotate in [true, false] {
            if degrees > 30.0 && !aligned && rotate {
                continue; // It rolls down, as a real one would.
            }
            let turn = -degrees.to_radians();
            let place = Quat::from_rotation_z(turn) * Vec3::new(-4.0, 0.95, 0.0);
            let mut document = scene(&[
                (1, "Slope", None, [0.0; 3]),
                (2, "Box", None, place.to_array()),
            ])
            .document()
            .clone();
            document.nodes[0].transform.rotation = [0.0, 0.0, turn];
            if aligned {
                document.nodes[1].transform.rotation = [0.0, 0.0, turn];
            }
            let mut slope = body(1, false);
            slope.half_extents = [20.0, 0.5, 5.0];
            slope.physics.friction = 1.0;
            let mut cube = body(2, true);
            cube.half_extents = [0.3; 3];
            cube.physics.friction = 1.0;
            cube.physics.rotate = rotate;
            let mut game = game_with(
                &Scene::new(document).unwrap(),
                vec![slope, cube],
                &[],
                |_| Ok(()),
            );
            steps(&mut game, 60);
            let before = at(&game, 2);
            steps(&mut game, 300);
            let way = at(&game, 2).distance(before);
            // It lies on the slope that is drawn, above its own place.
            let normal = Quat::from_rotation_z(turn) * Vec3::Y;
            let height = at(&game, 2).dot(normal) - 0.5;
            let expected = if aligned || rotate {
                0.3
            } else {
                // On its edge.
                0.3 * (turn.sin().abs() + turn.cos())
            };
            assert!(
                (height - expected).abs() < 0.02,
                "{degrees}° aligned {aligned} rotate {rotate}: {height} over the slope"
            );
            assert!(
                way < 0.01,
                "{degrees}° aligned {aligned} rotate {rotate}: {way}"
            );
        }
    }
}

/// An agent, its room or the parent of both is switched off for a while.
#[test]
fn agents_stay_where_they_were_switched_off() {
    for (off, moved) in [(3, 0.0), (1, 0.0), (3, 2.0)] {
        let mut ground = body(2, false);
        ground.half_extents = [10.0, 0.5, 10.0];
        let mut components = navigation::NavComponents::default();
        components.agents.insert(1, Default::default());
        let source = format!(
            r##"fn update(ctx) {{
                let agent = 1; let off = {off};
                if ctx.frame == 1 {{ agent.go_to(vec3(6, 0, 0)); }}
                if ctx.frame == 90 {{ off.active = false; }}
                if ctx.frame == 100 {{ off.z += {moved:?}; }}
                if ctx.frame == 120 {{ off.active = true; }}
                if ctx.frame == 180 {{ agent.go_to(vec3(6, 0, 0)); }}
            }}"##
        );
        let mut game = game_with(
            &scene(&[
                (3, "Room", None, [1.0, 0.0, 0.0]),
                (1, "Agent", Some(3), [-6.0, 0.0, 0.0]),
                (2, "Ground", None, [0.0, -0.5, 0.0]),
                (4, "Judge", None, [0.0, 0.0, 0.0]),
            ]),
            vec![ground],
            &[script(4, "Judge", &source)],
            |setup| {
                let half = [Vec3::X * 10.0, Vec3::Y * 0.5, Vec3::Z * 10.0];
                let ground = navigation::NavSolid::Box {
                    center: Vec3::new(0.0, -0.5, 0.0),
                    axes: half,
                };
                setup.set_navigation(components.clone(), &[ground])
            },
        );
        steps(&mut game, 89);
        let walked = at(&game, 1);
        assert!(walked.x > -3.0, "walks: {walked}");
        steps(&mut game, 60);
        let now = at(&game, 1);
        let expected = walked + Vec3::Z * moved;
        assert!(
            now.distance(expected) < 0.2,
            "{off} off: {now}, was at {walked}"
        );
        steps(&mut game, 400);
        assert!((at(&game, 1).x - 6.0).abs() < 0.2, "walks on");
    }
}

/// A scene as it is loaded, with some objects turned.
fn turned_scene(places: &[Place], turns: &[(u32, [f32; 3])]) -> Scene {
    let mut document = scene(places).document().clone();
    for node in &mut document.nodes {
        if let Some((_, turn)) = turns.iter().find(|(id, _)| *id == node.id) {
            node.transform.rotation = *turn;
        }
    }
    Scene::new(document).unwrap()
}

/// Where rays, thick rays and overlaps find a turned wall and a ramp.
#[test]
fn turned_colliders_are_hit_where_they_are_drawn() {
    use axiom_physics::queries::{overlap_sphere, raycast, sphere_cast, Ray, SphereCast};
    use axiom_physics::queries::{Filter, SphereOverlap};
    let angle = 45.0f32.to_radians();
    // Turned itself, by its parent, or half by each; fixed and kinematic.
    for (own, above) in [(angle, 0.0), (0.0, angle), (angle * 0.5, angle * 0.5)] {
        for (dynamic, kinematic, rotate) in [
            (false, false, false),
            (false, false, true),
            (true, true, false),
            (true, true, true),
        ] {
            let mut wall = body(1, dynamic);
            wall.half_extents = [3.0, 1.0, 0.1];
            wall.physics.kinematic = kinematic;
            wall.physics.rotate = rotate;
            let scene = turned_scene(
                &[(2, "Room", None, [0.0; 3]), (1, "Wall", Some(2), [0.0; 3])],
                &[(1, [0.0, own, 0.0]), (2, [0.0, above, 0.0])],
            );
            let mut game = game_with(&scene, vec![wall], &[], |_| Ok(()));
            for tick in 0..3 {
                let what = format!("{own} {above} {dynamic} {rotate}, tick {tick}");
                let world = &game.stage.world;
                for (x, expected) in [(-1.5f32, 1.641), (0.0, 0.141), (1.5, -1.359)] {
                    let (origin, direction) = ([x, 0.0, 10.0], [0.0, 0.0, -1.0]);
                    let ray = Ray {
                        origin,
                        direction,
                        distance: 20.0,
                        filter: Filter::default(),
                    };
                    let hit = raycast(world, ray).unwrap().unwrap();
                    assert!((hit.position[2] - expected).abs() < 0.01, "{what}: {hit:?}");
                    let thick = SphereCast {
                        origin,
                        direction,
                        distance: 20.0,
                        radius: 0.2,
                        filter: Filter::default(),
                    };
                    let hit = sphere_cast(world, thick).unwrap().unwrap();
                    let expected = expected + 0.2 * f64::from(2.0f32.sqrt());
                    assert!((hit.position[2] - expected).abs() < 0.01, "{what}: {hit:?}");
                }
                let touches = |center: [f32; 3]| {
                    let sphere = SphereOverlap {
                        center,
                        radius: 0.2,
                        limit: 8,
                        filter: Filter::default(),
                    };
                    overlap_sphere(world, sphere).unwrap().total == 1
                };
                assert!(touches([-1.8, 0.0, 1.8]), "{what}");
                assert!(!touches([-2.5, 0.0, 0.0]), "{what}");
                steps(&mut game, 1);
            }
        }
    }
}

/// Boxes and capsules put into the scene turned fall on a floor: they lie
/// as they are drawn, nothing of them is in the floor.
#[test]
fn turned_bodies_land_as_they_are_drawn() {
    for (shape, half) in [
        (ColliderShape::Box, [0.5, 0.1, 0.3]),
        (ColliderShape::Capsule, [0.2, 0.5, 0.2]),
    ] {
        for degrees in [0.0f32, 30.0, 60.0, 90.0] {
            for rotate in [true, false] {
                for parent in [None, Some(3)] {
                    let mut ground = body(1, false);
                    ground.half_extents = [20.0, 0.5, 20.0];
                    let mut load = body(2, true);
                    load.shape = shape;
                    load.half_extents = half;
                    load.physics.rotate = rotate;
                    let turn = [0.0, 0.0, degrees.to_radians()];
                    let scene = turned_scene(
                        &[
                            (1, "Ground", None, [0.0, -0.5, 0.0]),
                            (3, "Shelf", None, [1.0, 0.0, 0.0]),
                            (2, "Load", parent, [0.0, 1.5, 0.0]),
                        ],
                        &[(2, turn)],
                    );
                    let mut game = game_with(&scene, vec![ground, load], &[], |_| Ok(()));
                    let what = format!("{shape:?} at {degrees}°, rotate {rotate}, {parent:?}");
                    // How far the drawn shape reaches below its middle.
                    let reach = |matrix: Mat4| {
                        let q = matrix.to_scale_rotation_translation().1;
                        let e = Vec3::from_array(half);
                        let up = q.conjugate() * Vec3::Y;
                        match shape {
                            ColliderShape::Capsule => up.y.abs() * (e.y - e.x) + e.x,
                            _ => up.abs().dot(e),
                        }
                    };
                    for _ in 0..600 {
                        steps(&mut game, 1);
                        let matrix = game.node_world(2).unwrap();
                        let lowest = matrix.w_axis.y - reach(matrix);
                        assert!(lowest > -0.08, "{what}: {lowest} in the floor");
                    }
                    let matrix = game.node_world(2).unwrap();
                    let lowest = matrix.w_axis.y - reach(matrix);
                    assert!(lowest.abs() < 0.03, "{what}: {lowest} above the floor");
                    let q = matrix.to_scale_rotation_translation().1;
                    let kept = q.angle_between(Quat::from_rotation_z(degrees.to_radians()));
                    if !rotate {
                        assert!(kept < 0.01, "{what}: turned by {kept}");
                    } else if degrees > 0.0 && degrees < 90.0 {
                        assert!(kept > 0.4, "{what}: stays on its edge");
                    }
                }
            }
        }
    }
}

/// Capsules and balls that do not turn stay on a slope too.
#[test]
fn upright_round_bodies_do_not_creep_down_slopes() {
    for (shape, half) in [
        (ColliderShape::Capsule, [0.3, 0.8, 0.3]),
        (ColliderShape::Sphere, [0.4; 3]),
    ] {
        for degrees in [10.0f32, 25.0, 40.0] {
            let turn = -degrees.to_radians();
            let normal = Quat::from_rotation_z(turn) * Vec3::Y;
            let mut slope = body(1, false);
            slope.half_extents = [20.0, 0.5, 5.0];
            slope.physics.friction = 1.0;
            let mut load = body(2, true);
            (load.shape, load.half_extents) = (shape, half);
            load.physics.friction = 1.0;
            let place = (normal * 1.5).to_array();
            let scene = turned_scene(
                &[(1, "Slope", None, [0.0; 3]), (2, "Load", None, place)],
                &[(1, [0.0, 0.0, turn])],
            );
            let mut game = game_with(&scene, vec![slope, load], &[], |_| Ok(()));
            steps(&mut game, 90);
            let before = at(&game, 2);
            steps(&mut game, 300);
            let way = at(&game, 2).distance(before);
            assert!(way < 0.01, "{shape:?} on {degrees}°: {way} m");
        }
    }
}

/// Triggers, cloth and bodies faster than their size meet a turned box
/// where it is drawn.
#[test]
fn zones_cloth_and_fast_boxes_meet_turned_colliders() {
    // A thin zone across the way of a ball: at x = 2 it is 2 m behind.
    let mut zone = body(1, false);
    zone.half_extents = [4.0, 1.0, 0.1];
    zone.physics.trigger = true;
    let mut ball = body(2, true);
    ball.half_extents = [0.2; 3];
    ball.shape = ColliderShape::Sphere;
    ball.physics.gravity_scale = 0.0;
    let mut game = game_with(
        &turned_scene(
            &[
                (1, "Zone", None, [0.0; 3]),
                (2, "Ball", None, [2.0, 0.0, 2.0]),
            ],
            &[(1, [0.0, 45.0f32.to_radians(), 0.0])],
        ),
        vec![zone, ball],
        &[script(
            2,
            "Ball",
            "fn update(ctx) { ctx.velocity = vec3(0, 0, -3); }\n\
             fn on_trigger_enter(ctx, other) { ctx.state.at = ctx.z; }",
        )],
        |_| Ok(()),
    );
    steps(&mut game, 120);
    let met = state(&game, 2, "at").as_float().unwrap();
    assert!((-1.8..-1.5).contains(&met), "{met}");

    // A box shot down at a ramp of 25°.
    let turn = -25.0f32.to_radians();
    let normal = Quat::from_rotation_z(turn) * Vec3::Y;
    let mut ramp = body(1, false);
    ramp.half_extents = [10.0, 0.5, 4.0];
    let mut shot = body(2, true);
    shot.half_extents = [0.2; 3];
    shot.physics.rotate = true;
    let mut game = game_with(
        &turned_scene(
            &[
                (1, "Ramp", None, [0.0; 3]),
                (2, "Shot", None, [-4.0, 12.0, 0.0]),
            ],
            &[(1, [0.0, 0.0, turn])],
        ),
        vec![ramp, shot],
        &[script(
            2,
            "Shot",
            "fn start(ctx) { ctx.velocity = vec3(0, -90, 0); }",
        )],
        |_| Ok(()),
    );
    for _ in 0..60 {
        steps(&mut game, 1);
        let over = at(&game, 2).dot(normal) - 0.5;
        assert!(over > 0.0, "{over}: in the ramp");
    }

    // A sheet falls on a beam of 4×0.4 m turned by 45°: it hangs over the
    // beam, not over where that would be without the turn.
    let mut beam = body(1, false);
    beam.half_extents = [2.0, 0.2, 0.2];
    let n = 12u32;
    let grid = |index: u32| index as f32 / n as f32 * 2.0 - 1.0;
    let vertices = (0..=n)
        .flat_map(|z| (0..=n).map(move |x| (x, z)))
        .map(|(x, z)| cloth::Vertex {
            position: [grid(x), 0.0, grid(z)],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
        })
        .collect();
    let indices = (0..n)
        .flat_map(|z| (0..n).map(move |x| z * (n + 1) + x))
        .flat_map(|i| [i, i + n + 1, i + 1, i + 1, i + n + 1, i + n + 2])
        .collect();
    let sheet = BTreeMap::from([(2, cloth::Mesh { vertices, indices })]);
    let mut components = physics::PhysicsComponents::default();
    components.cloths.insert(
        2,
        physics::ClothSettings {
            pin: physics::ClothPin::None,
            ..Default::default()
        },
    );
    let mut game = game_with(
        &turned_scene(
            &[
                (1, "Beam", None, [0.0; 3]),
                (2, "Sheet", None, [0.0, 0.4, 0.0]),
            ],
            &[(1, [0.0, 45.0f32.to_radians(), 0.0])],
        ),
        vec![beam],
        &[],
        |setup| setup.set_physics(&components, &sheet, Vec::new()),
    );
    steps(&mut game, 45);
    let (vertices, _) = game.cloth_vertices(2).unwrap();
    let height = |x: u32, z: u32| vertices[(z * (n + 1) + x) as usize].position[1] + 0.4;
    // Along the beam (x = −z) it lies on it, across it hangs down.
    let (on, off) = (height(2, n - 2), height(2, 2));
    assert!(
        on > 0.15 && off < on - 0.3,
        "on the beam {on}, beside {off}"
    );
}

#[test]
#[cfg(feature = "render")]
fn a_camera_tilts_and_what_is_invisible_is_told_to_the_host() {
    let source = r#"fn update(ctx) {
        let camera = ctx.find("Camera");
        let sprite = ctx.find("Sprite");
        if ctx.frame == 1 { camera.rotation = vec3(0, 0, 90); sprite.visible = false; }
        if ctx.frame == 3 { camera.rotation = vec3(-90, 0, 0); sprite.visible = true; }
    }"#;
    let places = [
        (1, "Main", None, [0.0; 3]),
        (2, "Camera", None, [0.0; 3]),
        (3, "Sprite", None, [0.0; 3]),
    ];
    let scripts = [script(1, "Main", source)];
    let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
    let look = |game: &Game| {
        let mut camera = axiom_render::scene3d::Camera3d::default();
        game.follow_camera(2, &mut camera);
        (Vec3::from_array(camera.target), Vec3::from_array(camera.up))
    };
    let near = |a: (Vec3, Vec3), b: (Vec3, Vec3)| {
        assert!(
            a.0.distance(b.0) < 1e-4 && a.1.distance(b.1) < 1e-4,
            "{a:?}"
        );
    };
    near(look(&game), (-Vec3::Z, Vec3::Y));
    steps(&mut game, 1);
    near(look(&game), (-Vec3::Z, -Vec3::X));
    assert_eq!(game.hidden_nodes(), [3].into());
    // Straight down, which had no picture of its own before.
    steps(&mut game, 2);
    near(look(&game), (-Vec3::Y, -Vec3::Z));
    assert!(game.hidden_nodes().is_empty());
}

#[test]
fn objects_fade_and_give_numbers_to_shaders() {
    let source = r#"fn start(ctx) {
        let ghost = ctx.find("Ghost");
        ctx.state.was = [ghost.alpha, ghost.shader_values];
        ghost.alpha = 0.5;
        ghost.shader_values = [1, 2.5];
        ctx.state.now = [ghost.alpha, ghost.shader_values];
        ctx.state.why = "";
        for change in [|g| g.alpha = 2, |g| g.shader_values = [], |g| g.shader_values = [1, 2, 3, 4, 5],
            |g| g.shader_values = ["a"]] {
            try { change.call(ghost); } catch (error) { ctx.state.why += error + "; "; }
        }
    }"#;
    let nodes = [(1, "Main", None, [0.0; 3]), (2, "Ghost", None, [0.0; 3])];
    let bodies = vec![body(2, false)];
    let scripts = [script(1, "Main", source)];
    let mut game = game_with(&scene(&nodes), bodies, &scripts, |_| Ok(()));
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "was"), "[1.0, [0.0, 0.0, 0.0, 0.0]]");
    assert_eq!(text(&game, 1, "now"), "[0.5, [1.0, 2.5, 0.0, 0.0]]");
    let why = text(&game, 1, "why");
    assert!(why.contains("alpha is out of range"), "{why}");
    assert_eq!(why.matches("shader_values must be").count(), 3, "{why}");
    let look = |game: &Game| {
        let mut all = game.render_objects();
        all.find(|object| object.node == 2)
            .map(|object| (object.opacity, object.values))
    };
    assert_eq!(look(&game), Some((0.5, [1.0, 2.5, 0.0, 0.0])));
    game.reset().unwrap();
    assert_eq!(look(&game), Some((1.0, [0.0; 4])));
}

/// Whatever numbers a script gives, there is a picture afterwards: they are
/// refused or brought within what can be drawn.
#[test]
#[cfg(feature = "render")]
fn no_number_of_a_script_spoils_the_picture() {
    use axiom_render::gpu3d::{wgpu, GpuContext, Renderer3d};
    use axiom_render::scene3d::{faded, Camera3d, Instance3d};
    let source = r#"fn update(ctx) {
        let numbers = [125.0, 0.0, -5.0, 1e9, 99999.0, 1.0 / 0.0, 0.0 / 0.0, 179.9, 0.0001];
        let keys = ["fov", "light_intensity", "light_range", "light_angle", "alpha", "x", "yaw"];
        let at = ctx.frame - 1;
        if at < numbers.len() * keys.len() {
            let key = keys[at / numbers.len()];
            let value = numbers[at % numbers.len()];
            let it = ctx.find("Eye");
            try { switch key {
                "fov" => it.fov = value, "light_intensity" => it.light_intensity = value,
                "light_range" => it.light_range = value, "light_angle" => it.light_angle = value,
                "alpha" => it.alpha = value, "x" => it.x = value, "yaw" => it.yaw = value,
            } } catch (error) { ctx.state.told = (ctx.state.told ?? 0) + 1; }
            let color = [value, 1.0, 0.0];
            try { it.background = color; } catch {}
            try { it.light_color = color; } catch {}
            try { it.color = color; } catch {}
            try { it.shader_values = [value]; } catch {}
            try { it.scale = vec3(value, 1, 1); } catch {}
            try { it.forward = vec3(0, value, 0); } catch {}
            ctx.state.fov = it.fov;
        }
    }"#;
    let Ok(context) = pollster::block_on(GpuContext::headless()) else {
        eprintln!("no GPU adapter; skipped");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
    let places = [(1, "Main", None, [0.0; 3]), (2, "Eye", None, [0.0; 3])];
    let scripts = [script(1, "Main", source)];
    let mut game = game_with(&scene(&places), vec![body(2, false)], &scripts, |setup| {
        let look = Look {
            light: Some(LightLook {
                on: true,
                color: [1.0; 3],
                intensity: 1.0,
                range: 5.0,
                spot_angle: 30.0,
            }),
            camera: Some(CameraLook {
                fov: 60.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        setup.set_looks([(2, look)].into())
    });
    let kinds = [
        lights::SceneLightKind::Spot,
        lights::SceneLightKind::Directional,
    ];
    let mut target = None;
    let mut camera = Camera3d::default();
    for tick in 0..70 {
        steps(&mut game, 1);
        if tick == 0 {
            // More than the 120 there was a picture for.
            assert_eq!(text(&game, 1, "fov"), "125.0");
        }
        game.follow_camera(2, &mut camera);
        let look = game.look(2).and_then(|look| look.camera).unwrap();
        look.give(&mut camera);
        renderer
            .set_background(look.background.unwrap_or_default())
            .unwrap();
        for kind in kinds {
            let light = lights::SceneLight {
                node: 2,
                kind,
                shadows: true,
                shadow_distance: 80.0,
            };
            let live = game.live_lights(&[light]);
            let eye = Vec3::from_array(camera.eye);
            let (rig, shadows) = lights::light_rig(&live, eye);
            renderer.set_lighting(rig.directional).unwrap();
            renderer.set_local_lights(&rig.local).unwrap();
            renderer.set_shadows(shadows).unwrap();
        }
        let instances: Vec<Instance3d> = game
            .render_objects()
            .map(|object| Instance3d {
                model: object.matrix.to_cols_array_2d(),
                color: [
                    object.tint[0],
                    object.tint[1],
                    object.tint[2],
                    faded(1.0, object.opacity),
                ],
                values: object.values,
                glow: [0.0; 4],
            })
            .collect();
        renderer
            .render_to(&mut target, [16, 16], &[(0, &instances)], &camera)
            .unwrap_or_else(|error| panic!("tick {tick}: {error}"));
    }
}

#[test]
fn lists_are_saved_whole_and_come_back_as_they_were() {
    use crate::saves::SaveFiles;
    let folder = std::env::temp_dir().join(format!("axiom-list-saves-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let source = r#"fn start(ctx) {
        let old = ctx.load("map");
        ctx.state.before = if old == () { "none" } else {
            `${old.len()} ${old[199999]} ${ctx.load("raw").to_array()} ${ctx.load("ids")[0]} ${ctx.load("score")}`
        };
        let map = floats(200000);
        map[199999] = 2.5;
        ctx.save("map", map);
        map[199999] = 3.5;
        ctx.save("raw", bytes([1, 255]));
        ctx.save("ids", ints([-7]));
        ctx.save("score", 4);
        ctx.state.own = ctx.load("map")[199999];
        ctx.state.why = "";
        try { ctx.save("deep", [bytes([1])]); } catch (error) { ctx.state.why = "" + error; }
    }"#;
    let run = || {
        let (files, values) = SaveFiles::open(folder.join("saves.json"));
        let scripts = [script(1, "A", source)];
        let places = [(1, "A", None, [0.0; 3])];
        let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
        game.set_saved(values);
        steps(&mut game, 1);
        let started = std::time::Instant::now();
        files.store(game.take_save_changes());
        eprintln!("handed over in {:?}", started.elapsed());
        assert!(game.take_save_changes().is_empty(), "told once");
        files.flush();
        let written = files.take_written();
        assert_eq!(written.len(), 3);
        game.settle_saves(written);
        game
    };
    let first = run();
    assert_eq!(text(&first, 1, "before"), "none");
    assert_eq!(text(&first, 1, "own"), "2.5", "as it was when saved");
    assert!(text(&first, 1, "why").contains("by themselves"));
    // The files are closed: everything is on the disk.
    assert_eq!(text(&run(), 1, "before"), "200000 2.5 [1, 255] -7 4");
    std::fs::remove_dir_all(folder).unwrap();
}

/// `cargo test --release -p axiom-game --lib saving_costs -- --ignored --nocapture`
#[test]
#[ignore = "measures"]
fn saving_costs() {
    use crate::saves::SaveFiles;
    let folder = std::env::temp_dir().join(format!("axiom-save-cost-{}", std::process::id()));
    let source = r#"fn start(ctx) {
        ctx.state.map = floats(200000);
        ctx.state.part = floats(5000);
        for at in 0..5000 { ctx.state.part[at] = at * 0.37; }
    }
    fn update(ctx) {
        ctx.state.map[0] = ctx.frame;
        ctx.state.part[0] = ctx.frame;
        // As before there were binary lists.
        if WAY == 1 { for part in 0..40 { ctx.save("m" + part, ctx.state.part.to_array()); } }
        if WAY == 2 { ctx.save("map", ctx.state.map); }
    }"#;
    for (way, what) in ["nothing", "text in 40 parts", "one list"]
        .iter()
        .enumerate()
    {
        let source = source.replace("WAY", &way.to_string());
        let scripts = [script(1, "A", &source)];
        let places = [(1, "A", None, [0.0; 3])];
        let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
        let (files, _) = SaveFiles::open(folder.join("saves.json"));
        steps(&mut game, 1);
        let mut times: Vec<_> = (0..30)
            .map(|_| {
                let started = std::time::Instant::now();
                steps(&mut game, 1);
                files.store(game.take_save_changes());
                started.elapsed()
            })
            .collect();
        times.sort();
        eprintln!("{what}: median {:?}, worst {:?}", times[15], times[29]);
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn materials_are_prepared_before_they_are_worn() {
    let source = r#"fn update(ctx) {
        ctx.state.ready = ctx.prepare_material("Materials/Water.amat");
        ctx.state.why = "";
        for wrong in ["", "../x.amat"] {
            try { ctx.prepare_material(wrong); } catch (error) { ctx.state.why += error + "; "; }
        }
    }"#;
    let places = [(1, "A", None, [0.0; 3])];
    let scripts = [script(1, "A", source)];
    let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "ready"), "true", "nothing is drawn");
    assert_eq!(text(&game, 1, "why").matches("prepare_material").count(), 2);
    let wanted: Vec<_> = game.wanted_materials().collect();
    assert_eq!(wanted, ["Materials/Water.amat"]);
    // A host that draws says when.
    game.set_ready_materials([]);
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "ready"), "false");
    game.set_ready_materials(["Materials/Water.amat".to_owned()]);
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "ready"), "true");
}

/// Work that is much for one tick is done; how much is too much the project
/// says.
#[test]
fn a_call_may_do_as_much_as_the_project_allows() {
    let source =
        "fn update(ctx) { let sum = 0; for at in 0..300000 { sum += at; } ctx.state.sum = sum; }";
    let places = [(1, "A", None, [0.0; 3])];
    let scripts = [script(1, "A", source)];
    let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "sum"), "44999850000");
    game.set_script_operations(200_000);
    let error = game.step(Input::default()).unwrap_err().0;
    assert!(
        error.contains("update took more than 200000 operations"),
        "{error}"
    );
}

/// Every enemy may have a canvas of its own over its head.
#[test]
fn a_scene_has_as_many_canvases_as_it_needs() {
    let count = 1000;
    let mut places = Vec::new();
    let mut canvases = serde_json::Map::new();
    let mut rects = serde_json::Map::new();
    for at in 0..count {
        let (canvas, label) = (at * 2 + 1, at * 2 + 2);
        places.push((canvas, "Canvas", None, [at as f32, 0.0, 0.0]));
        places.push((label, "Label", Some(canvas), [0.0; 3]));
        canvases.insert(
            canvas.to_string(),
            serde_json::json!({"render_mode": "world_space"}),
        );
        rects.insert(canvas.to_string(), serde_json::json!({}));
        rects.insert(label.to_string(), serde_json::json!({}));
    }
    let ui = serde_json::json!({"canvases": canvases, "rect_transforms": rects});
    let ui: ui::UiComponents = serde_json::from_value(ui).unwrap();
    ui.validate(|_| true).unwrap();
    let nodes: Vec<ui::UiNode> = places
        .iter()
        .map(|(node, _, parent, _)| ui::UiNode {
            node: *node,
            parent: *parent,
            alive: true,
        })
        .collect();
    let start = std::time::Instant::now();
    let layout = ui::layout(&ui, &nodes, [1920.0, 1080.0]);
    eprintln!("{count} canvases laid out in {:?}", start.elapsed());
    assert_eq!(layout.canvases.len(), count as usize);
}

/// A field of the state is read and written in place; the state itself is a
/// copy, as it always was.
#[test]
fn fields_of_the_state_are_reached_without_copies() {
    let source = r##"
        fn fields() { #{ speed: 2.0 } }
        fn start(ctx) {
            ctx.state.hp = 5;
            ctx.state.list = [1];
            ctx.state.deep = #{ a: #{ b: 1 } };
            ctx.globals.score = 1;
        }
        fn fails(ctx, name, value) {
            let told = "kept";
            try { ctx.state[name] = value; } catch (error) { told = "" + error; }
            told
        }
        fn update(ctx) {
            let before = ctx.state;
            before.hp = 100;
            ctx.state.hp -= 1;
            ctx.state.list.push(2);
            ctx.state.list[0] += 10;
            ctx.state.deep.a.b += 1;
            ctx.state["by_name"] = `${ctx.state.hp}`;
            ctx.globals.score += 4;
            ctx.fields.speed *= 2.0;
            let seen = [before.hp, ctx.state.hp, ctx.state.list, ctx.state.deep.a.b, ctx.state.by_name];
            seen += [ctx.state.nothing == (), ctx.globals.score, ctx.fields.speed, "hp" in ctx.state];
            let after = ctx.state;
            after.hp = 7;
            ctx.state = after;
            seen.push(ctx.state.hp);
            ctx.state.seen = "" + seen;
            ctx.state.wrong = [fails(ctx, "hp", ctx), fails(ctx, "x".pad_string(), 1), ctx.state.hp];
        }"##
        .replace("\"x\".pad_string()", "\"n123456789012345678901234567890123456789012345678901234567890123456789\"");
    let scripts = [script(1, "A", &source)];
    let mut game = game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
    steps(&mut game, 1);
    let told = |name| state(&game, 1, name).to_string();
    assert_eq!(
        told("seen"),
        r#"[100, 4, [11, 2], 2, "4", true, 5, 4.0, true, 7]"#
    );
    let wrong = told("wrong");
    assert!(wrong.contains("state holds at most"), "{wrong}");
    assert!(wrong.contains("at most 64 letters"), "{wrong}");
    assert!(
        wrong.ends_with(" 7]"),
        "a wrong value changes nothing: {wrong}"
    );
}

/// Whatever is done to a value deep in the state gives what it gives for a
/// copy in a variable.
#[test]
fn values_deep_in_the_state_are_reached_where_they_are() {
    let lines = [
        "SELF.slots[1].hp",
        "SELF.slots[-1].hp",
        "SELF.slots[1][\"hp\"]",
        "SELF.slots[SELF.at].hp + SELF[\"slots\"][SELF.slots[0].hp - 9].hp",
        "SELF.slots[0].hp = 100; SELF.slots[0].hp -= 1; SELF.slots[0]",
        "SELF.slots[1].fresh = [1, 2]; SELF.slots[1].fresh[0] += 5; SELF.slots[1].fresh",
        "SELF.slots[2] = #{ hp: 7 }; SELF.slots",
        "SELF.slots[0].bag.push(3); SELF.slots[0].bag.push([4]); SELF.slots[0].bag[1].push(5); SELF.slots[0].bag",
        "[SELF.slots[0].bag.pop(), SELF.slots[0].bag.shift(), SELF.slots[0].bag.pop(), SELF.slots[0].bag]",
        "[SELF.slots.len(), SELF.slots.len, SELF.slots[0].len(), SELF.slots[0].bag.is_empty(), SELF.slots[0].name.len()]",
        "[SELF.slots[0].contains(\"hp\"), SELF.slots[0].contains(\"no\"), SELF.slots[0].bag.contains(1), SELF.slots[0].bag.contains(9)]",
        "[SELF.slots.remove(1), SELF.slots.remove(50), SELF.slots[0].remove(\"hp\"), SELF.slots[0].remove(\"hp\"), SELF.slots.len()]",
        "SELF.slots[0].clear(); SELF.slots.truncate(2); SELF.slots",
        "SELF.slots[0].bag.insert(0, 8); SELF.slots[0].bag.reverse(); SELF.slots[0].bag",
        "SELF.slots[0].at.x = 5; SELF.slots[0].at.x += 1; [SELF.slots[0].at.x, SELF.slots[0].at.y]",
        "SELF.slots[0].name += \"!\"; [SELF.slots[0].name, SELF.slots[0].name[0]]",
        "[SELF.slots[0].nothing, SELF.nothing?.more, SELF.slots[0].nothing ?? 3, SELF.slots[0]?.hp]",
        "let sum = 0; for slot in SELF.slots { sum += slot.hp; } sum",
        "let one = SELF.slots[0]; one.hp = 55; SELF.slots[0].hp",
        "SELF.slots[9].hp",
        "SELF.slots[9] = 1",
        "SELF.slots[-4]",
        "SELF.nothing.more",
        "SELF.nothing.more = 1",
        "SELF.slots.no_such",
        "SELF.slots[\"x\"]",
        "SELF.slots[0][1]",
        "SELF.slots[0][1] = 2",
        "SELF.slots[0].push(1)",
        "SELF.slots.pop(); SELF.slots.pop(); SELF.slots.pop(); [SELF.slots.pop(), SELF.slots]",
    ];
    for map in ["state", "globals", "fields"] {
        for line in lines {
            let fill = "#{ at: 1, slots: [
                #{ hp: 10, name: \"a\", at: vec3(1, 2, 3), bag: [1, 2] }, #{ hp: 20 }, #{ hp: 30 }] }";
            let source = format!(
                "fn told(ctx) {{ ctx.{map} = {fill}; try {{ return `${{here(ctx)}}`; }} catch {{ return \"error\"; }} }}
                fn here(ctx) {{ {} }}
                fn copy() {{ let it = {fill}; {} }}
                fn update(ctx) {{
                    let wanted = \"error\";
                    try {{ wanted = `${{copy()}}`; }} catch {{}}
                    let found = told(ctx);
                    if found != wanted {{ throw `${{found}} for ${{wanted}}`; }}
                }}",
                line.replace("SELF", &format!("ctx.{map}")),
                line.replace("SELF", "it"),
            );
            let scripts = [script(1, "A", &source)];
            let mut game = game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
            if let Err(error) = game.step(Input::default()) {
                panic!("{map}: {line}: {error}");
            }
        }
    }
}

/// What does not fit is refused at any depth and leaves all as it was.
#[test]
fn deep_values_have_the_limits_of_the_state() {
    let long = "n".repeat(70);
    let source = r#"
        fn start(ctx) { ctx.state.a = #{ list: [1], deep: [[[[[[[0]]]]]]] }; }
        fn tries(ctx, at) {
            switch at {
                0 => ctx.state.a.list[0] = ctx,
                1 => ctx.state.a.LONG = 1,
                2 => ctx.state.a.list.push(#{ LONG: 1 }),
                3 => ctx.state.a.deep[0][0][0][0][0][0][0] = [1],
                4 => ctx.state.a.deep[0][0][0][0][0][0].push([1]),
                5 => { let much = []; much.pad(16384, 1); ctx.state.a.list = much; }
            }
        }
        fn update(ctx) {
            let told = "";
            for at in 0..6 {
                try { tries(ctx, at); told += `${at} was taken `; } catch (error) {
                    if !("" + error).contains("at most") { told += error; }
                }
            }
            ctx.state.told = told;
            ctx.state.kept = `${ctx.state.a}`;
        }"#
    .replace("LONG", &long);
    let scripts = [script(1, "A", &source)];
    let mut game = game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "told"), "");
    let kept = text(&game, 1, "kept");
    assert!(
        kept.contains("\"list\": [1]") && kept.contains("[[[[[[[0]]]]]]]"),
        "{kept}"
    );
    // A list pushed to until it is full, and emptied, takes as many again.
    let source = "fn update(ctx) {
        if ctx.frame == 1 { let list = []; list.pad(16300, 1); ctx.state.a = #{ list: list }; ctx.state.told = 0; }
        for at in 0..2 {
            let pushed = 0;
            try { for i in 0..200 { ctx.state.a.list.push(i); pushed += 1; } } catch {}
            ctx.state.told = pushed;
            for i in 0..pushed { ctx.state.a.list.pop(); }
        }
    }";
    let scripts = [script(1, "A", source)];
    let mut game = self::game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
    steps(&mut game, 2);
    // The map, its list and the number told are values too.
    assert_eq!(text(&game, 1, "told"), "81");
}

/// One value costs the same in a long list as in a short one.
#[test]
fn deep_values_cost_the_same_in_a_long_list() {
    let cost = |map: &str, line: &str, slots: usize| {
        let source = format!(
            "fn update(ctx) {{
                if ctx.frame == 1 {{
                    let slots = [];
                    for at in 0..{slots} {{ slots.push(#{{ hp: 1, a: 1, b: 2, c: 3, bag: [1] }}); }}
                    ctx.{map} = #{{ slots: slots }};
                }}
                for at in 0..400 {{ {} }}
            }}",
            line.replace("SELF", &format!("ctx.{map}"))
        );
        let scripts = [script(1, "A", &source)];
        let mut game = game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
        steps(&mut game, 2);
        let tick = |game: &mut Game| {
            let started = std::time::Instant::now();
            steps(game, 1);
            started.elapsed().as_secs_f64()
        };
        (0..8).map(|_| tick(&mut game)).fold(f64::MAX, f64::min)
    };
    for map in ["state", "globals", "fields"] {
        for line in [
            "let x = SELF.slots[3].hp;",
            "SELF.slots[3].hp = at;",
            "SELF.slots[3].hp += 1;",
            "let x = SELF.slots.len();",
            "SELF.slots[3].bag.push(at); SELF.slots[3].bag.pop();",
        ] {
            let (short, long) = (cost(map, line, 10), cost(map, line, 800));
            // Copied, the long one costs tens of times as much.
            assert!(long < short * 4.0, "{map}: {line}: {short} s, {long} s");
        }
    }
}

/// Every body may be held still and let go, whatever it does when it is free.
#[test]
fn bodies_of_every_shape_are_held_and_turn_again() {
    let source = r#"fn update(ctx) {
        if ctx.frame == 1 { ctx.angular_velocity = vec3(0, 90, 0); }
        if ctx.frame == 5 { ctx.kinematic = true; ctx.state.held = `${ctx.rotation}`; }
        if ctx.frame == 15 { ctx.state.still = `${ctx.rotation}` == ctx.state.held; ctx.kinematic = false; }
        if ctx.frame == 16 { ctx.angular_velocity = vec3(0, 90, 0); }
        if ctx.frame == 30 { ctx.state.turned = `${ctx.rotation}` != ctx.state.held; }
    }"#;
    for shape in [
        ColliderShape::Box,
        ColliderShape::Sphere,
        ColliderShape::Capsule,
    ] {
        for at in 0..8 {
            let [rotate, continuous, held] = [at & 1, at & 2, at & 4].map(|bit| bit != 0);
            let mut spec = body(1, true);
            spec.shape = shape;
            spec.half_extents = match shape {
                ColliderShape::Capsule => [0.3, 0.8, 0.3],
                _ => [0.3; 3],
            };
            spec.physics.rotate = rotate;
            spec.physics.continuous = continuous;
            spec.physics.kinematic = held;
            spec.physics.gravity_scale = 0.0;
            let what = format!("{shape:?} rotate {rotate} continuous {continuous} held {held}");
            let source = if rotate {
                source.to_owned()
            } else {
                source
                    .lines()
                    .filter(|line| !line.contains("angular"))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let source = if held {
                source.replace("ctx.frame == 1 ", "false ")
            } else {
                source
            };
            let scripts = [script(1, "Body", &source)];
            let places = [(1, "Body", None, [0.0; 3])];
            let mut game = game(&places, vec![spec], &scripts);
            for _ in 0..40 {
                if let Err(error) = game.step(Input::default()) {
                    panic!("{what}: {error}");
                }
            }
            assert_eq!(text(&game, 1, "still"), "true", "{what}");
            assert_eq!(text(&game, 1, "turned"), rotate.to_string(), "{what}");
        }
    }
}

/// A grenade held still keeps its sweep for when it is thrown.
#[test]
fn a_ball_with_continuous_collisions_may_be_kinematic() {
    for held in [false, true] {
        let source = r#"fn update(ctx) {
            if ctx.frame == 5 { ctx.kinematic = true; ctx.state.at = ctx.y; }
            if ctx.frame == 20 {
                ctx.state.still = ctx.y == ctx.state.at;
                ctx.kinematic = false;
                ctx.velocity = vec3(90, 0, 0);
            }
            ctx.state.x = ctx.x;
        }"#;
        let mut ball = body(1, true);
        ball.shape = ColliderShape::Sphere;
        ball.half_extents = [0.1; 3];
        ball.physics.continuous = true;
        ball.physics.gravity_scale = 0.0;
        // Also one that is kinematic from the start.
        ball.physics.kinematic = held;
        let mut wall = body(2, false);
        wall.half_extents = [0.05, 5.0, 5.0];
        let places = [
            (1, "Ball", None, [0.0; 3]),
            (2, "Wall", None, [7.0, 0.0, 0.0]),
        ];
        let mut game = game(&places, vec![ball, wall], &[script(1, "Ball", source)]);
        let sweeps = |game: &Game| {
            let index = game.stage.index[&1];
            let body = game.stage.body(index).unwrap();
            (body.ccd, body.inverse_mass > 0.0)
        };
        steps(&mut game, 10);
        assert_eq!(sweeps(&game), (true, false));
        steps(&mut game, 30);
        assert_eq!(sweeps(&game), (true, true));
        assert_eq!(text(&game, 1, "still"), "true");
        let x: f32 = text(&game, 1, "x").parse().unwrap();
        assert!(x < 7.0, "through the wall: {x}");
    }
}

/// A state is as full as it may be, whichever way it is filled.
#[test]
fn a_state_filled_field_by_field_has_its_limits() {
    let source = "fn update(ctx) {
        for at in 0..300 { ctx.state[\"n\" + at] = at; }
    }";
    let mut game = game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(1, "A", source)],
    );
    let error = game.step(Input::default()).unwrap_err().0;
    assert!(error.contains("256 entries"), "{error}");
    let source = "fn update(ctx) {
        let list = [];
        list.pad(16380, 1);
        ctx.state.list = list;
        for at in 0..10 { ctx.state.list.push(at); }
    }";
    let mut game = self::game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(1, "A", source)],
    );
    let error = game.step(Input::default()).unwrap_err().0;
    assert!(error.contains("16384 values"), "{error}");
}

/// `cargo test --release -p axiom-game --all-features --lib deep_state_cost --
/// --ignored --nocapture`: 500 looks at ten maps of thirty values in a list.
#[test]
#[ignore = "a measurement"]
fn deep_state_cost() {
    for line in [
        "",
        "let x = ctx.state.slots[at % 10].hp;",
        "ctx.state.slots[at % 10].hp = 100;",
        "ctx.state.slots[at % 10].hp += 1;",
        "let x = ctx.state.round;",
        "let x = all[at % 10].hp;",
    ] {
        let source = format!(
            "fn start(ctx) {{
                let slots = [];
                for at in 0..10 {{
                    let slot = #{{ hp: 100 }};
                    for more in 0..29 {{ slot[\"value_\" + more] = more * 0.5; }}
                    slots.push(slot);
                }}
                ctx.state.slots = slots; ctx.state.round = 1;
            }}
            fn update(ctx) {{ let all = ctx.state.slots; for at in 0..500 {{ {line} }} }}"
        );
        let scripts = [script(1, "A", &source)];
        let mut game = game(&[(1, "A", None, [0.0; 3])], vec![], &scripts);
        steps(&mut game, 1);
        let started = std::time::Instant::now();
        steps(&mut game, 200);
        let tick = started.elapsed().as_secs_f64() * 1000.0 / 200.0;
        eprintln!("{tick:.3} ms a tick: {line}");
    }
}

/// `cargo test --release -p axiom-game --all-features --lib state_cost --
/// --ignored --nocapture`: ten fighters with thirty values each.
#[test]
#[ignore = "a measurement"]
fn state_cost() {
    let mut start = String::from("fn start(ctx) {\n");
    for at in 0..30 {
        start += &format!("ctx.state.value_{at} = {at}.5;\n");
    }
    let mut update = String::from("}\nfn update(ctx) {\n");
    for at in 0..60 {
        let (from, to) = (at % 30, (at + 7) % 30);
        update += &format!("ctx.state.value_{to} = ctx.state.value_{from} * 0.5 + 1.0;\n");
    }
    let source = format!("{start}{update}}}");
    // By another name the whole state is copied each time, as it was before.
    for source in [source.replace("ctx", "me"), source] {
        let ids = 1..=10;
        let places: Vec<Place> = ids.clone().map(|id| (id, "F", None, [0.0; 3])).collect();
        let scripts: Vec<_> = ids.map(|id| script(id, "F", &source)).collect();
        let mut game = game(&places, vec![], &scripts);
        steps(&mut game, 1);
        let started = std::time::Instant::now();
        steps(&mut game, 300);
        let tick = started.elapsed().as_secs_f64() * 1000.0 / 300.0;
        eprintln!("{tick:.3} ms a tick");
    }
}

/// Rain and fog of the whole game: one script sets a number, another one the
/// next, and all shaders read them.
#[test]
fn scripts_give_numbers_to_all_shaders() {
    let rain = r#"fn update(ctx) {
        ctx.game_values[0] = ctx.frame * 1.5;
        if ctx.frame == 3 {
            ctx.state.why = "";
            let long = []; long.pad(17, 0);
            for wrong in [[], long, ["a"], 5] {
                try { ctx.game_values = wrong; } catch (error) { ctx.state.why += error + "; "; }
            }
        }
    }"#;
    let fog = "fn start(ctx) { ctx.game_values[15] = 7000; }";
    let places = [(1, "Rain", None, [0.0; 3]), (2, "Fog", None, [0.0; 3])];
    let scripts = [script(1, "Rain", rain), script(2, "Fog", fog)];
    let mut game = game(&places, vec![], &scripts);
    assert_eq!(game.game_values(), [0.0; 16]);
    steps(&mut game, 3);
    let values = game.game_values();
    assert_eq!((values[0], values[1], values[15]), (4.5, 0.0, 7000.0));
    let why = text(&game, 1, "why");
    assert_eq!(why.matches("1 to 16 numbers").count(), 3, "{why}");
    game.reset().unwrap();
    assert_eq!(game.game_values(), [0.0; 16]);
}

/// Under a low door on bent knees, and up again only where there is room.
/// Ramps of a box, 4 m/s for 200 ticks, with the settings a character begins
/// with and without steps: up to 45 degrees they are climbed, however it is
/// moved.
#[test]
fn a_character_climbs_no_slope_over_its_limit() {
    let climb = |degrees: f32, step_offset: f32, how: &str| -> f32 {
        let turn = Quat::from_rotation_z(degrees.to_radians());
        let middle = Vec3::X * 1.5 - turn * Vec3::new(-10.0, 0.5, 0.0);
        let source = format!(
            "fn start(ctx) {{ let ramp = ctx.find(\"Ramp\"); ramp.rotation = vec3(0, 0, {degrees:?}); ctx.state.high = 0.0; }}
            fn update(ctx) {{ {how} ctx.state.high = max(ctx.state.high, ctx.y - 0.98); }}"
        );
        let places = [
            (1, "Hero", None, [0.0, 0.98, 0.0]),
            (2, "Floor", None, [0.0, -0.5, 0.0]),
            (3, "Ramp", None, middle.to_array()),
        ];
        let mut floor = body(2, false);
        floor.half_extents = [50.0, 0.5, 50.0];
        let mut ramp = body(3, false);
        ramp.half_extents = [10.0, 0.5, 5.0];
        let controller = physics::CharacterControllerSettings {
            step_offset,
            height: 1.8,
            ..Default::default()
        };
        let mut components = physics::PhysicsComponents::default();
        components.character_controllers.insert(1, controller);
        let scripts = [script(1, "Hero", &source)];
        let mut game = game_with(&scene(&places), vec![floor, ramp], &scripts, |setup| {
            setup.set_physics(&components, &BTreeMap::new(), vec![])
        });
        steps(&mut game, 200);
        state(&game, 1, "high").as_float().unwrap()
    };
    for how in [
        "ctx.move = vec3(4.0 / 60.0, 0, 0);",
        "ctx.simple_move = vec3(4, 0, 0);",
    ] {
        for step in [0.0, 0.3] {
            let high = climb(40.0, step, how);
            assert!(high > 3.0, "40 degrees, step {step}, {how}: {high}");
            for degrees in [47.0, 55.0, 60.0, 70.0, 80.0] {
                let high = climb(degrees, step, how);
                assert!(high < 0.1, "{degrees} degrees, step {step}, {how}: {high}");
            }
        }
    }
}

#[test]
fn a_character_crouches_and_stands_up_where_it_can() {
    let source = r##"fn update(ctx) {
        ctx.simple_move = vec3(if ctx.frame > 200 { 0 } else { 3 }, 0, 0);
        ctx.state.x = ctx.x;
        ctx.state.shape = [ctx.controller_height, ctx.controller_center.y, ctx.y];
        ctx.state.fits = ctx.controller_fits(1.8);
        if ctx.frame == 60 {
            ctx.state.stuck = ctx.x;
            ctx.controller_height = 1.0;
        }
        if ctx.frame == 1 { ctx.state.snap = [ctx.controller_snap]; ctx.controller_snap = 0.5; ctx.state.snap.push(ctx.controller_snap); }
        if ctx.frame == 110 { ctx.state.under = [ctx.x, ctx.state.fits]; }
        if ctx.frame == 200 {
            if ctx.state.fits { ctx.controller_height = 1.8; }
            ctx.state.why = "";
            for change in [|c| c.controller_height = -1, |c| c.controller_center = 5, |c| c.controller_snap = -1] {
                try { change.call(ctx.id); } catch (error) { ctx.state.why += error + "; "; }
            }
        }
    }"##;
    let places = [
        (1, "Hero", None, [0.0, 0.95, 0.0]),
        (2, "Floor", None, [0.0, -0.5, 0.0]),
        (3, "Door", None, [3.0, 2.2, 0.0]),
        (4, "Hand", Some(1), [0.3, 0.2, 0.0]),
    ];
    let mut floor = body(2, false);
    floor.half_extents = [50.0, 0.5, 50.0];
    // The door leaves 1.2 m; the hand is a part to be hit.
    let mut door = body(3, false);
    door.half_extents = [1.0, 1.0, 2.0];
    let mut hand = body(4, false);
    hand.half_extents = [0.2; 3];
    let controller = physics::CharacterControllerSettings {
        height: 1.8,
        radius: 0.4,
        ..Default::default()
    };
    let mut components = physics::PhysicsComponents::default();
    components.character_controllers.insert(1, controller);
    let scripts = [script(1, "Hero", source)];
    let mut game = game_with(
        &scene(&places),
        vec![floor, door, hand],
        &scripts,
        |setup| setup.set_physics(&components, &BTreeMap::new(), vec![]),
    );
    let number = |game: &Game, name: &str| state(game, 1, name).as_float().unwrap();
    for _ in 0..2 {
        steps(&mut game, 70);
        // Not pushed about by its own hand, but held up by the door.
        let stuck = number(&game, "stuck");
        assert!((1.4..1.7).contains(&stuck), "{stuck}");
        steps(&mut game, 60);
        let under = text(&game, 1, "under");
        assert!(under.ends_with("false]"), "{under}");
        let shape = text(&game, 1, "shape");
        assert!(shape.starts_with("[1.0, -0.39999998, 0.97"), "{shape}");
        steps(&mut game, 100);
        assert!(number(&game, "x") > 6.0);
        // The object itself never moved up or down by it.
        let shape = text(&game, 1, "shape");
        assert!(
            shape.starts_with("[1.8, 0.0") && shape.contains(" 0.97"),
            "{shape}"
        );
        assert_eq!(text(&game, 1, "snap"), "[0.3, 0.5]");
        let why = text(&game, 1, "why");
        assert!(
            why.contains("height of a Character Controller is from 0.02 to 500, not -1")
                && why.contains("vec3")
                && why.contains("controller_snap"),
            "{why}"
        );
        game.reset().unwrap();
    }
}

/// Hands and weapons of a first person view: a root puts all under it over
/// the world, and the camera has an angle for them.
#[test]
fn scripts_draw_things_over_the_world() {
    let source = r#"fn update(ctx) {
        let hands = ctx.find("Hands");
        let eye = ctx.find("Eye");
        if ctx.frame == 1 {
            ctx.state.before = [hands.in_front, eye.front_fov];
            hands.in_front = true; eye.front_fov = 500;
            ctx.state.after = [hands.in_front, eye.front_fov];
            ctx.state.why = "";
            for change in [|a, b| a.in_front = 3, |a, b| b.front_fov = "wide", |a, b| a.front_fov = 60] {
                try { change.call(hands, eye); } catch (error) { ctx.state.why += error + "; "; }
            }
        }
        if ctx.frame == 3 { hands.in_front = false; eye.front_fov = (); }
    }"#;
    let places = [
        (1, "Main", None, [0.0; 3]),
        (2, "Eye", None, [0.0; 3]),
        (3, "Hands", Some(2), [0.0; 3]),
        (4, "Barrel", Some(3), [0.0; 3]),
        (5, "Wall", None, [0.0; 3]),
    ];
    let mut scene = scene(&places);
    let mut document = scene.document().clone();
    for node in &mut document.nodes {
        node.asset = Some("builtin/cube".into());
    }
    scene.replace(document).unwrap();
    let scripts = [script(1, "Main", source)];
    let mut game = game_with(&scene, vec![], &scripts, |setup| {
        let camera = Some(CameraLook {
            fov: 60.0,
            ..Default::default()
        });
        let look = Look {
            camera,
            ..Default::default()
        };
        setup.set_looks([(2, look)].into())
    });
    let fronts = |game: &Game| -> Vec<u32> {
        let objects = game.render_objects();
        objects.filter(|it| it.front).map(|it| it.node).collect()
    };
    assert_eq!(fronts(&game).len(), 0);
    steps(&mut game, 1);
    assert_eq!(fronts(&game), [3, 4]);
    assert_eq!(text(&game, 1, "before"), "[false, ()]");
    assert_eq!(text(&game, 1, "after"), "[true, 179.0]");
    let why = text(&game, 1, "why");
    for part in ["in_front", "front_fov", "no camera"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    steps(&mut game, 2);
    assert_eq!(fronts(&game).len(), 0);
    let look = game.look(2).and_then(|look| look.camera).unwrap();
    assert_eq!(look.front_fov, None);
    steps(&mut game, 1);
    game.reset().unwrap();
    assert_eq!(fronts(&game).len(), 0);
}

/// The scene goes on while another is got ready, and knows of it.
#[test]
fn a_scene_goes_on_while_the_next_one_loads() {
    let source = r#"fn update(ctx) {
        ctx.state.before = ctx.loading_scene;
        if ctx.frame < 5 { ctx.load_scene("Scenes/Level2"); }
        if ctx.frame == 7 { ctx.load_scene("Scenes/Level3"); }
        ctx.state.now = ctx.loading_scene;
        ctx.state.ticks = ctx.frame;
    }"#;
    let mut game = game(
        &[(1, "Main", None, [0.0; 3])],
        vec![],
        &[script(1, "Main", source)],
    );
    let level = |at: u32| HostRequest::LoadScene(format!("Scenes/Level{at}"));
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "before"), "");
    assert_eq!(text(&game, 1, "now"), "Scenes/Level2");
    assert_eq!(game.drain_host_requests(), [level(2)]);
    // Asking again changes nothing, unless it could not be loaded.
    steps(&mut game, 2);
    assert_eq!(game.drain_host_requests(), []);
    game.scene_not_loaded();
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "before"), "");
    assert_eq!(game.drain_host_requests(), [level(2)]);
    // Another scene takes its place.
    steps(&mut game, 4);
    assert_eq!(game.drain_host_requests(), [level(3)]);
    assert_eq!(text(&game, 1, "now"), "Scenes/Level3");
    assert_ne!(text(&game, 1, "ticks"), "0");
}

/// Functions inside a script see the variables around them, `ctx` too, and
/// what they kept goes on being plain values everywhere else.
#[test]
fn functions_inside_a_script_see_what_is_around_them() {
    let source = r##"
fn fields() { #{ bonus: 3 } }
fn add(ctx, x) { x + ctx.state.base }
fn start(ctx) {
    let a = 5;
    ctx.state.base = 100;
    ctx.state.list = [1, 2, 3];
    ctx.state.sums = [1, 2].map(|x| x + a);
    ctx.state.with_ctx = [1, 2].map(|x| x + a + ctx.fields.bonus + ctx.state.base);
    ctx.state.own = ctx.state.list.map(|x| x * a);
    ctx.state.found = ctx.state.list.filter(|x| x > a - 4);
    // Both see the same variable.
    ctx.state.enemies = [ctx.id];
    ctx.state.near = ctx.state.enemies.filter(|id| id.distance_to(ctx.id) < 10.0).len();
    let deep = #{ of: #{ list: [1, 2, 3], least: 2 } };
    ctx.state.deep = deep.of.list.filter(|x| x >= deep.of.least).map(|x| x + deep.of.least + ctx.state.base);
    ctx.state.text = `${ctx.state.list.map(|x| x + ctx.state.base)}`; // ctx.state.list.map(|x| ctx)
    ctx.state.order = [3, 1, 2];
    try { ctx.state.order.sort(|x, y| (x - y) * ctx.scale.x.to_int()); } catch (error) { ctx.state.busy = "" + error; }
    let order = ctx.state.order;
    order.sort(|x, y| (x - y) * ctx.scale.x.to_int());
    ctx.state.order = order;
    let count = 0;
    let more = || { count += 1; };
    more.call(); more.call();
    ctx.state.count = count;
    // What was kept is a value: in the state, on an object, in a list.
    ctx.state.kept = a;
    a = 6;
    ctx.y = a;
    ctx.velocity = ();
    let place = vec3(1, 2, 3);
    let far = [4.0].map(|d| place + vec3(d, 0, 0));
    place.x = 9.0;
    ctx.position = place;
    ctx.state.far = far[0].x;
    ctx.state.map = #{ a: a, list: [a, place.x] };
    ctx.globals.a = a;
    ctx.save("a", a);
    for i in 0..3 { ctx.state["n" + i] = [10].map(|x| x + i)[0]; }
    ctx.state.nested = [1, 2].map(|x| [10, 20].map(|y| x * y + a).reduce(|s, v| s + v, 0));
}
fn update(ctx) {
    ctx.state.kept += 1;
    ctx.state.sorted = [3, 1, 2];
    let sign = -1;
    ctx.state.sorted.sort(|x, y| sign * (x - y));
    ctx.state.at = ctx.x;
}"##;
    let source = source.replace("    ctx.velocity = ();\n", "");
    let mut game = game(
        &[(1, "One", None, [0.0; 3])],
        Vec::new(),
        &[script(1, "One", &source)],
    );
    for round in 0..2 {
        steps(&mut game, 2);
        let got = |name: &str| text(&game, 1, name);
        assert_eq!(got("sums"), "[6, 7]", "{round}");
        assert_eq!(got("with_ctx"), "[109, 110]");
        assert_eq!(got("own"), "[5, 10, 15]");
        assert_eq!(got("found"), "[2, 3]");
        assert_eq!((got("count"), got("kept")), ("2".into(), "7".into()));
        assert_eq!((got("far"), got("at")), ("5.0".into(), "9.0".into()));
        assert_eq!(got("sorted"), "[3, 2, 1]");
        assert_eq!(
            (got("near"), got("deep")),
            ("1".into(), "[104, 105]".into())
        );
        assert_eq!(
            (got("text"), got("order")),
            ("[101, 102, 103]".into(), "[1, 2, 3]".into())
        );
        assert_eq!((got("n0"), got("n2")), ("10".into(), "12".into()));
        assert_eq!(got("nested"), "[42, 72]");
        assert!(got("map").contains("\"a\": 6"), "{}", got("map"));
        game.reset().unwrap();
    }
}

/// Where the function in brackets sees the variable whose list it goes over,
/// the list is taken out first; everything else stays as it is written.
#[test]
fn lists_are_taken_out_of_variables_functions_see() {
    use crate::script_state::unbound;
    for (from, to) in [
        ("a.b.map(|x| x + a.c)", "_o(a.b).map(|x| x + a.c)"),
        (
            "a.f(1)[2].filter(|x| g(a))",
            "_o(a.f(1)[2]).filter(|x| g(a))",
        ),
        (
            "let c = a.b.filter(|x| a.d).map(|x| a.e);",
            "let c = _o(_o(a.b).filter(|x| a.d)).map(|x| a.e);",
        ),
        (
            "`ы ${a.b.any(|x| x == a.c)}`",
            "`ы ${_o(a.b).any(|x| x == a.c)}`",
        ),
        (
            "a.b.reduce(|s, x| s + a.c, 0)",
            "_o(a.b).reduce(|s, x| s + a.c, 0)",
        ),
        // The list would not be changed, or nothing is seen.
        ("a.b.sort(|x, y| a.c)", "a.b.sort(|x, y| a.c)"),
        ("a.map(|x| a.len())", "a.map(|x| a.len())"),
        ("a.b.map(|x| x + ab)", "a.b.map(|x| x + ab)"),
        ("a.b.push(a.c || a.d)", "a.b.push(a.c || a.d)"),
        ("// a.b.map(|x| a)", "// a.b.map(|x| a)"),
        (
            "\"a.b.map(|x| a)\" + a.b.map(|x| \"a\")",
            "\"a.b.map(|x| a)\" + a.b.map(|x| \"a\")",
        ),
        ("a.b.map(|x| a.c", "a.b.map(|x| a.c"),
        (").b.map(|x| b)", ").b.map(|x| b)"),
        (".map(|x| map)", ".map(|x| map)"),
    ] {
        assert_eq!(unbound(from), to);
    }
}

/// Fog is a setting of the scene that scripts change by parts; a new game
/// has the scene's again.
#[test]
fn scripts_change_the_fog() {
    use axiom_core::fog::{Fog, FogKind};
    let code = r##"
fn update(ctx) {
    if ctx.frame == 1 { ctx.state.first = `${ctx.fog.enabled} ${ctx.fog.kind} ${ctx.fog.end}`; }
    if ctx.frame == 2 { ctx.fog = #{ density: 0.25, color: color(0.5, 0.25, 0.125) }; }
    if ctx.frame == 3 { ctx.fog.density = 0.5; ctx.fog.kind = "linear"; }
    if ctx.frame == 4 { ctx.fog.enabled = false; }
    if ctx.frame == 5 {
        ctx.state.why = "";
        for wrong in [1, #{ density: 7 }, #{ kind: "thick" }, #{ far: 1 }, #{ color: 2 }] {
            try { ctx.fog = wrong; } catch (error) { ctx.state.why += error + "; "; }
        }
    }
}"##;
    let own = Fog {
        end: 40.0,
        ..Default::default()
    };
    let places = [(1, "One", None, [0.0; 3])];
    let scripts = [script(1, "One", code)];
    let mut game = game_with(&scene(&places), vec![], &scripts, |setup| {
        setup.set_fog(own)
    });
    steps(&mut game, 1);
    assert_eq!(game.fog(), own);
    steps(&mut game, 1);
    let mut wanted = Fog {
        enabled: true,
        density: 0.25,
        color: [0.5, 0.25, 0.125],
        ..own
    };
    assert_eq!(game.fog(), wanted);
    steps(&mut game, 1);
    (wanted.density, wanted.kind) = (0.5, FogKind::Linear);
    assert_eq!(game.fog(), wanted);
    steps(&mut game, 2);
    wanted.enabled = false;
    assert_eq!(game.fog(), wanted, "nothing wrong is taken");
    assert_eq!(text(&game, 1, "first"), "false exponential 40.0");
    let why = text(&game, 1, "why");
    for part in [
        "fog must be a map",
        "density of the fog is from 0 to 1, not 7",
        "fog.kind is one of linear, exponential, exponential_squared, not thick",
        "fog has no far",
        "fog.color",
    ] {
        assert!(why.contains(part), "{part}: {why}");
    }
    game.reset().unwrap();
    assert_eq!(game.fog(), own);
}

/// Scripts zoom an orthographic camera and set how far it sees; what the
/// pointer meets follows.
#[test]
fn scripts_change_how_a_camera_sees() {
    let code = r##"
fn update(ctx) {
    let eye = ctx.find("Eye");
    if ctx.frame == 1 {
        ctx.state.was = [eye.near, eye.far, eye.ortho_size];
        eye.ortho_size = 4.0; eye.near = 0.5; eye.far = 90.0;
        ctx.state.now = [eye.near, eye.far, eye.ortho_size];
        eye.near = 80.0;
        ctx.state.held = eye.near < eye.far;
        eye.ortho_size = ();
        ctx.state.back = eye.ortho_size == ();
        try { ctx.near = 1.0; } catch (error) { ctx.state.why = "" + error; }
    }
}"##;
    let places = [(1, "One", None, [0.0; 3]), (2, "Eye", None, [0.0; 3])];
    let scripts = [script(1, "One", code)];
    let mut game = game_with(&scene(&places), vec![], &scripts, |setup| {
        let look = Look {
            camera: Some(CameraLook::default()),
            ..Default::default()
        };
        setup.set_looks([(2, look)].into())
    });
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "was"), "[0.1, 2000.0, ()]");
    assert_eq!(text(&game, 1, "now"), "[0.5, 90.0, 4.0]");
    assert_eq!(text(&game, 1, "held"), "true");
    assert_eq!(text(&game, 1, "back"), "true");
    assert!(text(&game, 1, "why").contains("the object has no camera"));
}

/// The calls on many do what the calls on one do.
#[test]
fn many_places_and_rays_at_once_are_the_same_as_one_by_one() {
    let mut places = vec![(1, "Main", None, [0.0, 50.0, 0.0])];
    places.extend((2..40).map(|id| (id, "Box", None, [id as f32 * 2.0, 0.0, 0.0])));
    let bodies = (2..40).map(|node| {
        let body =
            serde_json::json!({"node": node, "half_extents": [0.5, 0.5, 0.5], "dynamic": false});
        serde_json::from_value(body).unwrap()
    });
    let source = r#"
        fn start(ctx) {
            let ids = [];
            for id in 2..40 { ids.push(id); }
            let places = floats(ids.len() * 3);
            ctx.get_positions(ids, places);
            for at in 0..ids.len() { places[at * 3 + 1] = at * 0.25; }
            ctx.set_positions(ids, places);
            ctx.state.high = ids[8].y;
            let count = 300;
            let from = floats(count * 3);
            let ways = floats(count * 3);
            for at in 0..count {
                from[at * 3] = at * 0.3;
                from[at * 3 + 1] = 20.0;
                if at % 7 != 3 { ways[at * 3 + 1] = -2.0; }
            }
            let hits = ctx.raycast_many(from, ways, 15.0, #{ ignore: 6 });
            ctx.state.met = 0;
            ctx.state.wrong = 0;
            for at in 0..count {
                let way = vec3(0.0, ways[at * 3 + 1], 0.0);
                let one = ctx.raycast(vec3(from[at * 3], 20.0, 0.0), way, 15.0, #{ ignore: 6 });
                let id = hits.ids[at];
                if one == () {
                    if id != -1 || hits.distances[at] != -1.0 { ctx.state.wrong += 1; }
                } else {
                    ctx.state.met += 1;
                    let same = id == one.id && hits.distances[at] == one.distance
                        && hits.points[at * 3 + 1] == one.point.y
                        && hits.normals[at * 3 + 1] == one.normal.y;
                    if !same { ctx.state.wrong += 1; }
                }
            }
            ctx.state.said = [];
            let try_it = |call| { try { call.call(); "" } catch (error) { `${error}` } };
            ctx.state.said.push(wrong(ctx, 0, ids, from));
            ctx.state.said.push(wrong(ctx, 1, ids, from));
            ctx.state.said.push(wrong(ctx, 2, ids, from));
            ctx.state.said.push(wrong(ctx, 3, ids, from));
        }
        fn wrong(ctx, which, ids, from) {
            try {
                switch which {
                    0 => ctx.set_positions(ids, floats(5)),
                    1 => ctx.set_positions([2, "x"], floats(6)),
                    2 => ctx.raycast_many(from, floats(3), 5.0),
                    _ => ctx.set_positions([2], ints(3)),
                }
                return "";
            } catch (error) { return `${error}`; }
        }"#;
    let source = source.replace(
        "let try_it = |call| { try { call.call(); \"\" } catch (error) { `${error}` } };\n",
        "",
    );
    let scripts = [script(1, "Main", &source)];
    let mut game = game_with(&scene(&places), bodies.collect(), &scripts, |_| Ok(()));
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "high"), "2.0");
    assert_eq!(text(&game, 1, "wrong"), "0");
    let met: u32 = text(&game, 1, "met").parse().unwrap();
    assert!((60..300).contains(&met), "{met}");
    let said = text(&game, 1, "said");
    for part in [
        "114 in all, not 5",
        "object ids",
        "not 900 and 3",
        "floats(…)",
    ] {
        assert!(said.contains(part), "{said}");
    }
}
