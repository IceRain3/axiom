//! Game modules called from scripts of a running game.
use crate::modules::{ModuleSettings, ModuleSource, Permission};
use crate::script_tests::{game_with, lines, scene, script, state, steps, text};
use crate::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Adds, works on lists, builds a mesh, hangs and breaks down.
const TOOLS: &str = r#"(module
  (import "axiom_game" "list_len" (func $len (param i32) (result i32)))
  (import "axiom_game" "list_read" (func $read (param i32 i32 i32 i32)))
  (import "axiom_game" "list_write" (func $write (param i32 i32 i32 i32)))
  (import "axiom_game" "list_resize" (func $resize (param i32 i32)))
  (import "axiom_game" "log" (func $log (param i32 i32)))
  (import "axiom_game" "mesh_set"
    (func $mesh (param i32 i32 i32 i32 i32 i32 i32 i32)))
  (import "axiom_game" "mesh_parts" (func $parts (param i32 i32 i32 i32 i32)))
  (import "axiom_game" "mesh_fitted" (func $fitted (result i32)))
  (import "axiom_game" "memory_limit" (func $limit (result i64)))
  (import "axiom_game" "memory_used" (func $used (result i64)))
  (func (export "left") (result i64) (i64.sub (call $limit) (call $used)))
  (func (export "fitted") (result i32) (call $fitted))
  (memory (export "memory") 2)
  (data (i32.const 8) "hello")
  ;; Two parts: a triangle of Red and none of the object's own.
  (data (i32.const 200) "\00\00\00\00\03\00\00\00\08\00\00\00\03\00\00\00\00\00\00\00\00\00\00\00")
  (data (i32.const 240) "Red.amat")
  (func (export "parts") (param $mesh i32) (param $count i32) (param $size i32)
    (call $parts (local.get $mesh) (i32.const 200) (local.get $count) (i32.const 240) (local.get $size))
    (call $mesh (local.get $mesh) (i32.const 64) (i32.const 3)
      (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 128) (i32.const 3)))
  (data (i32.const 64) "\00\00\00\00\00\00\00\00\00\00\00\00\00\00\80\3f\00\00\00\00\00\00\00\00\00\00\00\00\00\00\80\3f\00\00\00\00")
  (data (i32.const 128) "\00\00\00\00\01\00\00\00\02\00\00\00")
  (global $calls (mut i32) (i32.const 0))
  (func (export "add") (param f32 i32) (result f32)
    (f32.add (local.get 0) (f32.convert_i32_s (local.get 1))))
  (func (export "height") (param f32 f32 f32) (result f64)
    (f64.promote_f32 (local.get 1)))
  (func (export "count") (result i32)
    (global.set $calls (i32.add (global.get $calls) (i32.const 1)))
    (global.get $calls))
  (func (export "say") (call $log (i32.const 8) (i32.const 5)))
  ;; Every value of a list of ints twice.
  (func $double (export "double") (param $list i32) (result i32)
    (local $n i32) (local $at i32)
    (local.set $n (call $len (local.get $list)))
    (call $read (local.get $list) (i32.const 0) (local.get $n) (i32.const 1024))
    (block $end (loop $next
      (br_if $end (i32.ge_s (local.get $at) (local.get $n)))
      (i32.store (i32.add (i32.const 1024) (i32.mul (local.get $at) (i32.const 4)))
        (i32.mul (i32.const 2)
          (i32.load (i32.add (i32.const 1024) (i32.mul (local.get $at) (i32.const 4))))))
      (local.set $at (i32.add (local.get $at) (i32.const 1)))
      (br $next)))
    (call $write (local.get $list) (i32.const 0) (local.get $n) (i32.const 1024))
    (local.get $n))
  (func (export "grow") (param i32 i32) (call $resize (local.get 0) (local.get 1)))
  (func (export "triangle") (param i32)
    (call $mesh (local.get 0) (i32.const 64) (i32.const 3)
      (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 128) (i32.const 3)))
  (func (export "far") (param i32)
    (call $read (local.get 0) (i32.const 0) (i32.const 1) (i32.const 999999)))
  (func (export "beyond") (param i32)
    (call $read (local.get 0) (i32.const 0) (i32.const 99) (i32.const 1024)))
  (func (export "hang") (loop $on (br $on)))
  (func (export "break") unreachable)
  (func (export "eat") (result i32) (memory.grow (i32.const 60000)))
)"#;

