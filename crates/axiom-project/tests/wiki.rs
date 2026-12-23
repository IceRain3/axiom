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

/// (page name, text) of every page: the two languages lie in `ru` and
/// `en`, and page names are unique, as the site wants.
fn pages() -> Vec<(String, String)> {
    let mut pages = Vec::new();
    for folder in ["", "ru", "en"] {
        for entry in std::fs::read_dir(wiki().join(folder)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            let mut name = path.file_stem().unwrap().to_string_lossy().into_owned();
            if name.starts_with('_') {
                name = format!("{name}{folder}");
            }
            assert!(
                !pages.iter().any(|(known, _)| *known == name),
                "two pages are called {name}"
            );
            let text = std::fs::read_to_string(&path).unwrap();
            pages.push((name, text.replace("\r\n", "\n")));
        }
    }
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
const RUST_PAGES: [&str; 4] = [
    "Как-работает-движок",
    "Свой-плагин",
    "How-the-Engine-Works",
    "Your-Own-Plugin",
];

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
                // The code of a game module is Rust itself.
                if source.contains("#[no_mangle]") {
                    continue;
                }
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
    let camera = source.contains("ctx.look_at(target)");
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
    if camera {
        let settings = axiom_project::CameraSettings::default();
        project.cameras.components.insert(PLAYER, settings);
    }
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
    } else if !camera {
        // A mesh collider stands still.
        let dynamic = !has(&["collider_mesh"]);
        project = project.stage_collider(PLAYER, Some(body(PLAYER, [0.4; 3], dynamic)))?;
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

/// Prefabs the examples create, each a small body.
fn prefabs(root: &Path) -> axiom_core::Result<()> {
    std::fs::create_dir_all(root.join("Prefabs")).unwrap();
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![Node {
            id: 1,
            name: "Bullet".into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        }],
    })?;
    let mut project = Project::from_scene(root, &scene, None, None)?;
    project.empty_nodes.insert(1);
    let bullet = BodySpec {
        node: 1,
        half_extents: [0.1; 3],
        shape: ColliderShape::Sphere,
        collision: CollisionFilter::default(),
        dynamic: true,
        physics: Default::default(),
        collider: Default::default(),
    };
    project
        .stage_collider(1, Some(bullet))?
        .export_prefab(1)?
        .save(root, "Prefabs/Bullet.aprefab")
}

/// Modules with the functions the examples call.
fn modules(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(root.join("Modules"))?;
    for (name, code) in [
        (
            "cells",
            r#"(func (export "open_sides") (param i32) (result i32) (i32.const 6))"#,
        ),
        (
            "terrain",
            r#"(func (export "generate") (param i32 i32) (result i32) (local.get 1))"#,
        ),
    ] {
        let module = wat::parse_str(format!("(module {code})")).unwrap();
        std::fs::write(root.join(format!("Modules/{name}.wasm")), module)?;
    }
    Ok(())
}

/// The fields a person would fill in the Inspector: a prefab and objects.
fn fill_fields(project: &mut Project, source: &str) -> axiom_core::Result<()> {
    use axiom_game::script_fields::FieldKind;
    let info = axiom_game::behaviors::script_info(source)?;
    let script = &mut project.scripts.get_mut(&PLAYER).unwrap()[0];
    for field in info.fields {
        let value = match (field.kind, field.asset.as_deref()) {
            (FieldKind::Object, _) => serde_json::json!({ "id": ENEMY }),
            (FieldKind::Asset, Some("prefab")) => "Prefabs/Bullet.aprefab".into(),
            _ => continue,
        };
        script.fields.insert(field.name, value);
    }
    Ok(())
}

