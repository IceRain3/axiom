//! Objects that join a running game: prefabs nobody counted, copies of
//! objects and scenes put into the running one.
use axiom_game::runtime::GameRuntime;
use axiom_game::BodySpec;
use axiom_physics::{ColliderShape, CollisionFilter};
use axiom_project::{Prefab, Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Bench {
    root: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn node(id: u32, name: &str, parent: Option<u32>, translation: [f32; 3]) -> Node {
    Node {
        id,
        name: name.into(),
        parent,
        transform: Transform {
            translation,
            ..Transform::default()
        },
        asset: None,
    }
}

fn ball(node: u32, dynamic: bool) -> BodySpec {
    BodySpec {
        node,
        half_extents: [0.5; 3],
        shape: ColliderShape::Sphere,
        collision: CollisionFilter::default(),
        dynamic,
        physics: Default::default(),
        collider: Default::default(),
    }
}

impl Bench {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("axiom-grow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["Prefabs", "Scenes"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let bench = Self { root };
        // A ball with a child and a script that counts its ticks.
        bench.script(
            "Shot.rhai",
            "fn fields() { #{ power: 1 } }\n\
             fn awake(ctx) { ctx.state.ticks = 0; ctx.globals.awake = (ctx.globals.awake ?? 0) + 1; }\n\
             fn update(ctx) { ctx.state.ticks += 1; }\n\
             fn power(ctx) { ctx.fields.power }\n\
             fn boost(ctx, by) { ctx.fields.power = by; }\n\
             fn ticks(ctx) { ctx.state.ticks }\n",
        );
        let mut project = bench.project(vec![
            node(1, "Shot", None, [0.0; 3]),
            node(2, "Tip", Some(1), [0.0, 0.0, 1.0]),
        ]);
        project = project
            .stage_collider(1, Some(ball(1, true)))
            .and_then(|project| project.stage_script(1, Some("Shot.rhai".into())))
            .unwrap();
        let clip = project.export_objects(&[1]).unwrap();
        let prefab = Prefab {
            version: 1,
            clip,
            high_key: 0,
        };
        prefab.save(&bench.root, "Prefabs/Shot.aprefab").unwrap();
        bench
    }

    fn script(&self, path: &str, code: &str) {
        std::fs::write(self.root.join(path), code).unwrap();
    }

    fn project(&self, nodes: Vec<Node>) -> Project {
        let ids: Vec<u32> = nodes.iter().map(|node| node.id).collect();
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut project = Project::from_scene(&self.root, &scene, None, None).unwrap();
        project.empty_nodes.extend(ids);
        project
    }

    /// A scene of a host object with `code`, and a fixed ball "Rock" with
    /// a child.
    fn play(&self, code: &str) -> GameRuntime {
        self.script("Main.rhai", code);
        let project = self
            .project(vec![
                node(1, "Main", None, [0.0; 3]),
                node(2, "Rock", None, [5.0, 0.0, 0.0]),
                node(3, "Moss", Some(2), [0.0, 1.0, 0.0]),
            ])
            .stage_collider(2, Some(ball(2, false)))
            .and_then(|project| project.stage_script(1, Some("Main.rhai".into())))
            .unwrap();
        let input = ProjectSettings::default().compile_input().unwrap();
        let playable = project.for_play(&self.root).unwrap();
        let game = playable.project.start_project_game(&self.root, &input);
        game.unwrap()
    }
}

fn run(game: &mut GameRuntime, ticks: usize) {
    for _ in 0..ticks {
        game.advance(1.0 / 60.0).unwrap();
        // What a build in the background needs of a real frame.
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// What the scripts saved since the last look, over what they saved before.
fn look(game: &GameRuntime, seen: &mut BTreeMap<String, Value>) {
    seen.extend(game.game().take_changed_saves().unwrap_or_default());
}

/// Tick until the scripts saved `name` as `wanted`.
fn until(game: &mut GameRuntime, name: &str, wanted: Value) -> BTreeMap<String, Value> {
    let mut seen = BTreeMap::new();
    for _ in 0..2000 {
        run(game, 1);
        look(game, &mut seen);
        if seen.get(name) == Some(&wanted) {
            return seen;
        }
    }
    let logs: Vec<String> = game
        .game()
        .drain_script_logs()
        .iter()
        .map(|log| format!("{log:?}"))
        .collect();
    panic!("{name} never was {wanted}: {seen:?} {logs:?}");
}

#[test]
fn a_prefab_nobody_counted_is_made_as_often_as_asked() {
    let bench = Bench::new("many");
    // The path is put together: nothing prepares it before the start.
    let mut game = bench.play(
        r#"fn start(ctx) {
            let made = [];
            for at in 0..500 {
                made.push(ctx.instantiate("Prefabs/Sh" + "ot", vec3(at * 2.0, 50, 0)));
            }
            ctx.save("made", made.filter(|id| id >= 0).len());
            let last = made[499];
            ctx.save("x", last.position.x);
            ctx.save("children", last.children.len());
            ctx.state.last = last;
        }
        fn update(ctx) {
            let last = ctx.state.last;
            ctx.save("falls", last.position.y < 49.9);
            ctx.save("ticks", last.invoke("ticks"));
            ctx.save("awake", ctx.globals.awake);
        }"#,
    );
    let seen = until(&mut game, "ticks", json!(20));
    assert_eq!(seen["made"], 500);
    assert_eq!(seen["awake"], 500);
    assert_eq!(seen["x"], 998.0);
    assert_eq!(seen["children"], 1);
    assert_eq!(seen["falls"], true);
    // The scene starts over: they are not in the game, but wait.
    let objects = game.game().stage_size();
    game.reset().unwrap();
    let seen = until(&mut game, "ticks", json!(5));
    assert_eq!((&seen["made"], &seen["awake"]), (&json!(500), &json!(500)));
    let more = game.game().stage_size() - objects;
    assert!(more < objects, "{objects} objects, then {more} more");
}

/// Every build costs much the same, so a burst takes few of them.
#[test]
fn many_instances_at_once_take_few_builds() {
    let bench = Bench::new("burst");
    let mut game = bench.play(
        r#"fn update(ctx) {
            if ctx.frame == 5 {
                for at in 0..30 { ctx.instantiate("Prefabs/Sh" + "ot", vec3(at * 2.0, 50, 0)); }
                ctx.save("made", 30);
            }
        }"#,
    );
    let before = game.game().build_waits();
    until(&mut game, "made", json!(30));
    let waits = game.game().build_waits() - before;
    // The first alone, then at least eight each time.
    assert!((1..=5).contains(&waits), "the script waited {waits} times");
}

#[test]
fn a_missing_prefab_is_an_error_with_its_name() {
    let bench = Bench::new("missing");
    let mut game = bench.play(r#"fn start(ctx) { ctx.instantiate("Prefabs/No" + "ne", vec3()); }"#);
    let error = game.advance(1.0 / 60.0).unwrap_err().to_string();
    assert!(error.contains("Prefabs/None.aprefab"), "{error}");
    assert!(error.contains("not found"), "{error}");
}

#[test]
fn any_object_is_copied_as_it_is_now() {
    let bench = Bench::new("copy");
    let mut game = bench.play(
        r#"fn start(ctx) {
            let rock = ctx.find("Rock");
            rock.name = "Stone";
            rock.tag = "hard";
            let copy = ctx.instantiate(rock, vec3(0, 3, 0));
            ctx.save("name", copy.name);
            ctx.save("tag", copy.tag);
            ctx.save("own", copy != rock);
            ctx.save("place", copy.position.y);
            ctx.save("moss", copy.children[0].name);
            ctx.save("stays", rock.position.x);
            // A copy of a copy, beside it.
            let second = ctx.instantiate(copy);
            ctx.save("second", second.position.y);
            ctx.save("all", ctx.find_all("Stone").len());
            // Of an instance with a script, with its values and speed.
            let shot = ctx.instantiate("Prefabs/Shot", vec3(9, 9, 9));
            shot.invoke("boost", 7);
            shot.velocity = vec3(0, 0, 4);
            let twin = ctx.instantiate(shot, vec3(20, 9, 9));
            ctx.save("power", twin.invoke("power"));
            ctx.save("speed", twin.velocity.z);
            rock.destroy();
        }
        fn update(ctx) {
            let hit = ctx.raycast(vec3(0, 10, 0), vec3(0, -1, 0), 20.0);
            ctx.save("hit", if hit == () { "" } else { hit.id.name });
            ctx.save("left", ctx.find_all("Stone").len());
        }"#,
    );
    let seen = until(&mut game, "left", json!(2));
    let wanted = json!({"name": "Stone", "tag": "hard", "own": true, "place": 3.0,
        "moss": "Moss", "stays": 5.0, "second": 3.0, "all": 3, "power": 7, "speed": 4.0,
        "hit": "Stone"});
    for (key, value) in wanted.as_object().unwrap() {
        assert_eq!(&seen[key], value, "{key}: {seen:?}");
    }
}

#[test]
fn a_scene_joins_the_running_one_and_leaves_again() {
    let bench = Bench::new("scene");
    bench.script(
        "Lamp.rhai",
        "fn start(ctx) { ctx.globals.lamps = (ctx.globals.lamps ?? 0) + 1; }\n\
         fn on_destroy(ctx) { ctx.globals.lamps -= 1; }",
    );
    let cave = bench
        .project(vec![
            node(1, "Floor", None, [0.0; 3]),
            node(2, "Lamp", Some(1), [0.0, 2.0, 0.0]),
            node(3, "Sign", None, [1.0, 0.0, 0.0]),
        ])
        .stage_collider(1, Some(ball(1, false)))
        .and_then(|project| project.stage_script(2, Some("Lamp.rhai".into())))
        .unwrap();
    cave.save_new(&bench.root.join("Scenes/Cave.ascene"), &BTreeMap::new())
        .unwrap();
    let mut game = bench.play(
        r#"fn start(ctx) {
            ctx.state.cave = ctx.add_scene("Scenes/Cave", vec3(100, 0, 0), "entered");
            ctx.save("at once", ctx.state.cave.ready);
            ctx.save("before", ctx.find("Lamp"));
        }
        fn entered(ctx, root) {
            ctx.save("root", root.name);
            ctx.save("progress", ctx.state.cave.progress);
            ctx.save("same", ctx.state.cave.root == root);
            ctx.save("lamp", ctx.find("Lamp").position.x);
            ctx.save("sign", ctx.find("Sign").position.x);
            ctx.after(0.1, "out");
        }
        fn out(ctx) {
            ctx.save("lamps", ctx.globals.lamps);
            ctx.save("ground", ctx.raycast(vec3(100, 9, 0), vec3(0, -1, 0), 20.0) != ());
            ctx.state.cave.unload();
            ctx.after(0.1, "after");
        }
        fn after(ctx) {
            ctx.save("ready", ctx.state.cave.ready);
            ctx.save("gone", ctx.find("Lamp"));
            ctx.save("lamps after", ctx.globals.lamps);
            ctx.save("no ground", ctx.raycast(vec3(100, 9, 0), vec3(0, -1, 0), 20.0) == ());
            ctx.save("times", (ctx.globals.times ?? 0) + 1);
            ctx.globals.times = (ctx.globals.times ?? 0) + 1;
            if ctx.globals.times < 5 {
                ctx.state.cave = ctx.add_scene("Scenes/Cave", vec3(100, 0, 0), "entered");
            }
        }"#,
    );
    let before = game.game().stage_size();
    let seen = until(&mut game, "times", json!(5));
    let wanted = json!({"at once": false, "before": -1, "root": "Cave", "progress": 1.0,
        "same": true, "lamp": 100.0, "sign": 101.0, "lamps": 1, "ground": true,
        "ready": false, "gone": -1, "lamps after": 0, "no ground": true});
    for (key, value) in wanted.as_object().unwrap() {
        assert_eq!(&seen[key], value, "{key}: {seen:?}");
    }
    // An unloaded scene takes no memory.
    run(&mut game, 2);
    assert_eq!(game.game().stage_size(), before);
}

#[test]
fn a_scene_that_cannot_be_loaded_says_why() {
    let bench = Bench::new("broken");
    std::fs::write(bench.root.join("Scenes/Bad.ascene"), "{").unwrap();
    let mut game = bench.play(
        r#"fn start(ctx) { ctx.state.bad = ctx.add_scene("Scenes/Bad"); ctx.state.none = ctx.add_scene("Scenes/None"); }
        fn update(ctx) {
            let bad = ctx.state.bad;
            ctx.save("ended", bad.error != () && ctx.state.none.error != ());
            if bad.error != () && ctx.state.none.error != () {
                ctx.save("ready", bad.ready || bad.root != -1);
                ctx.save("why", ctx.state.none.error);
            }
        }"#,
    );
    let seen = until(&mut game, "ended", json!(true));
    assert_eq!(seen["ready"], false);
    let why = seen["why"].as_str().unwrap();
    assert!(why.contains("there is no scene Scenes/None"), "{why}");
}

#[test]
fn components_come_and_go_while_the_game_runs() {
    let bench = Bench::new("parts");
    let mut game = bench.play(
        r#"fn start(ctx) {
            let rock = ctx.find("Rock");
            ctx.save("light before", rock.has_component("Light"));
            rock.add_component("Light", #{ intensity: 3.0, range: 7 });
            ctx.save("light", rock.light_intensity);
            ctx.save("range", rock.component_settings("Light").range);
            rock.set_component("Light", #{ intensity: 5 });
            ctx.save("brighter", rock.light_intensity);
            ctx.save("still", rock.light_range);
            rock.remove_component("Light");
            ctx.save("dark", rock.light_intensity == ());
            // A body for an object without one, and it falls.
            let moss = ctx.find("Moss");
            moss.parent = -1;
            moss.position = vec3(-5, 20, 0);
            moss.add_component("Sphere Collider", #{ radius: 0.5, friction: 0.2 });
            moss.add_component("Rigidbody", #{ mass: 3 });
            ctx.save("mass", moss.mass);
            ctx.save("radius", moss.component_settings("Sphere Collider").radius);
            ctx.state.moss = moss;
            // Hung on the rock by a joint, it stays there.
            let shot = ctx.instantiate("Prefabs/Shot", vec3(5, -1.5, 0));
            shot.add_component("Fixed Joint", #{ connected_body: rock });
            ctx.state.shot = shot;
        }
        fn update(ctx) {
            if ctx.frame == 30 {
                ctx.save("fell", ctx.state.moss.y < 19.0);
                ctx.save("holds", ctx.state.shot.y > -1.7);
                ctx.state.shot.remove_component("Fixed Joint");
                ctx.state.speed = ctx.state.moss.vy;
                ctx.state.moss.set_component("Rigidbody", #{ damping: 0.0 });
                ctx.save("goes on", ctx.state.moss.vy == ctx.state.speed);
            }
            if ctx.frame == 60 {
                ctx.save("let go", ctx.state.shot.y < -1.7);
                ctx.state.moss.remove_component("Rigidbody");
                ctx.state.at = ctx.state.moss.y;
            }
            if ctx.frame == 70 {
                ctx.save("stands", (ctx.state.moss.y - ctx.state.at).abs() < 0.001);
                ctx.save("done", (ctx.load("done") ?? 0) + 1);
            }
        }"#,
    );
    // Twice: a restart takes every change back.
    for round in 0..2 {
        let seen = until(&mut game, "done", json!(round + 1));
        let wanted = json!({"light before": false, "light": 3.0, "range": 7.0, "brighter": 5.0,
            "still": 7.0, "dark": true, "mass": 3.0, "radius": 0.5, "fell": true, "holds": true,
            "goes on": true, "let go": true, "stands": true});
        for (key, value) in wanted.as_object().unwrap() {
            assert_eq!(&seen[key], value, "{round} {key}: {seen:?}");
        }
        game.reset().unwrap();
    }
}

#[test]
fn scripts_and_scene_parts_are_added_and_removed() {
    let bench = Bench::new("scripts");
    bench.script(
        "Spin.rhai",
        "fn fields() { #{ by: 1 } }\n\
         fn awake(ctx) { ctx.globals.log += \"awake \"; }\n\
         fn start(ctx) { ctx.globals.log += \"start \"; }\n\
         fn update(ctx) { ctx.globals.turns += ctx.fields.by; }\n\
         fn on_destroy(ctx) { ctx.globals.log += \"destroy \"; }",
    );
    let mut game = bench.play(
        r#"fn awake(ctx) { ctx.globals.log = ""; ctx.globals.turns = 0; }
        fn start(ctx) {
            let rock = ctx.find("Rock");
            rock.add_component("Spin.rhai", #{ by: 5 });
            ctx.save("on", rock.has_component("Spin.rhai"));
            // What components of other kinds are on it stays.
            rock.add_component("Look At Constraint", #{ sources: [#{ object: ctx.find("Main") }] });
            ctx.save("constraint", rock.has_component("Look At Constraint"));
            ctx.save("collider", rock.has_component("Sphere Collider"));
            // A copy has them too.
            ctx.save("copied", ctx.instantiate(rock).has_component("Spin.rhai"));
        }
        fn update(ctx) {
            if ctx.frame == 10 {
                ctx.save("turns", ctx.globals.turns > 40);
                ctx.find("Rock").remove_component("Spin.rhai");
                ctx.save("log", ctx.globals.log);
                ctx.save("off", ctx.find("Rock").has_component("Spin.rhai"));
                ctx.save("round", (ctx.load("round") ?? 0) + 1);
            }
        }"#,
    );
    for round in 0..2 {
        let seen = until(&mut game, "round", json!(round + 1));
        let wanted = json!({"on": true, "off": false, "constraint": true, "collider": true, "copied": true,
            "turns": true, "log": "awake awake start start destroy "});
        for (key, value) in wanted.as_object().unwrap() {
            assert_eq!(&seen[key], value, "{round} {key}: {seen:?}");
        }
        game.reset().unwrap();
    }
}

#[test]
fn wrong_components_say_what_is_wrong() {
    let bench = Bench::new("wrong");
    for (code, why) in [
        (
            r#"ctx.add_component("Jetpack")"#,
            "there is no component \"Jetpack\"",
        ),
        (
            r#"ctx.add_component("Light", #{ intensity: "much" })"#,
            "Light: ",
        ),
        (
            r#"ctx.add_component("Box Collider", #{ sise: 2 })"#,
            "unknown field `sise`",
        ),
        (
            r#"ctx.add_component("Box Collider", #{ size: vec3(0, 1, 1) })"#,
            "size of a collider is from 0.002 to 20000, not 0",
        ),
        (r#"ctx.remove_component("Light")"#, "has no such component"),
        (r#"ctx.add_component("None.rhai")"#, "None.rhai"),
        (r#"ctx.material = "../secret.png""#, "in the project"),
        (r#"ctx.material = 5"#, "path of a file"),
    ] {
        let mut game = bench.play(&format!("fn start(ctx) {{ {code}; }}"));
        let error = game.advance(1.0 / 60.0).unwrap_err().to_string();
        assert!(error.contains(why), "{code}: {error}");
    }
}

#[test]
fn modules_create_change_and_load_too() {
    let bench = Bench::new("module");
    let cave = bench.project(vec![node(1, "Lamp", None, [0.0; 3])]);
    cave.save_new(&bench.root.join("Scenes/Cave.ascene"), &BTreeMap::new())
        .unwrap();
    // Texts at their places: name, length.
    let texts = [
        "Prefabs/Shot",
        "Light",
        r#"{"intensity": 4}"#,
        "Scenes/Cave",
        "material",
        "Materials/Red.amat",
    ];
    let mut data = String::new();
    let mut places = Vec::new();
    for text in texts {
        places.push(format!(
            "(i32.const {}) (i32.const {})",
            data.len(),
            text.len()
        ));
        data += text;
    }
    let [shot, light, json, cave, key, red] = &places[..] else {
        unreachable!()
    };
    let at = "(f32.const 7) (f32.const 0) (f32.const 0)";
    let wat = format!(
        r#"(module
        (import "axiom_game" "object_spawn" (func $spawn (param i32 i32 f32 f32 f32) (result i64)))
        (import "axiom_game" "object_copy" (func $copy (param i64 f32 f32 f32) (result i64)))
        (import "axiom_game" "object_destroy" (func $destroy (param i64)))
        (import "axiom_game" "object_component" (func $part (param i64 i32 i32 i32 i32)))
        (import "axiom_game" "object_set_text" (func $text (param i64 i32 i32 i32 i32)))
        (import "axiom_game" "object_create" (func $create (param i32 i32 f32 f32 f32) (result i64)))
        (import "axiom_game" "object_component_enable" (func $enable (param i64 i32 i32 i32)))
        (import "axiom_game" "object_component_read" (func $read (param i64 i32 i32 i32 i32) (result i32)))
        (import "axiom_game" "scene_add" (func $add (param i32 i32 f32 f32 f32)))
        (import "axiom_game" "scene_progress" (func $progress (param i32 i32) (result f64)))
        (import "axiom_game" "scene_unload" (func $unload (param i32 i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "{}")
        (func (export "make") (result i64) (local $id i64)
          (local.set $id (call $spawn {shot} {at}))
          (call $part (local.get $id) {light} {json})
          (call $text (local.get $id) {key} {red})
          (local.get $id))
        (func (export "copy") (param i64) (result i64) (call $copy (local.get 0) {at}))
        (func (export "end") (param i64) (call $destroy (local.get 0)))
        (func (export "dim") (param i64) (call $part (local.get 0) {light} (i32.const 0) (i32.const -1)))
        (func (export "empty") (result i64) (call $create {light} {at}))
        (func (export "switch") (param i64 i32) (call $enable (local.get 0) {light} (local.get 1)))
        (func (export "read") (param i64) (result i32)
          (call $read (local.get 0) {light} (i32.const 1000) (i32.const 2000)))
        (func (export "add") (call $add {cave} {at}))
        (func (export "progress") (result f64) (call $progress {cave}))
        (func (export "unload") (call $unload {cave})))"#,
        data.replace('"', "\\\"")
    );
    std::fs::write(bench.root.join("make.wasm"), wat::parse_str(&wat).unwrap()).unwrap();
    std::fs::write(
        bench.root.join("make.wasm.json"),
        r#"{"permissions": ["scene"], "call_ms": 5000}"#,
    )
    .unwrap();
    let mut game = bench.play(
        r#"fn start(ctx) {
            let m = ctx.get_module("make.wasm");
            ctx.state.m = m;
            let shot = m.run("make");
            ctx.save("place", shot.position.x);
            ctx.save("awake", ctx.globals.awake);
            ctx.save("light", shot.light_intensity);
            ctx.save("material", shot.material);
            let empty = m.run("empty");
            ctx.save("empty", [empty.name, empty.x, m.run("read", [empty])]);
            ctx.save("read", m.run("read", [shot]) > 50);
            m.run("switch", [shot, 0]);
            ctx.save("switched", shot.light_intensity == () && shot.has_component("Light"));
            m.run("switch", [shot, 1]);
            let copy = m.run("copy", [shot]);
            ctx.save("copy", copy.light_intensity);
            m.run("dim", [copy]);
            ctx.save("dim", copy.light_intensity == () && shot.light_intensity == 4.0);
            m.run("end", [copy]);
            ctx.state.copy = copy;
            m.run("add");
        }
        fn update(ctx) {
            let m = ctx.state.m;
            let at = m.run("progress");
            if at > 1.0 {
                ctx.save("lamp", ctx.find("Lamp").position.x);
                ctx.save("ended", !ctx.exists(ctx.state.copy));
                m.run("unload");
                ctx.after(0.1, "after");
            }
        }
        fn after(ctx) {
            ctx.save("gone", ctx.find("Lamp"));
            ctx.save("over", ctx.state.m.run("progress") < 0.0);
        }"#,
    );
    let seen = until(&mut game, "over", json!(true));
    let wanted = json!({"empty": ["Light", 7.0, -1], "read": true, "switched": true, "place": 7.0, "awake": 1, "light": 4.0, "material": "Materials/Red.amat",
        "copy": 4.0, "dim": true, "lamp": 7.0, "ended": true, "gone": -1});
    for (key, value) in wanted.as_object().unwrap() {
        assert_eq!(&seen[key], value, "{key}: {seen:?}");
    }
}

#[test]
fn objects_are_made_of_parts_copied_and_let_go() {
    let bench = Bench::new("made");
    bench.script(
        "Name.rhai",
        "fn fields() { #{ whose: -1 } }\nfn name(ctx) { if ctx.fields.whose == -1 { \"nobody\" } else { ctx.fields.whose.name } }",
    );
    let mut game = bench.play(
        r#"fn start(ctx) {
            let cart = ctx.create_object("Cart", vec3(0, 5, 0));
            ctx.save("name", cart.name);
            ctx.save("place", cart.position.y);
            let seat = ctx.create_object("Seat", vec3(0, 6, 0), cart);
            seat.add_component("Light", #{ intensity: 2 });
            let shot = ctx.instantiate("Prefabs/Shot", vec3(1, 5, 0));
            shot.parent = seat;
            cart.add_component("Name.rhai", #{ whose: seat });
            ctx.save("whose", cart.invoke("name"));
            // The copy has what was put on and under it since.
            let twin = ctx.instantiate(cart, vec3(50, 5, 0));
            seat.name = "Old seat";
            ctx.save("children", twin.children.len());
            let twin_seat = twin.child("Seat");
            ctx.save("light", twin_seat.light_intensity);
            ctx.save("part", twin.child("Tip").position.x);
            ctx.save("own", twin.invoke("name"));
            // What is gone from the original is not in the copy.
            seat.destroy();
            ctx.state.cart = cart;
            ctx.state.seat = seat;
            ctx.after(0.1, "later");
        }
        fn later(ctx) {
            let third = ctx.instantiate(ctx.state.cart);
            ctx.save("exists", ctx.exists(ctx.state.seat));
            try { ctx.state.seat.name = "x"; } catch (error) { ctx.save("why", error); }
            ctx.after(0.1, "last");
            ctx.state.third = third;
        }
        fn last(ctx) { ctx.save("third", ctx.state.third.children.len()); }"#,
    );
    let seen = until(&mut game, "third", json!(0));
    let wanted = json!({"name": "Cart", "place": 5.0, "whose": "Seat", "children": 1,
        "light": 2.0, "part": 51.0, "own": "Seat", "exists": false});
    for (key, value) in wanted.as_object().unwrap() {
        assert_eq!(&seen[key], value, "{key}: {seen:?}");
    }
    let why = seen["why"].as_str().unwrap();
    assert!(why.contains("it was destroyed"), "{why}");
}

#[test]
fn an_old_reference_does_not_mean_a_new_object() {
    let bench = Bench::new("stale");
    let mut game = bench.play(
        r#"fn start(ctx) {
            ctx.state.old = [];
            for at in 0..40 { ctx.state.old.push(ctx.instantiate("Prefabs/Shot")); }
            for id in ctx.state.old { id.destroy(); }
        }
        fn update(ctx) {
            if ctx.frame != 5 { return; }
            let fresh = [];
            for at in 0..40 { fresh.push(ctx.instantiate("Prefabs/Shot")); }
            let alive = 0;
            let live = 0;
            for id in ctx.state.old { if ctx.exists(id) { alive += 1; } }
            for id in fresh { if ctx.exists(id) { live += 1; } }
            ctx.save("alive", alive);
            ctx.save("new", live);
            let same = 0;
            for id in ctx.state.old { if id in fresh { same += 1; } }
            ctx.save("same", same);
            ctx.save("done", true);
        }"#,
    );
    let seen = until(&mut game, "done", json!(true));
    assert_eq!((&seen["alive"], &seen["same"]), (&json!(0), &json!(0)));
    assert_eq!(seen["new"], 40);
}

#[test]
fn components_are_switched_and_read_as_they_are_now() {
    let bench = Bench::new("switch");
    let mut game = bench.play(
        r#"fn start(ctx) {
            let rock = ctx.find("Rock");
            rock.add_component("Light", #{ intensity: 3, range: 9, color: color(0.5, 1, 0) });
            ctx.save("green", rock.light_color.g);
            rock.add_component("Halo", #{ color: color(1, 0, 0), size: 2 });
            rock.add_component("Billboard Renderer", #{});
            ctx.save("halo", rock.component_settings("Halo").size);
            rock.light_intensity = 7;
            ctx.save("now", rock.component_settings("Light").intensity);
            rock.set_component("Light", #{ range: 4 });
            ctx.save("kept", rock.light_intensity);
            rock.enable_component("Light", false);
            ctx.save("off", rock.light_intensity == () && !rock.component_enabled("Light") && rock.has_component("Light"));
            rock.enable_component("Light", true);
            ctx.save("on", [rock.light_intensity, rock.light_range]);
            // A collider that is off lets things through.
            rock.enable_component("Sphere Collider", false);
            ctx.save("through", ctx.raycast(vec3(5, 9, 0), vec3(0, -1, 0), 20.0) == ());
            rock.enable_component("Sphere Collider", true);
            ctx.save("solid", ctx.raycast(vec3(5, 9, 0), vec3(0, -1, 0), 20.0) != ());
            // Scripts and their fields go the same way.
            let shot = ctx.instantiate("Prefabs/Shot", vec3(0, 90, 0));
            shot.set_component("Shot.rhai", #{ power: 4 });
            ctx.save("field", [shot.component_settings("Shot.rhai").power, shot.invoke("power")]);
            shot.enable_component("Shot.rhai", false);
            ctx.state.shot = shot;
            shot.mass = 12.0;
            ctx.save("mass", shot.component_settings("Rigidbody").mass);
            try { rock.set_component("Camera", #{}); } catch (error) { ctx.save("why", error); }
        }
        fn update(ctx) {
            if ctx.frame == 20 {
                ctx.save("still", ctx.state.shot.invoke("ticks"));
                ctx.state.shot.enable_component("Shot.rhai", true);
            }
            if ctx.frame == 40 { ctx.save("goes", ctx.state.shot.invoke("ticks") > 10); }
        }"#,
    );
    let seen = until(&mut game, "goes", json!(true));
    let wanted = json!({"green": 1.0, "halo": 2.0, "now": 7.0, "kept": 7.0, "off": true, "on": [7.0, 4.0], "through": true,
        "solid": true, "field": [4, 4], "mass": 12.0, "still": 0});
    for (key, value) in wanted.as_object().unwrap() {
        assert_eq!(&seen[key], value, "{key}: {seen:?}");
    }
    assert!(seen["why"].as_str().unwrap().contains("has no Camera"));
}

/// A thousand objects a second come and go.
#[test]
fn waves_of_objects_leave_nothing_behind() {
    let bench = Bench::new("waves");
    let mut game = bench.play(
        r#"fn update(ctx) {
            for at in 0..17 {
                let shot = if at % 2 == 0 { ctx.instantiate("Prefabs/Shot", vec3(at * 2, 50, ctx.frame % 60)) }
                    else { ctx.create_object("Thing", vec3(at, 0, 0)) };
                shot.destroy(0.2);
            }
        }"#,
    );
    game.set_wait_for_background(true);
    let mut sizes = Vec::new();
    for _ in 0..12 {
        for _ in 0..60 {
            game.advance(1.0 / 60.0).unwrap();
        }
        game.game().drain_growth();
        sizes.push(game.game().stage_size());
    }
    assert!(sizes[4..].iter().all(|size| *size == sizes[4]), "{sizes:?}");
    assert!(game.game().drain_script_logs().is_empty());
}

#[test]
fn elements_changed_in_place_are_read_copied_and_put_back() {
    let bench = Bench::new("elements");
    let mut game = bench.play(
        r#"fn start(ctx) {
            let rock = ctx.find("Rock");
            rock.add_component("Image", #{ color: color(1, 1, 1) });
            rock.color = color(0, 1, 0, 0.5);
            rock.fill = 0.25;
            ctx.save("now", rock.component_settings("Image").fill_amount);
            rock.set_component("Image", #{ preserve_aspect: true });
            ctx.save("kept", [rock.fill, rock.color.g, rock.alpha]);
            let twin = ctx.instantiate(rock);
            twin.fill = 0.75;
            ctx.save("twin", [twin.color.r, twin.alpha, twin.fill, rock.fill]);
            // Another component leaves the rest as it is.
            rock.ui_position = [30, 40];
            rock.add_component("Button", #{});
            rock.interactable = false;
            rock.add_component("Shadow", #{});
            ctx.save("place", [rock.ui_position.y, rock.fill, rock.interactable]);
            rock.remove_component("Image");
            ctx.save("gone", rock.fill == ());
            ctx.save("done", true);
        }"#,
    );
    {
        let seen = until(&mut game, "done", json!(true));
        let wanted = json!({"now": 0.25, "kept": [0.25, 1.0, 0.5],
            "twin": [0.0, 0.5, 0.75, 0.25], "gone": true,
            "place": [40.0, 0.25, false]});
        for (key, value) in wanted.as_object().unwrap() {
            assert_eq!(&seen[key], value, "{key}: {seen:?}");
        }
        game.reset().unwrap();
        let ui = game.game().ui_components();
        assert!(ui.is_none_or(|ui| !ui.images.contains_key(&2)));
    }
}

/// Mesh Colliders and joints as scripts add them to objects made by code.
#[test]
fn colliders_and_joints_of_made_objects_work() {
    let bench = Bench::new("solid");
    let mut game = bench.play(
        r#"
        fn ball(ctx, name, at) {
            let ball = ctx.create_object(name, at);
            ball.add_component("Sphere Collider", #{ radius: 0.25 });
            ball.add_component("Rigidbody", #{ rotate: true });
            ball
        }
        fn start(ctx) {
            // Three ways to say which mesh, 10 m apart.
            let own = ctx.create_object("Own", vec3(0, 0, 0));
            own.model = "Cube";
            own.add_component("Mesh Collider");
            let path = ctx.create_object("Path", vec3(10, 0, 0));
            path.add_component("Mesh Collider", #{ mesh: "__axiom_builtin__/cube.json" });
            let name = ctx.create_object("Name", vec3(20, 0, 0));
            name.add_component("Mesh Collider", #{ mesh: "Cube" });
            for x in [0, 10, 20] {
                ball(ctx, "Ball" + x, vec3(x, 2, 0));
            }
            // As large as the object is now.
            let wide = ctx.create_object("Wide", vec3(40, 0, 0));
            wide.model = "Cube";
            wide.scale = vec3(4, 1, 4);
            wide.add_component("Box Collider");
            // One without any mesh.
            let none = ctx.create_object("Nothing", vec3(30, 0, 0));
            none.add_component("Mesh Collider");
            // Joints bring the Rigidbody.
            let door = ctx.create_object("Door", vec3(0, 20, 0));
            door.add_component("Hinge Joint", #{ anchor: [-1.0, 0.0, 0.0], axis: [0.0, 0.0, 1.0] });
            let bob = ctx.create_object("Bob", vec3(5, 20, 0));
            bob.add_component("Spring Joint");
            ctx.save("spring", [bob.component_settings("Spring Joint").spring,
                bob.component_settings("Spring Joint").damper]);
            ctx.save("bodies", [door.has_component("Rigidbody"), bob.has_component("Rigidbody")]);
            let rays = [];
            ctx.after(0.05, "look");
            ctx.after(3.0, "over");
        }
        fn look(ctx) {
            let rays = [];
            for x in [0, 10, 20, 30, 41.7] {
                let hit = ctx.raycast(vec3(x + 0.1, 0.9, 0.1), vec3(0, -1, 0), 5.0);
                rays.push(if hit == () { () } else { hit.point.y });
            }
            ctx.save("rays", rays);
        }
        fn over(ctx) {
            ctx.save("balls", [ctx.find("Ball0").y, ctx.find("Ball10").y, ctx.find("Ball20").y]);
            let door = ctx.find("Door");
            ctx.save("door", (door.position - vec3(-1, 20, 0)).length);
            ctx.save("bob", ctx.find("Bob").y);
            ctx.save("over", true);
        }"#,
    );
    let seen = until(&mut game, "over", json!(true));
    let near = |value: &Value, wanted: f64, error: f64| {
        let value = value.as_f64().unwrap_or_else(|| panic!("{value} {seen:?}"));
        assert!((value - wanted).abs() < error, "{value} {wanted}: {seen:?}");
    };
    for at in 0..3 {
        near(&seen["rays"][at], 0.5, 0.01);
        near(&seen["balls"][at], 0.75, 0.02);
    }
    assert_eq!(seen["rays"][3], Value::Null);
    near(&seen["rays"][4], 0.5, 0.01);
    near(&seen["spring"][0], 10.0, 1e-6);
    near(&seen["spring"][1], 0.2, 1e-6);
    assert_eq!(seen["bodies"], json!([true, true]));
    near(&seen["door"], 1.0, 0.05);
    // The spring holds a kilogram about a metre below.
    assert!(seen["bob"].as_f64().unwrap() > 17.0, "{seen:?}");
    let told = game.game().drain_script_logs();
    let about: Vec<_> = told
        .iter()
        .filter(|line| line.text.contains("Mesh Collider"))
        .collect();
    assert_eq!(about.len(), 1, "{told:?}");
    assert!(about[0].text.contains("Nothing"), "{told:?}");
}

/// A Rigidbody alone touches nothing; what is seen gets a box, and a
/// collider added later is that of the body.
#[test]
fn a_rigidbody_without_a_collider_falls_through() {
    let bench = Bench::new("bare");
    let mut game = bench.play(
        r#"
        fn start(ctx) {
            let floor = ctx.create_object("Floor", vec3(0, 0, 0));
            floor.add_component("Box Collider", #{ size: [40.0, 1.0, 40.0] });
            for name in ["Alone", "Seen", "Later", "Taken"] {
                let one = ctx.create_object(name, vec3(ctx.state.x ?? 0, 3, 0));
                ctx.state.x = (ctx.state.x ?? 0) + 3;
                if name == "Seen" { one.model = "Cube"; }
                one.add_component("Rigidbody", #{ mass: 3.0 });
                if name != "Alone" && name != "Seen" {
                    one.add_component("Box Collider");
                }
                if name == "Taken" { one.remove_component("Box Collider"); }
                ctx.save("mass" + name, one.mass);
                let set = one.component_settings("Rigidbody");
                ctx.save("turns" + name, [set.rotate, set.angular_damping]);
                if name == "Seen" {
                    one.set_component("Rigidbody", #{ rotate: false });
                    ctx.save("still", one.component_settings("Rigidbody").rotate);
                }
            }
            ctx.after(1.5, "over");
        }
        fn over(ctx) {
            for name in ["Alone", "Seen", "Later", "Taken"] {
                ctx.save(name, ctx.find(name).y);
            }
            ctx.save("over", true);
        }"#,
    );
    let seen = until(&mut game, "over", json!(true));
    assert_eq!(seen["still"], json!(false));
    for (name, stands) in [
        ("Alone", false),
        ("Seen", true),
        ("Later", true),
        ("Taken", false),
    ] {
        let height = seen[name].as_f64().unwrap();
        assert_eq!((height - 1.0).abs() < 0.03, stands, "{name}: {seen:?}");
        assert_eq!(height < -3.0, !stands, "{name}: {seen:?}");
        assert_eq!(seen[&format!("mass{name}")], json!(3.0));
        let turns = &seen[&format!("turns{name}")];
        assert_eq!(turns[0], json!(true));
        assert!((turns[1].as_f64().unwrap() - 0.05).abs() < 1e-6, "{turns}");
    }
}

/// Colliders and Rigidbodies put on by scripts one after another: what they
/// are given, that they are read back, taken off, and are copied with it all.
#[test]
fn simple_bodies_take_the_short_way_and_are_whole() {
    let bench = Bench::new("simple");
    let mut game = bench.play(
        r#"
        fn start(ctx) {
            let floor = ctx.create_object("Floor", vec3(0, -0.5, 0));
            floor.add_component("Box Collider", #{ size: [60.0, 1.0, 60.0] });
            let ball = ctx.create_object("Ball", vec3(0, 3, 0));
            ball.add_component("Sphere Collider", #{ radius: 0.25, bounciness: 0.1 });
            ball.add_component("Rigidbody", #{ mass: 2.0 });
            ball.velocity = vec3(-1, 0, 0);
            ball.set_component("Rigidbody", #{ mass: 4.0 });
            ctx.save("speed", -ball.velocity.x);
            ctx.save("mass", ball.mass);
            ctx.save("radius", ball.component_settings("Sphere Collider").radius);
            let big = ctx.create_object("Big", vec3(15, 3, 0));
            big.scale = vec3(2, 4, 2);
            big.model = "Cube";
            big.add_component("Box Collider");
            big.add_component("Rigidbody");
            let copy = ctx.instantiate(ball, vec3(0, 3, 9));
            ctx.state.copy = copy;
            // Under another object it is a part of its body.
            let part = ctx.create_object("Part", vec3(15, 6, 0));
            part.parent = big;
            part.add_component("Sphere Collider", #{ radius: 0.2 });
            let gone = ctx.create_object("Gone", vec3(9, 3, 0));
            gone.add_component("Capsule Collider");
            gone.add_component("Rigidbody");
            gone.remove_component("Rigidbody");
            ctx.save("gone", [gone.has_component("Rigidbody"), gone.has_component("Capsule Collider"), gone.y]);
            for wrong in ["small", "raduis"] {
                try { gone.add_component("Sphere Collider", if wrong == "small" { #{ radius: -1.0 } } else { #{ raduis: 1.0 } }); }
                catch (error) { ctx.save(wrong, `${error}`); }
            }
            ctx.after(2.0, "over");
        }
        fn over(ctx) {
            ctx.save("heights", [ctx.find("Ball").y, ctx.find("Big").y, ctx.state.copy.y, ctx.find("Gone").y]);
            ctx.save("over", true);
        }"#,
    );
    let seen = until(&mut game, "over", json!(true));
    let near = |value: &Value, wanted: f64, within: f64| {
        let value = value.as_f64().unwrap_or_else(|| panic!("{seen:?}"));
        assert!(
            (value - wanted).abs() <= within,
            "{value} {wanted}: {seen:?}"
        );
    };
    near(&seen["speed"], 1.0, 1e-5);
    near(&seen["mass"], 4.0, 1e-5);
    near(&seen["radius"], 0.25, 1e-5);
    assert_eq!(seen["gone"], json!([false, true, 3.0]));
    let heights = &seen["heights"];
    near(&heights[0], 0.25, 0.03);
    near(&heights[1], 2.0, 0.05);
    near(&heights[2], 0.25, 0.03);
    near(&heights[3], 3.0, 1e-5);
    assert!(seen["small"]
        .as_str()
        .unwrap()
        .contains("is from 0.001 to 10000"));
    assert!(seen["raduis"].as_str().unwrap().contains("unknown field"));
    let game = game.game();
    // Hosts hear of the bodies, and get all of an object at once.
    let news = game.drain_growth();
    let bodies = news.iter().filter_map(|news| match news {
        axiom_game::growth::Growth::Body(node) => Some(*node),
        _ => None,
    });
    let bodies: std::collections::BTreeSet<u32> = bodies.collect();
    assert!(bodies.len() >= 4, "{bodies:?}");
    let content = game.content_of(&bodies).unwrap();
    let content = content.downcast::<axiom_project::Project>().unwrap();
    assert_eq!(content.scene.nodes.len(), bodies.len());
    assert!(bodies.iter().all(|id| content.collider(*id).is_some()));
}

/// Prepared copies do not count in the limits of a scene, and a game that is
/// full gets -1 and one line that names the prefab, the limit and the number.
#[test]
fn the_limits_count_what_is_in_the_game() {
    use axiom_game::effects::EffectKind;
    use axiom_game::growth::Growth;
    let bench = Bench::new("limits");
    let mut nodes = vec![node(1, "Sparks", None, [0.0; 3])];
    nodes.extend((2..19).map(|id| node(id, "Spark", Some(1), [0.0; 3])));
    let mut project = bench.project(nodes);
    for id in 2..19 {
        project.particles.components.insert(id, Default::default());
    }
    let clip = project.export_objects(&[1]).unwrap();
    let prefab = Prefab {
        version: 1,
        clip,
        high_key: 0,
    };
    prefab.save(&bench.root, "Prefabs/Sparks.aprefab").unwrap();
    // Of these eight fit into a scene.
    let mut mask = bench.project(vec![node(1, "Mask", None, [0.0; 3])]);
    mask.effects
        .set(1, EffectKind::SpriteMask, Some(None))
        .unwrap();
    let clip = mask.export_objects(&[1]).unwrap();
    let prefab = Prefab {
        version: 1,
        clip,
        high_key: 0,
    };
    prefab.save(&bench.root, "Prefabs/Mask.aprefab").unwrap();

    // As in a long shooting: one every third tick, 24 at a time.
    let mut game = bench.play(
        r#"
fn start(ctx) { ctx.globals.made = 0; ctx.globals.none = 0; }
fn update(ctx) {
    if ctx.frame % 3 == 0 && ctx.globals.made < 200 {
        let id = ctx.instantiate("Prefabs/Sparks");
        if id == -1 { ctx.globals.none += 1; } else { ctx.globals.made += 1; id.destroy(1.2); }
    }
    if ctx.frame == 630 { ctx.save("made", ctx.globals.made); ctx.save("none", ctx.globals.none); }
}"#,
    );
    let mut shown = axiom_game::particles::SceneParticles::default();
    let mut systems = BTreeMap::new();
    let mut most = 0;
    for _ in 0..640 {
        run(&mut game, 1);
        for news in game.game().drain_growth() {
            match news {
                Growth::Joined(content, _) => {
                    let part = content.downcast::<Project>().unwrap();
                    systems.extend(part.particles.components.clone());
                }
                Growth::Left(gone) => systems.retain(|id, _| !gone.contains(id)),
                _ => {}
            }
        }
        most = most.max(systems.len());
        shown.sync(&systems).unwrap();
    }
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    assert_eq!((&seen["made"], &seen["none"]), (&json!(200), &json!(0)));
    // With the 32 the game begins with that is more than may be in it.
    assert!(most + 32 * 17 > 1024, "{most}");

    // Full: 60 of 17 fit into 1024.
    let mut game = bench.play(
        r#"
fn start(ctx) {
    ctx.globals.made = []; ctx.globals.none = 0; ctx.globals.masks = 0;
    for i in 0..70 {
        let id = ctx.instantiate("Prefabs/Sparks");
        if id == -1 { ctx.globals.none += 1; } else { ctx.globals.made.push(id); }
    }
    for i in 0..12 { if ctx.instantiate("Prefabs/Mask") != -1 { ctx.globals.masks += 1; } }
    ctx.globals.left = ctx.prefabs_left("Prefabs/Sparks");
    let one = ctx.create_object("One");
    for i in 0..4 { one.add_component("Particle System"); one = ctx.create_object("One"); }
    ctx.globals.fifth = "taken";
    try { one.add_component("Particle System"); } catch (error) { ctx.globals.fifth = "" + error; }
    ctx.globals.made[0].destroy();
}
fn update(ctx) {
    if ctx.frame == 8 {
        for key in ["none", "masks", "left", "fifth", "again"] { ctx.save(key, ctx.globals[key]); }
    }
    if ctx.frame == 5 { ctx.globals.again = ctx.instantiate("Prefabs/Sparks") != -1; }
}"#,
    );
    run(&mut game, 10);
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    assert_eq!(seen["none"], json!(10), "{seen:?}");
    assert_eq!((&seen["masks"], &seen["left"]), (&json!(8), &json!(0)));
    let fifth = seen["fifth"].as_str().unwrap();
    assert!(
        fifth.contains("1024 particle systems of at most 1024"),
        "{fifth}"
    );
    assert_eq!(seen["again"], json!(true), "room again");
    let told = game.game().drain_script_logs();
    let of = |what: &str| told.iter().filter(|log| log.text.contains(what)).count();
    assert_eq!(of("Prefabs/Sparks.aprefab does not fit in"), 1, "{told:?}");
    assert_eq!(of("1020 particle systems of at most 1024"), 1, "{told:?}");
    assert_eq!(of("8 Sprite Mask of at most 8"), 1, "{told:?}");
}

/// What is out of its limits is told with the field, the limits and the
/// number; what is missing with its file and whose it is.
#[test]
fn small_mistakes_are_told_so_that_they_can_be_found() {
    let bench = Bench::new("mistakes");
    let mut game = bench.play(
        r#"
fn start(ctx) {
    let one = ctx.create_object("One");
    let all = #{};
    one.add_component("Scale Constraint", #{});
    all.scale = one.component_settings("Scale Constraint").offset;
    one.add_component("Audio Source", #{ looping: true, volume: 0.5 });
    all.sound = one.component_settings("Audio Source")["loop"];
    one.set_component("Audio Source", #{ looping: false });
    all.off = one.component_settings("Audio Source")["loop"];
    let ball = ctx.create_object("Ball");
    let nothing = 0.0;
    try { ball.add_component("Sphere Collider", #{ bounciness: 5.0 }); } catch (error) { all.bounce = "" + error; }
    try { ball.add_component("Rigidbody", #{ mass: -5.0 }); } catch (error) { all.mass = "" + error; }
    try { ball.add_component("Hinge Joint", #{ spring: -1.0 }); } catch (error) { all.limit = "" + error; }
    try { ball.add_component("Hinge Joint", #{ min: 20.0, max: 10.0 }); } catch (error) { all.order = "" + error; }
    try { ball.add_component("Position Constraint", #{ weight: 2.0 }); } catch (error) { all.weight = "" + error; }
    try { vec3(1.0, nothing / nothing, 0.0); } catch (error) { all.nan = "" + error; }
    try { vec3(1.0, "two", 0.0); } catch (error) { all.text = "" + error; }
    ctx.save("all", all);
}"#,
    );
    run(&mut game, 1);
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    let all = &seen["all"];
    assert_eq!(all["scale"], json!([1.0, 1.0, 1.0]));
    assert_eq!((&all["sound"], &all["off"]), (&json!(true), &json!(false)));
    for (key, parts) in [
        ("bounce", ["bounciness of", "from 0 to 1, not 5"]),
        ("mass", ["mass of", "from 0.01 to 1000, not -5"]),
        ("limit", ["spring of a joint", "not -1"]),
        ("order", ["min of a joint is 20", "more than max, 10"]),
        ("weight", ["weight of a Position Constraint", "not 2"]),
        ("nan", ["vec3", "NaN"]),
        ("text", ["numbers expected", "string"]),
    ] {
        let told = all[key].as_str().unwrap_or_else(|| panic!("{key}: {all}"));
        assert!(
            parts.iter().all(|part| told.contains(part)),
            "{key}: {told}"
        );
    }

    // A prefab whose script is gone.
    std::fs::remove_file(bench.root.join("Shot.rhai")).unwrap();
    bench.script(
        "Main.rhai",
        r#"fn start(ctx) { ctx.instantiate("Prefabs/Shot"); }"#,
    );
    let project = bench
        .project(vec![node(1, "Main", None, [0.0; 3])])
        .stage_script(1, Some("Main.rhai".into()))
        .unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    let playable = project.for_play(&bench.root).unwrap();
    let named = |told: &str| told.contains("Prefabs/Shot.aprefab") && told.contains("Shot.rhai");
    assert!(
        named(&playable.warnings.join(" ")),
        "{:?}",
        playable.warnings
    );
    let game = playable.project.start_project_game(&bench.root, &input);
    let mut game = game.unwrap();
    game.set_script_errors_stop(false);
    run(&mut game, 3);
    let logs = game.game().drain_script_logs();
    assert!(logs.iter().any(|log| named(&log.text)), "{logs:?}");
}

/// A prefab with a missing or broken file of any kind is told of by name; the
/// game begins without it, and it works again once the file is there.
#[test]
fn a_prefab_with_missing_files_does_not_end_the_game() {
    let bench = Bench::new("no-files");
    let bad = |name: &str, change: &dyn Fn(&mut Project)| {
        let mut project = bench.project(vec![node(1, "Thing", None, [0.0; 3])]);
        change(&mut project);
        let clip = project.export_objects(&[1]).unwrap();
        let prefab = Prefab {
            version: 1,
            clip,
            high_key: 0,
        };
        prefab
            .save(&bench.root, &format!("Prefabs/{name}.aprefab"))
            .unwrap();
    };
    let wear = |path: &'static str| {
        move |project: &mut Project| {
            project.empty_nodes.clear();
            project.scene.nodes[0].asset = Some(path.into());
            project
                .visual
                .materials
                .insert(path.into(), Default::default());
        }
    };
    bad("Model", &wear("Models/none.json"));
    std::fs::write(bench.root.join("Torn.json"), "{\"mesh\": ").unwrap();
    bad("Torn", &wear("Torn.json"));
    bad("Clip", &|project| {
        let settings = json!({"clips": ["Models/none.aanim"]});
        let settings = serde_json::from_value(settings).unwrap();
        project.animators.components.insert(1, settings);
    });
    bad("Look", &|project| {
        wear("__axiom_builtin__/cube.json")(project);
        let material = axiom_assets::surfaces::SurfaceMaterial {
            albedo: Some("Images/none.png".into()),
            ..Default::default()
        };
        project.surfaces.materials.insert("Paint".into(), material);
        project.surfaces.assignments.insert(1, "Paint".into());
    });
    bad("Sound", &|project| {
        let sound = json!({"clip": "Audio/none.wav", "volume": 1.0, "pitch": 1.0, "loop": false,
            "play_on_start": false, "spatial": false, "range": 5.0});
        let sound = serde_json::from_value(sound).unwrap();
        project.audio.components.insert(1, sound);
    });
    bench.script(
        "Main.rhai",
        r#"fn start(ctx) {
            for name in ["Prefabs/Model", "Prefabs/Torn", "Prefabs/Clip", "Prefabs/Look", "Prefabs/Sound", "Prefabs/Shot"] {
                let made = "no";
                try { if ctx.instantiate(name) != -1 { made = "yes"; } } catch (error) { made = "" + error; }
                ctx.save(name, made);
            }
        }"#,
    );
    let project = bench
        .project(vec![node(1, "Main", None, [0.0; 3])])
        .stage_script(1, Some("Main.rhai".into()))
        .unwrap();
    let input = ProjectSettings::default().compile_input().unwrap();
    // A build is refused; the game itself finds them when it needs them.
    let playable = project.for_build(&bench.root).unwrap();
    let files = [
        ("Model", "Models/none.json"),
        ("Torn", "Torn.json"),
        ("Clip", "Models/none.aanim"),
        ("Look", "Images/none.png"),
        ("Sound", "Audio/none.wav"),
    ];
    for (name, file) in files {
        let mut told = playable.broken.iter();
        let named =
            |told: &String| told.contains(&format!("{name}.aprefab")) && told.contains(file);
        assert!(told.any(named), "{name}: {:?}", playable.broken);
    }
    assert_eq!(playable.broken.len(), 5, "{:?}", playable.broken);
    let playable = project.for_play(&bench.root).unwrap();
    let game = playable.project.start_project_game(&bench.root, &input);
    let mut game = game.unwrap();
    run(&mut game, 3);
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    assert_eq!(seen["Prefabs/Shot"], json!("yes"));
    for (name, file) in files {
        let made = seen[&format!("Prefabs/{name}")].as_str().unwrap();
        assert!(made.contains(file), "{name}: {made}");
    }
}

/// Prefabs that are only named do not hold up the start: they are built once
/// the game runs, and one that cannot be is told of.
#[test]
fn named_prefabs_are_built_after_the_start() {
    let bench = Bench::new("named");
    let one = bench.project(vec![node(1, "Gun", None, [0.0; 3])]);
    let prefab = one.export_prefab(1).unwrap();
    for at in 0..12 {
        prefab
            .save(&bench.root, &format!("Prefabs/G{at}.aprefab"))
            .unwrap();
    }
    let mut torn = one.clone();
    torn.empty_nodes.clear();
    torn.scene.nodes[0].asset = Some("Models/none.json".into());
    let lost = torn.visual.materials.entry("Models/none.json".into());
    lost.or_default();
    let torn = torn.export_prefab(1).unwrap();
    torn.save(&bench.root, "Prefabs/Torn.aprefab").unwrap();
    let names: Vec<String> = (0..12).map(|at| format!("\"Prefabs/G{at}\"")).collect();
    let code = format!(
        "fn all() {{ [{}, \"Prefabs/Torn\"] }}
        fn start(ctx) {{ ctx.save(\"first\", ctx.instantiate(all()[3]) != -1); }}",
        names.join(", ")
    );
    bench.script("Main.rhai", &code);
    let project = bench
        .project(vec![node(1, "Main", None, [0.0; 3])])
        .stage_script(1, Some("Main.rhai".into()))
        .unwrap();
    let playable = project.for_play(&bench.root).unwrap();
    assert_eq!(playable.project.scene.nodes.len(), 1);
    assert_eq!(playable.project.stock.len(), 13);
    let input = ProjectSettings::default().compile_input().unwrap();
    let game = playable.project.start_project_game(&bench.root, &input);
    let mut game = game.unwrap();
    game.advance(1.0 / 60.0).unwrap();
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    assert_eq!(seen["first"], json!(true), "a script does not wait for all");
    let mut told = String::new();
    for _ in 0..2000 {
        run(&mut game, 1);
        for log in game.game().drain_script_logs() {
            told += &log.text;
        }
        if !game.game().is_growing() {
            break;
        }
    }
    assert!(
        told.contains("Prefabs/Torn.aprefab") && told.contains("Models/none.json"),
        "{told}"
    );
    assert!(game.game().stage_size() > 12 * 2);
}

#[test]
fn the_size_of_a_collider_is_told_with_its_limits() {
    let bench = Bench::new("sizes");
    let mut game = bench.play(
        r#"fn start(ctx) {
            let one = ctx.create_object("One");
            let told = [];
            try { one.add_component("Box Collider", #{ size: vec3(1, 0, 1) }); } catch (error) { told.push("" + error); }
            try { one.add_component("Sphere Collider", #{ radius: 20000.0 }); } catch (error) { told.push("" + error); }
            try { one.add_component("Capsule Collider", #{ height: -2.0 }); } catch (error) { told.push("" + error); }
            ctx.save("told", told);
        }"#,
    );
    run(&mut game, 1);
    let mut seen = BTreeMap::new();
    look(&game, &mut seen);
    let told = |at: usize| seen["told"][at].as_str().unwrap().to_owned();
    assert!(
        told(0).contains("size of a collider is from 0.002 to 20000, not 0"),
        "{}",
        told(0)
    );
    assert!(
        told(1).contains("radius of a collider is from 0.001 to 10000, not 20000"),
        "{}",
        told(1)
    );
    assert!(
        told(2).contains("height of a collider") && told(2).contains("not -2"),
        "{}",
        told(2)
    );
}

/// An agent that a script made before there were any floors walks once they
/// are baked, whether it was told where to before or after that.
#[test]
fn an_agent_made_before_the_floors_walks_on_them() {
    let bench = Bench::new("agent");
    for (name, late) in [("early", false), ("late", true)] {
        let mut game = bench.play(
            &r#"fn start(ctx) {
            let floor = ctx.create_object("Floor");
            floor.position = vec3(0, -0.5, 0);
            floor.add_component("Box Collider", #{ size: vec3(20, 1, 20) });
            let walker = ctx.create_object("Walker");
            walker.position = vec3(-5, 0, 3);
            walker.add_component("NavMesh Agent");
            ctx.state.walker = walker;
            ctx.after(LATER, "bake");
        }
        fn bake(ctx) {
            ctx.build_nav_mesh("ready");
            ctx.state.walker.destination = vec3(5, 0, 3);
        }
        fn ready(ctx, done) { }
        fn update(ctx) {
            let walker = ctx.state.walker;
            ctx.save("told", `${walker.on_navmesh} ${walker.has_path} ${walker.destination}`);
            if walker.x > 4.0 { ctx.save("there", true); }
        }"#
            .replace("LATER", if late { "0.5" } else { "0.0" }),
        );
        run(&mut game, 20);
        let lines = game.game().drain_script_logs();
        let told =
            |line: &&axiom_game::behaviors::ScriptLog| line.text.contains("no navigation mesh");
        assert_eq!(
            lines.iter().filter(told).count(),
            usize::from(late),
            "{lines:?}"
        );
        let seen = until(&mut game, "there", json!(true));
        assert!(
            seen["told"].as_str().unwrap().starts_with("true true"),
            "{seen:?}"
        );
        let lines = game.game().drain_script_logs();
        assert!(lines.is_empty(), "{name}: {lines:?}");
    }
}

/// A prefab made while the game runs has its material as the file is then.
#[test]
fn prefabs_made_later_have_materials_as_they_are() {
    use axiom_assets::surfaces::{MaterialFile, SurfaceMaterial};
    use axiom_game::growth::Growth;
    let bench = Bench::new("material");
    let of = |red: f32| SurfaceMaterial {
        tint: [red, 0.0, 0.0, 1.0],
        ..Default::default()
    };
    MaterialFile::save(&bench.root, "Glow.amat", &of(1.0)).unwrap();
    let mut prefab = Prefab::load(&bench.root, "Prefabs/Shot.aprefab").unwrap();
    let object = &mut prefab.clip.objects[0];
    (object.asset, object.empty) = (Some("__axiom_builtin__/cube.json".into()), false);
    object.material = Some("Glow.amat".into());
    prefab.clip.materials.insert("Glow.amat".into(), of(1.0));
    prefab.save(&bench.root, "Prefabs/Shot.aprefab").unwrap();
    // Its name is put together: nothing is prepared at the start.
    let mut game = bench.play(
        r#"fn update(ctx) {
            if ctx.frame % 40 == 5 { for at in 0..12 { ctx.instantiate("Prefabs/Sh" + "ot"); } }
        }"#,
    );
    let mut seen = Vec::new();
    for tick in 0..400 {
        run(&mut game, 1);
        if tick == 100 {
            MaterialFile::save(&bench.root, "Glow.amat", &of(0.25)).unwrap();
        }
        for news in game.game().drain_growth() {
            if let Growth::Joined(content, _) = news {
                let project = content.downcast::<Project>().unwrap();
                seen.push(project.surfaces.materials["Glow.amat"].tint[0]);
            }
        }
    }
    assert_eq!((seen[0], seen[seen.len() - 1]), (1.0, 0.25), "{seen:?}");
}