const MOVER: &str = r#"(module
  (import "axiom_game" "object_get" (func $get (param i64 i32 i32) (result f64)))
  (import "axiom_game" "object_set" (func $set (param i64 i32 i32 f64)))
  (import "axiom_game" "object_get_vector" (func $getv (param i64 i32 i32 i32)))
  (import "axiom_game" "object_set_vector" (func $setv (param i64 i32 i32 f32 f32 f32)))
  (import "axiom_game" "object_find" (func $find (param i32 i32) (result i64)))
  (memory (export "memory") 1)
  (data (i32.const 0) "positionvisibleDoorzzz")
  (func (export "lift") (param $id i64) (param $by f32)
    (call $getv (local.get $id) (i32.const 0) (i32.const 8) (i32.const 100))
    (call $setv (local.get $id) (i32.const 0) (i32.const 8)
      (f32.load (i32.const 100))
      (f32.add (f32.load (i32.const 104)) (local.get $by))
      (f32.load (i32.const 108)))
    (call $set (local.get $id) (i32.const 8) (i32.const 7) (f64.const 0)))
  (func (export "door") (result i64) (call $find (i32.const 15) (i32.const 4)))
  (func (export "nonsense") (param i64) (result f64)
    (call $get (local.get 0) (i32.const 19) (i32.const 3)))
)"#;

fn module(path: &str, code: &str, settings: ModuleSettings) -> ModuleSource {
    ModuleSource {
        path: path.into(),
        bytes: Arc::new(wat::parse_str(code).unwrap()),
        settings,
    }
}

fn play(source: &str, settings: ModuleSettings, code: &str) -> Game {
    let places = [(1, "A", None, [0.0; 3]), (2, "Door", None, [5.0, 1.0, 0.0])];
    let modules = [module("Modules/tools.wasm", code, settings)];
    let source = format!("fn tools(ctx) {{ ctx.get_module(\"Modules/tools.wasm\") }}\n{source}");
    game_with(
        &scene(&places),
        vec![],
        &[script(1, "A", &source)],
        |setup| setup.set_modules(&modules),
    )
}

fn tools(source: &str) -> Game {
    play(source, ModuleSettings::default(), TOOLS)
}

#[test]
fn scripts_call_modules_with_numbers_lists_and_meshes() {
    let mut game = tools(
        r#"fn start(ctx) {
            let m = tools(ctx);
            ctx.state.sum = m.run("add", [1.5, 2]);
            ctx.state.height = m.run("height", [vec3(1, 7, 3)]);
            let list = ints([1, 2, 3]);
            ctx.state.count = m.run("double", [list]);
            ctx.state.list = "" + list.to_array();
            m.run("grow", [list, 5]);
            ctx.state.len = list.len();
            let mesh = ctx.create_mesh(#{});
            m.run("triangle", [mesh]);
            ctx.mesh = mesh;
            ctx.state.corners = mesh.vertex_count;
            m.run("say");
            ctx.state.kept = m;
        }
        fn update(ctx) { ctx.state.calls = ctx.state.kept.run("count"); }"#,
    );
    steps(&mut game, 3);
    for (key, value) in [
        ("sum", "3.5"),
        ("height", "7.0"),
        ("count", "3"),
        ("list", "[2, 4, 6]"),
        ("len", "5"),
        ("corners", "3"),
        ("calls", "3"),
    ] {
        assert_eq!(text(&game, 1, key), value, "{key}");
    }
    assert_eq!(lines(&game), ["Modules/tools.wasm: hello"]);
    // A new start begins with a new module.
    game.reset().unwrap();
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "calls"), "1");
}

