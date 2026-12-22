//! The wiki (`wiki/`, published by .github/workflows/wiki.yml) tells the
//! truth: every script example runs in the engine, and the reference lists
//! everything scripts can use.
use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
use axiom_project::{
    NavComponentKind, PhysicsKind, Project, ProjectSettings, UiComponentKind as Ui,
};
use axiom_scene::{Document, Node, Scene, Transform};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FLOOR: u32 = 1;
const PLAYER: u32 = 2;
const ENEMY: u32 = 3;
const DRIVER: u32 = 5;

fn wiki() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki")
}

/// (page name, text) of every page.
fn pages() -> Vec<(String, String)> {
    let mut pages: Vec<_> = std::fs::read_dir(wiki())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .map(|path| {
            (
                path.file_stem().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            )
        })
        .collect();
    pages.sort();
    pages
}

struct Example {
    line: usize,
    /// From a first line `// Scripts/Coin.rhai`, else made up.
    path: String,
    source: String,
}

/// Pages whose ```rust blocks are Rust itself, not scripts.
const RUST_PAGES: [&str; 2] = ["Как-работает-движок", "Свой-плагин"];

/// The scripts of a page (```rust: GitHub does not colour Rhai).
fn examples(page: &str, text: &str) -> Vec<Example> {
    let mut examples = Vec::new();
    if RUST_PAGES.contains(&page) {
        return examples;
    }
    let mut block: Option<(usize, String)> = None;
    for (index, line) in text.lines().enumerate() {
        match (&mut block, line.trim_end()) {
            (None, "```rust") => block = Some((index + 1, String::new())),
            (Some(_), "```") => {
                let (line, source) = block.take().unwrap();
                let named = source
                    .lines()
                    .next()
                    .and_then(|first| first.strip_prefix("// "))
                    .and_then(|first| first.split_whitespace().next())
                    .map(|name| name.trim_end_matches([':', ',']))
                    .filter(|name| name.ends_with(".rhai"))
                    .map(str::to_owned);
                examples.push(Example {
                    path: named.unwrap_or_else(|| format!("Example{line}.rhai")),
                    line,
                    source,
                });
            }
            (Some((_, source)), line) => {
                source.push_str(line);
                source.push('\n');
            }
            _ => {}
        }
    }
    assert!(block.is_none(), "{page}: an open code block");
    examples
}

/// A floor, the object under test above it with the components its script
/// speaks to, an enemy it touches, and a driver calling its handlers.
fn project(root: &Path, source: &str) -> axiom_core::Result<Project> {
    let has = |names: &[&str]| {
        names
            .iter()
            .any(|name| source.contains(&format!("ctx.{name}")))
    };
    let car = has(&["motor_torque", "steer_angle"]);
    let node = |id: u32, name: &str, at: [f32; 3]| Node {
        id,
        name: name.into(),
        // The enemy's place is a wheel under a car.
        parent: (car && id == ENEMY).then_some(PLAYER),
        transform: Transform {
            translation: at,
            ..Transform::default()
        },
        asset: None,
    };
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![
            node(FLOOR, "Floor", [0.0; 3]),
            node(PLAYER, "Player", [0.0, 1.0, 0.0]),
            node(ENEMY, "Enemy", [0.7, 0.5, 0.0]),
            node(4, "Coin", [2.0, 5.0, 0.0]),
            node(DRIVER, "Driver", [3.0, 9.0, 0.0]),
        ],
    })?;
    let mut project = Project::from_scene(root, &scene, None, None)?;
    project.empty_nodes.extend(1..=5);
    let body = |node, half_extents, dynamic| BodySpec {
        node,
        half_extents,
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic,
        physics: Default::default(),
        collider: Default::default(),
    };
    let mut floor = body(FLOOR, [30.0, 0.5, 30.0], false);
    floor.collider.center = [0.0, -0.5, 0.0];
    project = project.stage_collider(FLOOR, Some(floor))?;
    if has(&["simple_move", "is_grounded", "controller_velocity"]) {
        project.physics.set(
            PLAYER,
            PhysicsKind::CharacterController,
            Some(PhysicsKind::CharacterController.defaults()),
        )?;
    } else if has(&["destination", "remaining_distance", "has_path"]) {
        project = project.stage_navigation(PLAYER, NavComponentKind::NavMeshAgent, Some(None))?;
    } else if has(&["text", "value"]) {
        project = project.stage_ui(FLOOR, Ui::Canvas, Some(None))?;
        let kind = if has(&["value"]) {
            Ui::Slider
        } else {
            Ui::Text
        };
        project = project.stage_ui(PLAYER, kind, Some(None))?;
    } else {
        project = project.stage_collider(PLAYER, Some(body(PLAYER, [0.4; 3], true)))?;
        if car {
            project.physics.set(
                ENEMY,
                PhysicsKind::WheelCollider,
                Some(PhysicsKind::WheelCollider.defaults()),
            )?;
        }
    }
    if project.physics.is_empty() {
        project = project.stage_collider(ENEMY, Some(body(ENEMY, [0.4; 3], false)))?;
    }
    Ok(project)
}

