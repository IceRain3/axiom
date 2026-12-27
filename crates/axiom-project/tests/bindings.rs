//! The player chooses keys while the game runs: `ctx.set_bindings`,
//! `ctx.listen_key`, menus that no choice breaks, and the next start.
use axiom_game::app::AppChoices;
use axiom_game::events::PointerInput;
use axiom_game::runtime::{ControlValue, GameRuntime};
use axiom_project::{CompiledInput, InputAction, Project, ProjectSettings};
use std::path::{Path, PathBuf};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("axiom-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Play {
    game: GameRuntime,
    input: CompiledInput,
}

impl Play {
    /// A game of one object with `script`, and what the player chose.
    fn new(root: &Path, script: &str, chosen: Option<AppChoices>) -> Self {
        Self::with_rows(root, script, &[], chosen)
    }

    /// The same with objects under it.
    fn with_rows(root: &Path, script: &str, rows: &[&str], chosen: Option<AppChoices>) -> Self {
        std::fs::write(root.join("Main.rhai"), script).unwrap();
        let node = |id: usize, name: &str| axiom_scene::Node {
            id: id as u32,
            name: name.into(),
            parent: (id > 1).then_some(1),
            transform: Default::default(),
            asset: None,
        };
        let rows = rows.iter().enumerate();
        let nodes: Vec<_> = std::iter::once(node(1, "Main"))
            .chain(rows.map(|(at, name)| node(at + 2, name)))
            .collect();
        let count = nodes.len() as u32;
        let document = axiom_scene::Document { version: 1, nodes };
        let scene = axiom_scene::Scene::new(document).unwrap();
        let mut project = Project::from_scene(root, &scene, None, None).unwrap();
        project.empty_nodes.extend(1..=count);
        let project = project.stage_script(1, Some("Main.rhai".into())).unwrap();
        let mut settings = ProjectSettings::default();
        settings.input.push(InputAction {
            name: "next".into(),
            negative: Vec::new(),
            positive: vec!["Q".into(), "WheelUp".into()],
        });
        let input = settings.compile_input().unwrap();
        let mut game = project.start_project_game(root, &input).unwrap();
        if let Some(chosen) = chosen {
            game.set_app_choices(chosen);
        }
        let mut play = Self { game, input };
        play.tick(1);
        play
    }

    fn tick(&mut self, count: u32) {
        for _ in 0..count {
            self.game.advance(axiom_game::FIXED_DT).unwrap();
        }
    }

    fn set(&mut self, device: usize, key: &str, value: f32) {
        let control = self.input.slot(key).unwrap();
        let values = [ControlValue { control, value }];
        self.game.set_device_controls(device, &values).unwrap();
        if device == 0 && !key.starts_with("Mouse") {
            self.game.set_key(key, value > 0.5);
        }
    }

    /// Press a key for a tick; what the scripts told meanwhile.
    fn tap(&mut self, key: &str) -> Vec<String> {
        let device = usize::from(key.starts_with("Pad"));
        self.set(device, key, 1.0);
        self.tick(1);
        self.set(device, key, 0.0);
        self.tick(1);
        self.told()
    }

    fn told(&self) -> Vec<String> {
        let lines = self.game.game().drain_script_logs().into_iter();
        lines.map(|line| line.text).collect()
    }
}

/// Tells every press of an action and does what is asked by keys that are
/// no actions.
fn main(on_y: &str) -> String {
    format!(
        r#"fn update(ctx) {{
            for action in ctx.actions {{
                if ctx.pressed[action] {{ print(action + " " + ctx.input[action]); }}
            }}
            if ctx.key_down("Y") {{ {on_y} }}
        }}
        fn on_key_heard(ctx, key) {{ print("heard " + key); }}"#
    )
}