#[test]
fn wrong_calls_are_told_and_the_module_goes_on() {
    let cases = [
        ("tools(ctx).run(\"nothing\")", "has no function nothing"),
        ("tools(ctx).run(\"add\", [1])", "add takes 2 values, not 1"),
        (
            "tools(ctx).run(\"add\", [1, 2, 3])",
            "add takes 2 values, not more",
        ),
        (
            "tools(ctx).run(\"add\", [1, \"a\"])",
            "value 2 is string, the function wants i32",
        ),
        (
            "tools(ctx).run(\"add\", [1, 2.5])",
            "value 2 is f32, the function wants i32",
        ),
        (
            "tools(ctx).run(\"far\", [ints(1)])",
            "outside the module's memory",
        ),
        (
            "tools(ctx).run(\"beyond\", [ints(1)])",
            "99 values from 0 are not inside a list of 1",
        ),
        (
            "tools(ctx).run(\"double\", [ctx.create_mesh(#{})])",
            "0 is a mesh, not a list",
        ),
        (
            "tools(ctx).run(\"triangle\", [ints(1)])",
            "0 is a list, not a mesh",
        ),
        (
            "ctx.get_module(\"Modules/no.wasm\")",
            "there is no module Modules/no.wasm",
        ),
    ];
    for (code, part) in cases {
        let mut game = tools(&format!(
            "fn start(ctx) {{ {code}; }}
             fn update(ctx) {{ ctx.state.count = tools(ctx).run(\"count\"); }}"
        ));
        game.set_script_errors_stop(false);
        steps(&mut game, 1);
        let told = lines(&game).concat();
        assert!(told.contains(part), "{code}: {told}");
    }
}

#[test]
fn a_module_that_hangs_or_breaks_down_is_stopped_and_starts_anew() {
    for (function, part) in [
        ("hang", "hang ran longer than 50 ms and was stopped"),
        ("break", "break broke down"),
    ] {
        let settings = ModuleSettings {
            call_ms: 50,
            ..Default::default()
        };
        let mut game = play(
            &format!(
                r#"fn update(ctx) {{
                    let m = tools(ctx);
                    ctx.state.ticks = ctx.frame;
                    if ctx.frame == 2 {{
                        try {{ m.run("{function}"); }} catch (error) {{ ctx.state.why = error; }}
                        ctx.state.stopped = m.stopped;
                        try {{ m.run("count"); }} catch (error) {{ ctx.state.after = error; }}
                        m.restart();
                        ctx.state.anew = m.run("count");
                    }}
                }}"#
            ),
            settings,
            TOOLS,
        );
        let start = Instant::now();
        steps(&mut game, 4);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(
            text(&game, 1, "why").contains(part),
            "{}",
            text(&game, 1, "why")
        );
        assert_eq!(text(&game, 1, "stopped"), "true");
        assert!(text(&game, 1, "after").contains("is stopped"));
        assert_eq!(text(&game, 1, "anew"), "1");
        assert_eq!(text(&game, 1, "ticks"), "4");
    }
}

#[test]
fn memory_and_the_scene_need_leave() {
    let mut game = tools("fn start(ctx) { ctx.state.eaten = tools(ctx).run(\"eat\"); }");
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "eaten"), "-1", "no room to grow");
    let load = |settings: ModuleSettings, code: &str| {
        let module = module("Modules/m.wasm", code, settings);
        crate::modules::GameModule::load(&module, &Default::default())
            .err()
            .map(|error| error.0)
            .unwrap_or_default()
    };
    let error = load(ModuleSettings::default(), MOVER);
    assert!(
        error.contains("add \"permissions\": [\"scene\"]"),
        "{error}"
    );
    let small = ModuleSettings {
        memory_mb: 0,
        ..Default::default()
    };
    assert!(load(small, TOOLS).contains("memory_mb is 1"));
    let error = load(
        ModuleSettings::default(),
        "(module (import \"wasi_snapshot_preview1\" \"fd_write\" (func)))",
    );
    assert!(error.contains("fd_write"), "nothing else is there: {error}");
    let broken = ModuleSource {
        path: "Modules/x.wasm".into(),
        bytes: Arc::new(b"not wasm".to_vec()),
        settings: ModuleSettings::default(),
    };
    let error = crate::modules::GameModule::load(&broken, &Default::default());
    assert!(error.err().unwrap().0.contains("not a WebAssembly module"));
}