/// Calls every handler of the example once, with a value of its kind.
fn driver(source: &str) -> String {
    let event = "#{kind: \"click\", button: 0, x: 1.0, y: 2.0, dx: 1.0, dy: 0.0, scroll: 0.0, \
                 point: [0.0, 0.0, 0.0], distance: 1.0, other: 3, move_x: 0, move_y: 0}";
    let mut calls = String::new();
    for name in source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("fn on_"))
        .filter(|rest| rest.contains("(ctx,"))
        .filter_map(|rest| rest.split('(').next())
    {
        let value = match name {
            // Object ids (the world calls these too).
            "enter" | "stay" | "exit" => "3",
            _ if name.starts_with("trigger_") || name.starts_with("collision_") => "3",
            "pointer_enter" | "pointer_exit" | "pointer_down" | "pointer_up" | "pointer_click"
            | "begin_drag" | "drag" | "end_drag" | "drop" | "scroll" | "select" | "deselect"
            | "submit" | "cancel" | "move" => event,
            "player_joined" | "player_left" => "#{index: 0, id: 2, device: \"keyboard\"}",
            "click" | "signal" => "\"play\"",
            "fire" => "#{from: [0.0, 2.0, 0.0], speed: [5.0, 0.0], owner: 5}",
            _ => "1",
        };
        calls.push_str(&format!("ctx.send({PLAYER}, \"on_{name}\", {value});\n"));
    }
    format!("fn update(ctx) {{ if ctx.time > 0.5 && ctx.time < 0.53 {{ {calls} }} ctx }}\n")
}

#[test]
fn every_script_example_runs() {
    let root = std::env::temp_dir().join(format!("axiom-wiki-{}", std::process::id()));
    let input = ProjectSettings::default().compile_input().unwrap();
    let mut count = 0;
    let mut failures = Vec::new();
    for (page, text) in pages() {
        let examples = examples(&page, &text);
        count += examples.len();
        // Examples of a page may use each other as libraries.
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for example in &examples {
            let file = root.join(&example.path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, &example.source).unwrap();
        }
        for example in examples {
            std::fs::write(root.join("Driver.rhai"), driver(&example.source)).unwrap();
            let run = || -> axiom_core::Result<()> {
                let project = project(&root, &example.source)?
                    .stage_script(PLAYER, Some(example.path.clone()))?
                    .stage_script(DRIVER, Some("Driver.rhai".into()))?;
                let mut game = project.start_project_game(&root, &input)?;
                for tick in 0..240 {
                    // Hold each key for a while.
                    let held = if (30..60).contains(&tick) { 1.0 } else { 0.0 };
                    for control in 0..input.slots.len() {
                        game.set_control(control as u16, held)?;
                    }
                    game.advance(axiom_game::FIXED_DT)?;
                }
                game.shutdown()
            };
            if let Err(error) = run() {
                failures.push(format!("{page}.md:{}: {error}", example.line));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    assert!(count >= 30, "{count} examples");
}

#[test]
fn the_reference_lists_everything_scripts_can_use() {
    let pages: BTreeMap<String, String> = pages().into_iter().collect();
    let read = |name: &str| {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../axiom-game/src")
                .join(name),
        )
        .unwrap()
    };
    let behaviors = read("behaviors.rs");
    let source = behaviors.split("#[cfg(test)]").next().unwrap();
    let quoted = |text: &str| text.split('"').nth(1).map(str::to_owned);
    let mut fields: Vec<String> = Vec::new();
    for (index, found) in source.match_indices("ctx.insert(") {
        let rest = source[index + found.len()..].trim_start();
        if rest.starts_with('"') {
            fields.extend(quoted(rest));
        }
    }
    // Position, velocity and the like are filled in from a table.
    let table = source.find("for (name, value) in [").unwrap();
    let table = &source[table..table + source[table..].find("] {").unwrap()];
    fields.extend(
        table
            .lines()
            .filter(|line| line.contains("(\""))
            .filter_map(quoted),
    );
    for prefix in ["video", "timeline"] {
        fields.extend(["time", "length", "playing"].map(|name| format!("{prefix}_{name}")));
        fields.extend(["play", "pause", "stop"].map(|action| format!("{action}_{prefix}")));
    }
    fields.extend(["move", "simple_move", "add_force", "add_torque"].map(str::to_owned));
    assert!(fields.len() > 70, "{fields:?}");
    let page = &pages["Справочник-ctx"];
    // How the engine passes things to its own functions.
    let internal = ["scene", "outbox"];
    let missing: Vec<_> = fields
        .iter()
        .filter(|name| !internal.contains(&name.as_str()))
        .filter(|name| !page.contains(&format!("`ctx.{name}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "wiki/Справочник-ctx.md lacks {missing:?}"
    );

    let told = [page, &pages["Поля-в-инспекторе"]]
        .map(String::as_str)
        .concat();
    for text in [source, read("script_fields.rs").as_str()] {
        for (index, found) in text.match_indices("register_fn(") {
            let rest = text[index + found.len()..].trim_start();
            if let Some(name) = Some(rest).filter(|r| r.starts_with('"')).and_then(quoted) {
                assert!(
                    told.contains(&format!("{name}(")),
                    "the wiki lacks {name}()"
                );
            }
        }
    }
}

/// `[[Page]]` and `[[text|Page]]` lead somewhere, and the sidebar has all.
#[test]
fn links_lead_to_pages() {
    let pages = pages();
    let mut linked = Vec::new();
    for (page, text) in &pages {
        for part in text.split("[[").skip(1) {
            let target = part.split("]]").next().unwrap();
            let target = target.rsplit('|').next().unwrap().replace(' ', "-");
            assert!(
                pages.iter().any(|(name, _)| *name == target),
                "{page}.md links to {target:?}"
            );
            if page == "_Sidebar" || page == "Компоненты" {
                linked.push(target);
            }
        }
    }
    for (page, _) in pages.iter().filter(|(page, _)| !page.starts_with('_')) {
        assert!(linked.contains(page), "_Sidebar.md lacks {page}");
    }
}
