//! Meshes and lists of numbers in scripts of a running game.
use crate::behaviors::LogKind;
use crate::script_tests::{at, body, game, lines, script, state, steps, text};
use crate::*;
use axiom_physics::queries::{raycast, Ray};
use std::time::{Duration, Instant};

/// Step until `ready` holds; work in the background takes what it takes.
fn until(game: &mut Game, what: &str, ready: impl Fn(&Game) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ready(game) {
        assert!(Instant::now() < end, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(1));
        steps(game, 1);
    }
}

fn below(game: &Game, x: f32, z: f32) -> Option<f64> {
    let ray: Ray = serde_json::from_value(serde_json::json!({
        "origin": [x, 50.0, z], "direction": [0, -1, 0], "distance": 100.0,
        "filter": {"kind": "static"}
    }))
    .unwrap();
    raycast(game.world(), ray)
        .unwrap()
        .map(|hit| hit.position[1])
}

#[test]
fn lists_hold_numbers_and_are_shared() {
    let mut game = game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "A",
            r#"fn start(ctx) {
                let list = floats(4);
                let same = list;
                same[2] = 1.5;
                ctx.state.both = list[2];
                list.fill(7);
                list.fill(2.5, 1, 2);
                let copy = list.copy();
                copy[0] = 0;
                ctx.state.all = "" + list.to_array() + copy.to_array();
                let ints = ints([1, 2, 3]);
                ints.push(4);
                ints.append([5, 6]);
                ints.write(0, ints.slice(3, 2));
                let sum = 0;
                for v in ints { sum += v; }
                ctx.state.sum = sum;
                ctx.state.last = ints[-1 + ints.len];
                ctx.state.kept = bytes(3);
                ctx.state.points = floats([vec3(1, 2, 3), 4]).len();
                ctx.state.name = "" + ints;
            }
            fn update(ctx) { ctx.state.kept[1] = ctx.state.kept[1] + 1; }"#,
        )],
    );
    steps(&mut game, 3);
    assert_eq!(text(&game, 1, "both"), "1.5");
    assert_eq!(
        text(&game, 1, "all"),
        "[7.0, 2.5, 2.5, 7.0][0.0, 2.5, 2.5, 7.0]"
    );
    assert_eq!(text(&game, 1, "sum"), "27");
    assert_eq!(text(&game, 1, "last"), "6");
    assert_eq!(text(&game, 1, "points"), "4");
    assert_eq!(text(&game, 1, "name"), "ints(6)");
    let kept = state(&game, 1, "kept").cast::<crate::buffers::Buffer>();
    assert_eq!(kept.bytes().unwrap()[..], [0, 3, 0]);
}

#[test]
fn wrong_lists_and_meshes_tell_what_is_wrong() {
    let cases = [
        (
            "let a = bytes(2); a[0] = 256;",
            "bytes hold whole numbers 0 to 255, not 256",
        ),
        ("let a = ints(2); a[0] = 1.5;", "ints hold whole numbers"),
        (
            "let a = floats(2); a[2] = 1;",
            "2 is outside a list of 2 values",
        ),
        ("let a = floats(2); a[-1];", "-1 is outside a list of 2"),
        ("floats(-1);", "hold 0 to"),
        ("ints([1, \"a\"]);", "not string"),
        (
            "ctx.create_mesh(#{ vertices: [1, 2] });",
            "do not divide by 3",
        ),
        (
            "ctx.create_mesh(#{ vertices: [0,0,0, 1,0,0, 0,1,0], indices: [0, 1, 3] });",
            "index 2 is 3, but the mesh has vertices 0 to 2",
        ),
        ("ctx.create_mesh(#{ verts: [] });", "not verts"),
        (
            "ctx.create_mesh(#{ vertices: ints(3) });",
            "vertices must be floats, not ints",
        ),
        (
            "ctx.create_mesh(#{ vertices: 5 });",
            "vertices must be floats or an array",
        ),
        ("ctx.create_mesh(#{ parts: [5] });", "a part is #{"),
        ("ctx.mesh = 5;", "mesh must be a mesh of ctx.create_mesh"),
        (
            "let m = ctx.create_mesh(#{}); m.free(); ctx.mesh = m;",
            "the mesh was freed",
        ),
        (
            "let m = ctx.create_mesh(#{}); m.update(0, #{ indices: [0] });",
            "update changes vertices, normals, uvs and colors, not indices",
        ),
    ];
    for (code, part) in cases {
        let source = format!("fn start(ctx) {{ {code} }}");
        let mut game = game(
            &[(1, "A", None, [0.0; 3])],
            vec![],
            &[script(1, "A", &source)],
        );
        let error = game.step(Input::default()).unwrap_err().0;
        assert!(error.contains(part), "{code}: {error}");
    }
}