/// Rays and places of many objects, as the SDK asks for them.
const MANY: &str = r#"(module
    (import "axiom_game" "objects_get_positions" (func $places (param i32 i32 i32)))
    (import "axiom_game" "objects_set_positions" (func $put (param i32 i32 i32)))
    (import "axiom_game" "scene_raycast"
        (func $ray (param i32 i32 f32 i64 i32 i32 i32)))
    (memory (export "memory") 1)
    ;; A ray down from a place, and the same with no direction.
    (data (i32.const 128) "\00\00\80\bf")
    (func (export "swap") (param $a i64) (param $b i64)
        (i64.store (i32.const 0) (local.get $a))
        (i64.store (i32.const 8) (local.get $b))
        (call $places (i32.const 0) (i32.const 2) (i32.const 64))
        (i64.store (i32.const 0) (local.get $b))
        (i64.store (i32.const 8) (local.get $a))
        (call $put (i32.const 0) (i32.const 2) (i32.const 64)))
    (func (export "below") (param $ignore i64) (param $x f32) (param $y f32) (param $z f32) (result i64)
        (f32.store (i32.const 256) (local.get $x))
        (f32.store (i32.const 260) (local.get $y))
        (f32.store (i32.const 264) (local.get $z))
        (f32.store (i32.const 272) (f32.load (i32.const 128)))
        (call $ray (i32.const 256) (i32.const 2) (f32.const 100) (local.get $ignore)
            (i32.const -1) (i32.const 1) (i32.const 512))
        (if (i64.ne (i64.load (i32.const 552)) (i64.const -1)) (then unreachable))
        (i64.load (i32.const 512)))
    (func (export "far") (result f32) (f32.load (i32.const 520)))
    (func (export "past") (call $places (i32.const 65532) (i32.const 1) (i32.const 0))))"#;

#[test]
fn a_module_casts_rays_and_moves_many_objects() {
    let leave = ModuleSettings {
        permissions: vec![Permission::Scene],
        ..Default::default()
    };
    let places = [
        (1, "Main", None, [0.0; 3]),
        (2, "Near", None, [0.0, 5.0, 0.0]),
        (3, "Far", None, [0.0, 1.0, 0.0]),
    ];
    let bodies = [2, 3].map(|node| {
        let body =
            serde_json::json!({"node": node, "half_extents": [0.5, 0.5, 0.5], "dynamic": false});
        serde_json::from_value(body).unwrap()
    });
    let source = r#"
        fn start(ctx) {
            let m = ctx.get_module("Modules/tools.wasm");
            let from = vec3(0, 10, 0);
            ctx.state.near = m.run("below", [-1, from]);
            ctx.state.distance = m.run("far", []);
            ctx.state.behind = m.run("below", [2, from]);
            m.run("swap", [2, 3]);
            ctx.state.swapped = m.run("below", [-1, from]);
            ctx.state.near_y = 2.y;
            ctx.state.said = "";
            try { m.run("past", []); } catch (error) { ctx.state.said = `${error}`; }
            try { m.run("swap", [2, 99]); } catch (error) { ctx.state.gone = `${error}`; }
        }"#;
    let source = source.replace("2.y", "near(2).y") + "\nfn near(id) { id }";
    let scripts = [script(1, "Main", &source)];
    let game = game_with(&scene(&places), bodies.to_vec(), &scripts, |setup| {
        setup.set_modules(&[module("Modules/tools.wasm", MANY, leave.clone())])
    });
    let mut game = game;
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "near"), "2");
    assert_eq!(text(&game, 1, "distance"), "4.5");
    assert_eq!(text(&game, 1, "behind"), "3");
    assert_eq!(text(&game, 1, "swapped"), "3");
    assert_eq!(text(&game, 1, "near_y"), "1.0");
    let said = text(&game, 1, "said");
    assert!(said.contains("outside the module's memory"), "{said}");
    let gone = text(&game, 1, "gone");
    assert!(gone.contains("object 99 is not in the game"), "{gone}");
}