/// Calls every handler of the example once, with a value of its kind.
fn driver(source: &str) -> String {
    let event = "#{kind: \"click\", button: 0, x: 1.0, y: 2.0, dx: 1.0, dy: 0.0, scroll: 0.0, \
                 point: vec3(), distance: 1.0, other: 3, move_x: 0, move_y: 0}";
    let mut calls = String::new();
    for name in source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("fn on_"))
        .filter(|rest| rest.contains("(ctx"))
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
        prefabs(&root).unwrap();
        modules(&root).unwrap();
        for example in examples {
            std::fs::write(root.join("Driver.rhai"), driver(&example.source)).unwrap();
            let run = || -> axiom_core::Result<()> {
                let mut project = project(&root, &example.source)?
                    .stage_script(PLAYER, Some(example.path.clone()))?
                    .stage_script(DRIVER, Some("Driver.rhai".into()))?;
                fill_fields(&mut project, &example.source)?;
                let playable = project.for_play(&root)?;
                let mut game = playable.project.start_project_game(&root, &input)?;
                for tick in 0..240 {
                    // Hold each key for a while.
                    let held = if (30..60).contains(&tick) { 1.0 } else { 0.0 };
                    for control in 0..input.slots.len() {
                        game.set_control(control as u16, held)?;
                    }
                    for key in ["E", "W", "Shift", "Space", "Escape"] {
                        game.set_key(key, held > 0.5);
                    }
                    let look = axiom_game::events::ViewCamera {
                        eye: [0.0, 3.0, 9.0],
                        target: [0.0; 3],
                        fov_degrees: 60.0,
                    };
                    game.set_pointer(axiom_game::events::PointerInput {
                        position: [400.0 + tick as f32, 300.0],
                        size: [800.0, 600.0],
                        inside: true,
                        buttons: [held > 0.5, false, false],
                        camera: Some(look),
                        ..Default::default()
                    });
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

/// Every name a script can use is on the reference page of each language.
#[test]
fn the_reference_lists_everything_scripts_can_use() {
    use axiom_game::{CTX_KEYS, OBJECT_KEYS, REQUEST_KEYS};
    let pages: BTreeMap<String, String> = pages().into_iter().collect();
    let read = |name: &str| {
        let text = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../axiom-game/src")
                .join(name),
        )
        .unwrap();
        text.split("#[cfg(test)]").next().unwrap().to_owned()
    };
    // Functions by the name they are registered under.
    let mut functions: Vec<String> = Vec::new();
    let sources = [
        "script_api.rs",
        "script_math.rs",
        "script_fields.rs",
        "script_mesh.rs",
        "script_modules.rs",
    ]
    .map(read);
    for text in &sources {
        for start in ["register_fn(", "method!(engine, cell, T, "] {
            for (index, found) in text.match_indices(start) {
                let rest = text[index + found.len()..].trim_start();
                let rest = rest.strip_prefix("engine,").unwrap_or(rest).trim_start();
                if let Some(name) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) {
                    if name.starts_with(|c: char| c.is_ascii_lowercase()) {
                        functions.push(name.to_owned());
                    }
                }
            }
        }
        // Tables of functions made alike: for (name, …) in [("find", …)].
        for table in text
            .split("for (")
            .skip(1)
            .chain(text.split("for key in [").skip(1))
        {
            let table = table.split(") {\n").next().unwrap_or_default();
            let table = table.split("] {").next().unwrap_or_default();
            if table.len() > 400 {
                continue;
            }
            functions.extend(
                table
                    .split('"')
                    .skip(1)
                    .step_by(2)
                    .filter(|name| {
                        name.len() > 1 && name.chars().all(|c| c == '_' || c.is_ascii_lowercase())
                    })
                    .map(str::to_owned),
            );
        }
    }
    functions.sort();
    functions.dedup();
    // Written by the language itself or kept for old scripts' sake.
    let own = ["to_string", "to_debug", "contains", "len", "triggers"];
    functions.retain(|name| !own.contains(&name.as_str()));
    assert!(functions.len() > 110, "{functions:?}");
    for (reference, fields) in [
        ("Справочник-ctx", "Поля-в-инспекторе"),
        ("ctx-Reference", "Inspector-Fields"),
    ] {
        let page = &pages[reference];
        let missing: Vec<_> = CTX_KEYS
            .iter()
            .chain(OBJECT_KEYS)
            .chain(REQUEST_KEYS)
            .filter(|name| !page.contains(&format!("`ctx.{name}`")))
            .collect();
        assert!(missing.is_empty(), "{reference}.md lacks {missing:?}");
        let told = [page.as_str(), &pages[fields]].concat();
        let missing: Vec<_> = functions
            .iter()
            .filter(|name| {
                ![
                    format!("{name}("),
                    format!("`{name}`"),
                    format!("`ctx.{name}`"),
                ]
                .iter()
                .any(|text| told.contains(text))
            })
            .collect();
        assert!(missing.is_empty(), "{reference}.md lacks {missing:?}");
    }
}

/// `[[Page]]` and `[[text|Page]]` lead somewhere, the sidebars have every
/// page, and each page leads to itself in the other language.
#[test]
fn links_lead_to_pages_in_both_languages() {
    let pages = pages();
    let targets = |text: &str| -> Vec<String> {
        text.split("[[")
            .skip(1)
            .map(|part| {
                let target = part.split("]]").next().unwrap();
                target.rsplit('|').next().unwrap().replace(' ', "-")
            })
            .collect()
    };
    let russian = |name: &str| name.chars().any(|c| ('А'..='я').contains(&c)) || name == "Home";
    let find = |name: &str| pages.iter().find(|(known, _)| known == name);
    let mut linked: BTreeMap<bool, Vec<String>> = BTreeMap::new();
    for (page, text) in &pages {
        for target in targets(text) {
            assert!(find(&target).is_some(), "{page}.md links to {target:?}");
            match page.as_str() {
                "_Sidebarru" | "Компоненты" => {
                    linked.entry(true).or_default().push(target)
                }
                "_Sidebaren" | "Components" => linked.entry(false).or_default().push(target),
                _ => {}
            }
        }
        if page.starts_with('_') {
            continue;
        }
        // The first line switches the language, there and back.
        let head = text
            .lines()
            .find(|line| !line.starts_with("<!--"))
            .unwrap_or_default();
        let other = targets(head).first().cloned().unwrap_or_default();
        assert!(
            head.contains("Русский") && head.contains("English") && !other.is_empty(),
            "{page}.md does not start with the language switch"
        );
        assert_ne!(russian(page), russian(&other), "{page}.md: {other}");
        let back = &find(&other).unwrap().1;
        assert!(
            targets(back.lines().find(|line| !line.starts_with("<!--")).unwrap()).contains(page),
            "{other}.md does not lead back to {page}"
        );
    }
    for (page, _) in pages.iter().filter(|(page, _)| !page.starts_with('_')) {
        assert!(
            linked[&russian(page)].contains(page),
            "no sidebar has {page}"
        );
    }
    let count = |of: bool| {
        pages
            .iter()
            .filter(|(page, _)| !page.starts_with('_') && russian(page) == of)
            .count()
    };
    assert_eq!(
        count(true),
        count(false),
        "the same pages in both languages"
    );
}

/// README, the notes for contributors and docs/ name files that exist.
#[test]
fn documents_lead_to_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("README.md"), root.join("AGENTS.md")];
    for entry in std::fs::read_dir(root.join("docs")).unwrap() {
        files.push(entry.unwrap().path());
    }
    assert!(files.len() > 5);
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for part in text.split("](").skip(1) {
            let target = part.split(')').next().unwrap();
            let target = target.split('#').next().unwrap();
            if target.is_empty() || target.contains("://") {
                continue;
            }
            assert!(
                file.parent().unwrap().join(target).exists(),
                "{} leads to {target}",
                file.display()
            );
        }
    }
    // The wiki pages README leads to.
    let known: Vec<String> = pages().into_iter().map(|(name, _)| name).collect();
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    for part in readme.split("axiom/wiki/").skip(1) {
        let page = part.split(')').next().unwrap();
        assert!(known.iter().any(|name| name == page), "README: {page}");
    }
}