#[test]
fn actions_get_other_keys_while_the_game_runs() {
    let root = Temp::new("bindings-set");
    let script = main(
        r#"
        ctx.set_bindings("jump", ["K", "Numpad5"]);
        ctx.set_bindings("move_x", #{ minus: ["J"] });
        print(ctx.bindings("jump")); print(ctx.bindings("move_x")); print(ctx.bindings("nothing"));
        print(ctx.key_actions("K")); print(ctx.key_actions("D")); print(ctx.key_actions("Space"));
    "#,
    );
    let mut play = Play::new(&root.0, &script, None);
    assert_eq!(play.tap("Space"), ["jump 1.0"]);
    assert_eq!(
        play.tap("Y"),
        [
            r#"#{"minus": [], "plus": ["K", "Numpad5"]}"#,
            r#"#{"minus": ["J"], "plus": ["D", "Right", "PadLeftX"]}"#,
            "",
            r#"["jump"]"#,
            r#"["move_x"]"#,
            "[]",
        ]
    );
    assert!(play.tap("Space").is_empty() && play.tap("A").is_empty());
    assert_eq!(play.tap("K"), ["jump 1.0"]);
    assert_eq!(play.tap("Numpad5"), ["jump 1.0"]);
    // The other side of the axis, and the other actions, are as they were.
    assert_eq!(play.tap("J"), ["move_x -1.0"]);
    assert_eq!(play.tap("D"), ["move_x 1.0"]);
    assert_eq!(play.tap("MouseLeft"), ["fire 1.0"]);
    // Held over the change: nothing is pressed by that, and it is let go.
    play.set(0, "D", 1.0);
    play.tick(2);
    assert_eq!(play.tap("Y").len(), 1 + 6);
    assert!(play.game.input().action("move_x").unwrap().active);
}

#[test]
fn wrong_bindings_are_refused_with_the_reason() {
    let root = Temp::new("bindings-wrong");
    for (line, reason) in [
        (r#"ctx.set_bindings("fly", ["K"])"#, "move_x, move_z, jump"),
        (r#"ctx.set_bindings("jump", ["Banana"])"#, "no key Banana"),
        (r#"ctx.set_bindings("jump", ["Escape"])"#, "no key Escape"),
        (r#"ctx.set_bindings("jump", ["K", "K"])"#, "twice"),
        (
            r#"ctx.set_bindings("jump", #{ up: ["K"] })"#,
            "minus and plus",
        ),
        (r#"ctx.set_bindings("jump", 5)"#, "a list of names"),
        (
            r#"ctx.set_bindings("jump", ["1","2","3","4","5","6","7","8","9"])"#,
            "at most 8",
        ),
        (r#"ctx.reset_bindings("fly")"#, "no action fly"),
        (r#"ctx.key_actions("Banana")"#, "no key Banana"),
        (r#"ctx.key_title("K", "fr")"#, "not in \"fr\""),
        ("ctx.listen_key(0)", "0.1 to 600"),
        (r#"ctx.listen_key(#{ second: 5 })"#, "seconds and sticks"),
    ] {
        let script = main(&format!(
            r#"try {{ {line}; }} catch (error) {{ print("" + error); }}"#
        ));
        let mut play = Play::new(&root.0, &script, None);
        let told = play.tap("Y");
        assert!(
            told.len() == 1 && told[0].contains(reason),
            "{line}: {told:?}"
        );
        assert_eq!(play.tap("Space"), ["jump 1.0"], "{line}");
    }
}

#[test]
fn the_next_key_is_heard_and_the_game_does_not_get_it() {
    let root = Temp::new("bindings-listen");
    let script = main("ctx.listen_key(1);");
    let mut play = Play::new(&root.0, &script, None);
    let mut hear = |key: &str| {
        assert!(play.tap("Y").is_empty());
        let told = play.tap(key);
        assert_eq!(told, [format!("heard {key}")], "and nothing else");
        // After that it is the game's again.
        play.tap(key)
    };
    assert_eq!(hear("Space"), ["jump 1.0"]);
    assert_eq!(hear("PadSouth"), ["jump 1.0"]);
    assert_eq!(hear("MouseLeft"), ["fire 1.0"]);
    for key in [
        "RightCtrl",
        "CapsLock",
        "Mouse4",
        "NumpadEnter",
        "'",
        "F12",
        "PadLT",
    ] {
        assert!(hear(key).is_empty());
    }
    // Escape gives up, and is not the game's either.
    play.tap("Y");
    assert!(play.game.game().uses_escape(), "it does not close the game");
    play.game.set_key("Escape", true);
    play.tick(1);
    play.game.set_key("Escape", false);
    assert_eq!(play.told(), ["heard "]);
    assert!(!play.game.game().uses_escape());
    // So does the time; also when the window is left.
    play.tap("Y");
    play.tick(50);
    assert!(play.told().is_empty());
    play.tick(10);
    assert_eq!(play.told(), ["heard "]);
    play.tap("Y");
    play.game.clear_controls();
    play.tick(1);
    assert_eq!(play.told(), ["heard "]);
    // A key that was down before is not the next one, and goes on.
    play.set(0, "Space", 1.0);
    play.tick(1);
    assert_eq!(play.told(), ["jump 1.0"]);
    play.tap("Y");
    play.set(0, "Space", 1.0);
    play.tick(3);
    assert!(play.told().is_empty());
    assert!(play.game.input().action("jump").unwrap().active);
    assert_eq!(play.tap("K"), ["heard K"]);
}

#[test]
fn sticks_and_the_wheel_are_heard_too() {
    let root = Temp::new("bindings-sticks");
    let script = main("ctx.listen_key(#{ sticks: true });")
        + r#"fn frame_update(ctx) { if ctx.key_down("U") { ctx.listen_key(); } }"#;
    let mut play = Play::new(&root.0, &script, None);
    play.tap("Y");
    // It moves by and by, and none of it reaches the game.
    for value in [0.2, 0.4, 0.8] {
        play.set(1, "PadLeftX", value);
        play.tick(1);
        assert_eq!(play.game.input().action("move_x").unwrap().value, 0.0);
    }
    assert_eq!(play.told(), ["heard PadLeftX"]);
    play.set(1, "PadLeftX", 0.0);
    // Without being asked for a stick is no key.
    play.tap("U");
    assert!(play.tap("PadLeftX").is_empty());
    let wheel = |play: &mut Play, scroll: f32| {
        play.game.set_pointer(PointerInput {
            scroll,
            ..Default::default()
        });
        play.tick(1);
        play.told()
    };
    assert_eq!(wheel(&mut play, 1.0), ["heard WheelUp"]);
    assert_eq!(wheel(&mut play, 1.0), ["next 0.0"], "a press of an action");
    assert!(wheel(&mut play, -1.0).is_empty());
    // A touchpad turns it by parts.
    assert!(wheel(&mut play, 0.4).is_empty() && wheel(&mut play, 0.4).is_empty());
    assert_eq!(wheel(&mut play, 0.4), ["next 0.0"]);
}

/// The mouse button that was heard does not click what is under it.
#[test]
fn a_heard_mouse_button_clicks_nothing() {
    let root = Temp::new("bindings-mouse");
    let script = main("ctx.listen_key();")
        + r#"fn frame_update(ctx) { if ctx.mouse_down(0) { print("frame"); } if ctx.mouse_up(0) { print("up"); } }"#;
    let mut play = Play::new(&root.0, &script, None);
    let mut click = |first: bool| {
        // The window tells of the button before or after the pointer.
        for down in [true, false] {
            let pointer = PointerInput {
                inside: true,
                buttons: [down, false, false],
                pressed: [down, false, false],
                released: [!down, false, false],
                ..Default::default()
            };
            if first {
                play.game.set_pointer(pointer);
            }
            play.set(0, "MouseLeft", f32::from(u8::from(down)));
            if !first {
                play.game.set_pointer(pointer);
            }
            play.tick(1);
        }
        let told = play.told();
        play.tap("Y");
        told
    };
    assert_eq!(click(true), ["fire 1.0", "frame", "up"]);
    assert_eq!(click(true), ["heard MouseLeft"]);
    assert_eq!(click(false), ["heard MouseLeft"]);
}

#[test]
fn the_choice_is_kept_and_given_up() {
    let root = Temp::new("bindings-kept");
    let script = r#"fn update(ctx) {
        if ctx.pressed.jump { print("jump"); }
        if ctx.pressed.fire { print("fire"); }
        if ctx.key_down("1") { ctx.set_bindings("jump", ["K"]); ctx.set_bindings("fire", []); }
        if ctx.key_down("2") { ctx.reset_bindings("jump"); }
        if ctx.key_down("3") { ctx.reset_bindings(); }
        if ctx.key_down("4") { ctx.set_bindings("jump", ["Space", "PadSouth"]); }
    }"#;
    let mut play = Play::new(&root.0, script, None);
    assert!(play.game.game().app_choices().bindings.is_empty());
    play.tap("1");
    // What the host writes, and reads at the next start or scene.
    let saves = root.0.join("saves.json");
    let file = AppChoices::file(&saves);
    axiom_game::save_file(&file, play.game.game().app_choices()).unwrap();
    let mut play = Play::new(&root.0, script, Some(AppChoices::load(&saves)));
    assert!(play.tap("Space").is_empty() && play.tap("MouseLeft").is_empty());
    assert_eq!(play.tap("K"), ["jump"]);
    play.tap("2");
    assert_eq!(play.tap("Space"), ["jump"]);
    assert!(play.tap("K").is_empty() && play.tap("MouseLeft").is_empty());
    play.tap("3");
    assert_eq!(play.tap("MouseLeft"), ["fire"]);
    // The bindings of the project given by hand are no choice.
    play.tap("4");
    assert!(play.game.game().app_choices().bindings.is_empty());
    // A file from before, one of another version of the game, and nonsense.
    for (text, jump) in [
        (r#"{"master_volume": 0.5}"#, "Space"),
        (
            r#"{"bindings": {"swim": {"plus": ["B"]}, "jump": {"plus": ["L"]}}}"#,
            "L",
        ),
        (r#"{"bindings": {"jump": {"plus": ["Banana"]}}}"#, "Space"),
        (r#"{"bindings": {"jump": {"plus": ["L", "L"]}}}"#, "Space"),
        (r#"{"bindings": 7}"#, "Space"),
    ] {
        std::fs::write(&file, text).unwrap();
        let mut play = Play::new(&root.0, script, Some(AppChoices::load(&saves)));
        assert_eq!(play.tap(jump), ["jump"], "{text}");
    }
}

/// Between two ticks actions are what they are in the frame.
#[test]
fn frame_update_reads_actions() {
    let root = Temp::new("bindings-frame");
    let script = r#"fn frame_update(ctx) {
        if ctx.pressed.jump { print("frame"); }
        if ctx.released.jump { print("let go"); }
        if ctx.input.move_x + ctx.input_x == 2.0 { print("right"); }
    }
    fn update(ctx) { if ctx.pressed.jump { print("tick"); } }"#;
    let mut play = Play::new(&root.0, script, None);
    play.set(0, "Space", 1.0);
    let part = axiom_game::FIXED_DT / 4.0;
    let mut told = Vec::new();
    for _ in 0..8 {
        play.game.advance(part).unwrap();
        told.extend(play.told());
    }
    told.sort();
    assert_eq!(told, ["frame", "tick"], "once each");
    play.set(0, "Space", 0.0);
    play.set(0, "D", 1.0);
    play.game.advance(part).unwrap();
    assert_eq!(play.told(), ["let go", "right"]);
}

#[test]
fn keys_have_titles_and_names() {
    let root = Temp::new("bindings-titles");
    let script = main(
        r#"
        print(ctx.key_title("Space", "ru")); print(ctx.key_title("Space"));
        print(ctx.key_title("MouseLeft", "en")); print(ctx.key_title("PadSouth", "ru"));
        print(ctx.key("Shift")); print(ctx.key("RightShift")); print(ctx.key("LeftAlt"));
    "#,
    );
    let mut play = Play::new(&root.0, &script, None);
    play.game.set_key("ShiftRight", true);
    assert_eq!(
        play.tap("Y"),
        [
            "Пробел",
            "Space",
            "Left Mouse Button",
            "Геймпад: нижняя кнопка",
            "true",
            "true",
            "false",
        ]
    );
}

/// The controls screen of the wiki, in both languages.
#[test]
fn the_screen_of_the_wiki_works() {
    let root = Temp::new("bindings-screen");
    for page in ["ru/Назначение-клавиш.md", "en/Key-Bindings.md"] {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../wiki")
            .join(page);
        let text = std::fs::read_to_string(file).unwrap();
        let example = text.split("```rust").nth(1).unwrap();
        let example = example.split("```").next().unwrap();
        let script = example.to_owned()
            + r#"fn update(ctx) {
                if ctx.key_down("1") { on_change(ctx, ctx.child("jump plus")); }
                if ctx.key_down("2") { on_change(ctx, ctx.child("move_x minus")); }
                if ctx.key_down("9") { on_reset(ctx, -1); }
                if ctx.key_down("0") { for action in ["jump", "move_x"] { print(ctx.bindings(action)); } }
            }"#;
        let rows = ["jump plus", "move_x minus", "move_x plus", "Title"];
        let mut play = Play::with_rows(&root.0, &script, &rows, None);
        play.tap("1");
        play.tap("D");
        play.tap("2");
        play.tap("PadWest");
        assert_eq!(
            play.tap("0"),
            [
                r##"#{"minus": [], "plus": ["D", "PadSouth"]}"##,
                r##"#{"minus": ["PadWest", "A", "Left"], "plus": ["Right", "PadLeftX"]}"##,
            ],
            "{page}"
        );
        play.tap("9");
        assert!(play.told().is_empty(), "{page}");
        assert!(play.game.game().app_choices().bindings.is_empty());
    }
}