#[test]
fn a_module_with_leave_changes_objects() {
    let settings = ModuleSettings {
        permissions: vec![Permission::Scene],
        ..Default::default()
    };
    let mut game = play(
        r#"fn start(ctx) {
            let m = tools(ctx);
            let door = m.run("door");
            m.run("lift", [door, 2.5]);
            ctx.state.y = door.y;
            ctx.state.seen = door.visible;
            try { m.run("nonsense", [door]); } catch (error) { ctx.state.why = error; }
            try { m.run("lift", [99, 1]); } catch (error) { ctx.state.who = error; }
        }"#,
        settings,
        MOVER,
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "y"), "3.5");
    assert_eq!(text(&game, 1, "seen"), "false");
    assert!(text(&game, 1, "why").contains("objects have no zzz"));
    assert!(text(&game, 1, "who").contains("object 99 is not in the game"));
}

fn until(game: &mut Game, key: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    while state(game, 1, key).is_unit() {
        assert!(
            Instant::now() < end,
            "{key} did not come: {:?}",
            lines(game)
        );
        std::thread::sleep(Duration::from_millis(1));
        steps(game, 1);
    }
}

#[test]
fn work_in_the_background_comes_back_between_ticks() {
    let settings = ModuleSettings {
        background_ms: 100,
        ..Default::default()
    };
    let mut game = play(
        r#"fn start(ctx) {
            let m = tools(ctx);
            ctx.state.list = ints([5, 6]);
            ctx.in_background(m, "double", [ctx.state.list], "on_done");
            // What the script does meanwhile the work does not see.
            ctx.state.same = "" + ctx.state.list.to_array();
            ctx.state.hung = m.start("hang", []);
            ctx.state.plain = m.start("add", [1, 2]);
        }
        fn on_done(ctx, count) { ctx.state.count = count; }
        fn update(ctx) {
            if ctx.state.hung.done { ctx.state.why = ctx.state.hung.error; }
            if ctx.state.plain.done { ctx.state.three = ctx.state.plain.result; }
        }"#,
        settings,
        TOOLS,
    );
    steps(&mut game, 1);
    assert_eq!(text(&game, 1, "same"), "[5, 6]");
    until(&mut game, "count");
    assert_eq!(text(&game, 1, "count"), "2");
    let list = state(&game, 1, "list").cast::<crate::buffers::Buffer>();
    assert_eq!(list.ints().unwrap()[..], [10, 12]);
    until(&mut game, "why");
    until(&mut game, "three");
    assert_eq!(text(&game, 1, "three"), "3.0");
    assert!(text(&game, 1, "why").contains("hang ran longer than 100 ms"));
    let told = lines(&game).concat();
    assert!(told.contains("in the background"), "{told}");
}

#[test]
fn cancelled_work_ends_and_a_reset_forgets_it() {
    let mut game = tools(
        r#"fn start(ctx) {
            ctx.state.job = tools(ctx).start("hang", []);
            ctx.state.ticks = 0;
        }
        fn update(ctx) {
            ctx.state.ticks += 1;
            if ctx.state.ticks == 3 { ctx.state.job.cancel(); }
            if ctx.state.job.done { ctx.state.why = ctx.state.job.error; }
        }"#,
    );
    steps(&mut game, 2);
    game.reset().unwrap();
    steps(&mut game, 1);
    until(&mut game, "why");
    assert!(text(&game, 1, "why").contains("was cancelled"));
}