/// A flat square of `size` by `size` at a height, which `dig` changes.
const GROUND: &str = r#"
fn square(size, height) {
    #{ vertices: [0, height, 0,  0, height, size,  size, height, size,  size, height, 0],
       indices: [0, 1, 2, 0, 2, 3] }
}
fn start(ctx) {
    let mesh = ctx.create_mesh(square(10.0, 0.0));
    ctx.mesh = mesh;
    ctx.collider_mesh = mesh;
    ctx.state.mesh = mesh;
}
fn late_update(ctx) {
    switch ctx.globals.order {
        "lower" => ctx.state.mesh.set(square(10.0, -3.0)),
        "vanish" => ctx.state.mesh.set(#{}),
        "let_go" => { ctx.collider_mesh = (); ctx.mesh = (); }
        _ => ()
    }
    ctx.globals.order = "";
    ctx.state.ready = ctx.collider_ready;
}
"#;

#[test]
fn a_collider_follows_its_mesh_and_the_old_one_holds_till_then() {
    let mut game = game(
        &[
            (1, "Ground", None, [0.0; 3]),
            (2, "Box", None, [5.0, 0.5, 5.0]),
        ],
        vec![body(2, true)],
        &[script(1, "Ground", GROUND)],
    );
    steps(&mut game, 1);
    assert!(game
        .render_objects()
        .any(|object| object.node == 1 && object.mesh.is_some()));
    until(&mut game, "the first collider", |game| {
        below(game, 1.0, 1.0).is_some()
    });
    let call = |game: &mut Game, order: &'static str| {
        game.behaviors.as_ref().unwrap().tell("order", order);
        steps(game, 1);
    };
    call(&mut game, "lower");
    assert_eq!(below(&game, 1.0, 1.0), Some(0.0), "the old one holds");
    assert_eq!(text(&game, 1, "ready"), "false");
    until(&mut game, "the lowered collider", |game| {
        below(game, 1.0, 1.0) == Some(-3.0)
    });
    steps(&mut game, 120);
    assert!((at(&game, 2).y + 2.5).abs() < 0.05, "{}", at(&game, 2));
    call(&mut game, "vanish");
    until(&mut game, "nothing left", |game| {
        below(game, 1.0, 1.0).is_none()
    });
    steps(&mut game, 30);
    assert!(at(&game, 2).y < -3.0, "the box falls");
    call(&mut game, "let_go");
    assert!(game.render_objects().all(|object| object.node != 1));
    // A new start gives everything back.
    game.reset().unwrap();
    steps(&mut game, 1);
    until(&mut game, "the collider after a reset", |game| {
        below(game, 1.0, 1.0) == Some(0.0)
    });
    assert!(lines(&game).is_empty());
}

#[test]
fn a_mesh_collider_turns_and_grows_with_its_object() {
    let mut game = game(
        &[(1, "Ground", None, [100.0, 1.0, 0.0])],
        vec![],
        &[script(
            1,
            "Ground",
            &format!("{GROUND}\nfn update(ctx) {{ if ctx.frame == 5 {{ ctx.yaw = 180; ctx.scale = 2; }} }}"),
        )],
    );
    steps(&mut game, 1);
    until(&mut game, "the first collider", |game| {
        below(game, 109.0, 9.0) == Some(1.0)
    });
    until(&mut game, "the turned collider", |game| {
        below(game, 109.0, 9.0).is_none()
            && below(game, 82.0, -18.0).is_some_and(|y| (y - 1.0).abs() < 1e-4)
    });
}

#[test]
fn a_rigidbody_cannot_have_a_mesh_collider() {
    let mut game = game(
        &[(1, "Box", None, [0.0; 3])],
        vec![body(1, true)],
        &[script(1, "Ground", GROUND)],
    );
    let error = game.step(Input::default()).unwrap_err().0;
    assert!(
        error.contains("needs a box, a sphere or a capsule"),
        "{error}"
    );
}

#[test]
fn memory_of_meshes_and_lists_goes_back() {
    let mut game = game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "A",
            r#"fn update(ctx) {
                let v = floats(3000);
                ctx.mesh = ctx.create_mesh(#{ vertices: v, indices: ints(300) });
            }"#,
        )],
    );
    let used = |game: &Game| game.script_memory_used();
    steps(&mut game, 1);
    let one = used(&game);
    assert!(one > 30_000);
    steps(&mut game, 1000);
    assert_eq!(used(&game), one);
    game.reset().unwrap();
    assert_eq!(used(&game), 0);
}

/// What finds no room is left out and told; the script goes on.
#[test]
fn a_mesh_without_room_ends_no_script() {
    let mut game = game(
        &[(1, "A", None, [0.0; 3])],
        vec![],
        &[script(
            1,
            "A",
            r#"fn start(ctx) { ctx.state.log = ""; ctx.state.ticks = 0; ctx.state.kept = []; }
        fn grid(count) {
            let v = floats(count * 3);
            v[3] = 1.0;
            v[7] = 1.0;
            #{ vertices: v, indices: ints([0, 1, 2]) }
        }
        fn update(ctx) {
            ctx.state.ticks += 1;
            if ctx.state.ticks == 1 {
                let small = ctx.create_mesh(grid(10));
                let big = ctx.create_mesh(grid(26000));
                let grown = small.set(grid(26000));
                ctx.state.log = `${small.vertex_count} ${big.vertex_count} ${grown}`;
                ctx.state.log += ` ${small.set(grid(20))} ${small.vertex_count}`;
                ctx.state.log += ` ${ctx.memory_limit} ${ctx.memory_used > 0}`;
                try { floats(10000000); } catch (error) { ctx.state.log += " caught"; }
            }
            if ctx.state.ticks == 2 { ctx.state.kept.push(bytes(850000)); }
        }"#,
        )],
    );
    game.set_script_errors_stop(false);
    game.set_script_memory_limit(1024 * 1024);
    steps(&mut game, 5);
    let logs = game.drain_script_logs();
    assert_eq!(
        text(&game, 1, "log"),
        "10 0 false true 20 1048576 true caught",
        "{logs:?}"
    );
    assert_eq!(text(&game, 1, "ticks"), "5");
    let of = |kind| logs.iter().filter(move |line| line.kind == kind);
    let errors: Vec<_> = of(LogKind::Error).collect();
    assert!(errors[0]
        .text
        .contains("a mesh of 26000 vertices is left out"));
    assert!(errors[0].text.contains("1 MiB"), "{}", errors[0].text);
    assert_eq!(
        of(LogKind::Warning).count(),
        1,
        "told once, before it is full"
    );
    assert_eq!(of(LogKind::Fault).count(), 0);
}