#[test]
fn long_calls_do_not_hold_up_colliders() {
    let settings = ModuleSettings {
        background_ms: 2000,
        ..Default::default()
    };
    let mut game = play(
        r#"fn start(ctx) {
            for at in 0..6 { tools(ctx).start("forever", []); }
            ctx.collider_mesh = ctx.create_mesh(#{ vertices: [0.0, 0, 0, 0, 0, 1, 1, 0, 0], indices: [0, 1, 2] });
        }
        fn update(ctx) { ctx.state.ready = ctx.collider_ready; }"#,
        settings,
        "(module (func (export \"forever\") (loop (br 0))))",
    );
    let begin = std::time::Instant::now();
    while text(&game, 1, "ready") != "true" {
        steps(&mut game, 1);
        std::thread::sleep(Duration::from_millis(1));
        assert!(begin.elapsed().as_secs() < 60);
    }
    assert!(begin.elapsed() < Duration::from_millis(1500));
}

/// Every function of a module tried once; the errors scripts get.
fn errors(bytes: Vec<u8>, calls: &[&str]) -> Vec<String> {
    let calls: String = calls
        .iter()
        .map(|call| {
            format!(
                "try {{ {call}; ctx.state.said.push(\"fine\"); }} \
                 catch (error) {{ ctx.state.said.push(error); m.restart(); }}\n"
            )
        })
        .collect();
    let source = format!(
        "fn start(ctx) {{ let m = ctx.get_module(\"m.wasm\"); ctx.state.said = []; {calls} }}"
    );
    let modules = [ModuleSource {
        path: "m.wasm".into(),
        bytes: Arc::new(bytes),
        settings: ModuleSettings {
            memory_mb: 4,
            ..Default::default()
        },
    }];
    let mut game = game_with(
        &scene(&[(1, "A", None, [0.0; 3])]),
        vec![],
        &[script(1, "A", &source)],
        |setup| setup.set_modules(&modules),
    );
    steps(&mut game, 1);
    let said = state(&game, 1, "said").into_array().unwrap();
    said.iter().map(ToString::to_string).collect()
}

#[test]
fn a_module_that_breaks_down_says_why() {
    let code = r#"(module
        (import "axiom_game" "panic" (func $panic (param i32 i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "no start (src/lib.rs:7)")
        (func (export "axiom_start") (i32.store (i32.const 100) (i32.const 1)))
        (func (export "bad") (if (i32.load (i32.const 100))
          (then (call $panic (i32.const 0) (i32.const 23)))) unreachable)
        (func (export "eat") (if (i32.eq (memory.grow (i32.const 100)) (i32.const -1))
          (then unreachable)))
        (func (export "silent") unreachable))"#;
    let calls = ["m.run(\"bad\")", "m.run(\"eat\")", "m.run(\"silent\")"];
    let said = errors(wat::parse_str(code).unwrap(), &calls);
    assert!(
        said[0].contains("m.wasm: bad panicked: no start (src/lib.rs:7)"),
        "{said:?}"
    );
    assert!(
        said[1].contains("eat ran out of memory; it may take 4 MB (memory_mb"),
        "{said:?}"
    );
    assert!(said[2].contains("silent broke down"), "{said:?}");
    assert!(!said[2].contains("memory"), "{said:?}");
}

/// The same with a module of the SDK, given as `AXIOM_BOOM`.
#[test]
#[ignore = "needs a module built with the SDK"]
fn a_rust_module_that_panics_says_where() {
    let Some(path) = std::env::var_os("AXIOM_BOOM") else {
        return;
    };
    let calls = [
        "m.run(\"pick\", [floats(3), 5])",
        "m.run(\"why\")",
        "m.run(\"eat\", [16])",
    ];
    let said = errors(std::fs::read(path).unwrap(), &calls);
    for (said, why) in said
        .iter()
        .zip(["index is 5 (src/lib.rs:", "panicked: ", "4 MB"])
    {
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn a_module_gives_the_parts_of_a_mesh_their_materials() {
    let mut game = tools(
        r#"fn start(ctx) {
            let m = tools(ctx);
            let mesh = ctx.create_mesh(#{});
            m.run("parts", [mesh, 2, 8]);
            ctx.state.left = m.run("left") == ctx.memory_limit - ctx.memory_used;
            ctx.mesh = mesh;
            ctx.state.why = "";
            for wrong in [[mesh, 99, 8], [mesh, 1, 3], [mesh, -1, 8]] {
                try { m.run("parts", wrong); } catch (error) { ctx.state.why += error + "; "; }
            }
            // What a module set aside does not reach another mesh.
            let plain = ctx.create_mesh(#{});
            m.run("triangle", [plain]);
            let door = ctx.find("Door");
            door.mesh = plain;
        }"#,
    );
    steps(&mut game, 1);
    let parts = |node: u32| {
        let mut all = game.render_objects();
        let object = all.find(|object| object.node == node).unwrap();
        object.mesh.unwrap().data().unwrap().parts.clone()
    };
    let found = parts(1);
    assert_eq!(found.len(), 2);
    assert_eq!(
        (found[0].count, found[0].material.as_str()),
        (3, "Red.amat")
    );
    assert_eq!((found[1].start, found[1].material.as_str()), (3, ""));
    assert_eq!(parts(2).len(), 1);
    let why = text(&game, 1, "why");
    assert!(
        why.contains("at most 32 parts") && why.contains("no text"),
        "{why}"
    );
}

/// Compiled modules are kept on the disk; without a folder nothing is.
#[test]
fn compiled_modules_are_kept_for_the_next_start() {
    let folder = std::env::temp_dir().join(format!("axiom-module-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let bytes = wat::parse_str(TOOLS).unwrap();
    let engine = |folder: &std::path::Path| {
        let mut config = wasmtime::Config::new();
        config.cache(crate::modules::cache(folder));
        wasmtime::Engine::new(&config).unwrap()
    };
    let files = || {
        let mut found = 0;
        let mut folders = vec![folder.clone()];
        while let Some(next) = folders.pop() {
            for entry in std::fs::read_dir(next).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    folders.push(entry.path());
                } else if entry.path().extension().is_none() {
                    // The others count how often one was used.
                    found += 1;
                }
            }
        }
        found
    };
    wasmtime::Module::from_binary(&engine(&folder), &bytes).unwrap();
    assert!(files() > 0);
    let kept = files();
    wasmtime::Module::from_binary(&engine(&folder), &bytes).unwrap();
    assert_eq!(files(), kept, "found, not made again");
    let _ = std::fs::remove_dir_all(folder);
    assert!(crate::modules::cache(std::path::Path::new("not/from/the/root")).is_none());
}

/// A module is told that a mesh found no room; one that does not ask goes on
/// as it did.
#[test]
fn a_module_knows_whether_its_mesh_fitted() {
    let mut game = tools(
        r#"fn start(ctx) {
            let m = tools(ctx);
            let mesh = ctx.create_mesh(#{});
            m.run("triangle", [mesh]);
            ctx.state.first = m.run("fitted");
            ctx.state.rest = bytes(ctx.memory_limit - ctx.memory_used - 10);
            let other = ctx.create_mesh(#{});
            m.run("triangle", [other]);
            ctx.state.second = m.run("fitted");
            ctx.state.corners = `${mesh.vertex_count} ${other.vertex_count}`;
        }"#,
    );
    game.set_script_memory_limit(1024 * 1024);
    steps(&mut game, 1);
    let told = ["first", "second", "corners"].map(|key| text(&game, 1, key));
    assert_eq!(told, ["1", "0", "3 0"]);
}
