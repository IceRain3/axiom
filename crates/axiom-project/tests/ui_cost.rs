//! What an interface costs a tick: a window of 226 objects with sliders that
//! scripts only name, and the same one open. Run by hand:
//! `cargo test --release -p axiom-project --test ui_cost -- --ignored
//! --nocapture`.
use axiom_game::ui_widgets::SliderSettings;
use axiom_project::{Project, ProjectSettings};
use axiom_scene::{Document, Node, Scene};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct Temp(pub PathBuf);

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

fn node(id: u32, name: &str, parent: Option<u32>) -> Node {
    Node {
        id,
        name: name.into(),
        parent,
        transform: Default::default(),
        asset: None,
    }
}

/// A window of 226 objects: a canvas, rows with a picture, a text and a
/// button or, in the first eleven, a slider.
fn window(root: &Path, sliders: bool, buttons: bool) -> String {
    let mut nodes = vec![node(1, "Window", None)];
    for row in 0..45 {
        let first = row * 5 + 2;
        nodes.push(node(first, &format!("Row {row}"), Some(1)));
        for (at, name) in ["Label", "Bar", "Fill", "Handle"].iter().enumerate() {
            nodes.push(node(first + 1 + at as u32, name, Some(first)));
        }
    }
    assert_eq!(nodes.len(), 226);
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    project.empty_nodes.extend(1..=226);
    let ui = &mut project.ui;
    ui.canvases.insert(1, Default::default());
    ui.canvas_scalers.insert(1, Default::default());
    ui.vertical_groups.insert(1, Default::default());
    for id in 2..=226 {
        ui.rect_transforms.insert(id, Default::default());
    }
    for row in 0..45 {
        let first = row * 5 + 2;
        ui.texts.insert(first + 1, Default::default());
        for picture in 2..5 {
            ui.images.insert(first + picture, Default::default());
        }
        if row < 11 && sliders {
            let slider = SliderSettings {
                fill_rect: Some(first + 3),
                handle_rect: Some(first + 4),
                ..Default::default()
            };
            ui.sliders.insert(first + 2, slider);
        } else if buttons {
            ui.buttons.insert(first + 2, Default::default());
        }
    }
    project
        .events
        .graphic_raycasters
        .insert(1, Default::default());
    let name = format!("Window{}{}", u8::from(sliders), u8::from(buttons));
    let prefab = project.export_prefab(1).unwrap();
    prefab.save(root, &format!("{name}.aprefab")).unwrap();
    name
}

/// A game of a few objects and a small interface of its own.
fn game(root: &Path, script: &str) -> axiom_game::runtime::GameRuntime {
    std::fs::write(root.join("Main.rhai"), script).unwrap();
    let nodes = vec![
        node(1, "Main", None),
        node(2, "Canvas", None),
        node(3, "Text", Some(2)),
    ];
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(root, &scene, None, None).unwrap();
    project.empty_nodes.extend(1..=3);
    project.ui.canvases.insert(2, Default::default());
    project.ui.rect_transforms.insert(3, Default::default());
    project.ui.texts.insert(3, Default::default());
    project.events.event_systems.insert(1, Default::default());
    project.events.input_modules.insert(1, Default::default());
    project
        .events
        .graphic_raycasters
        .insert(2, Default::default());
    let project = project.stage_script(1, Some("Main.rhai".into())).unwrap();
    let project = project.for_play(root).unwrap().project;
    let input = ProjectSettings::default().compile_input().unwrap();
    let mut game = project.start_project_game(root, &input).unwrap();
    game.set_pointer(axiom_game::events::PointerInput {
        size: [1920.0, 1080.0],
        position: [300.0, 300.0],
        inside: true,
        ..Default::default()
    });
    for _ in 0..30 {
        game.advance(axiom_game::FIXED_DT).unwrap();
    }
    game
}

/// The usual time of a tick in milliseconds.
fn tick(game: &mut axiom_game::runtime::GameRuntime) -> f64 {
    let mut times: Vec<f64> = (0..1500)
        .map(|_| {
            let start = Instant::now();
            game.advance(axiom_game::FIXED_DT).unwrap();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

#[test]
#[ignore = "a measurement"]
fn ui_cost() {
    let root = Temp::new("ui-cost");
    let root = &root.0;
    let none = tick(&mut game(root, "fn update(ctx) { }"));
    println!("no prefab: {none:.4} ms");
    for (sliders, buttons) in [(true, true), (false, true), (true, false)] {
        let name = window(root, sliders, buttons);
        let named =
            format!(r#"fn update(ctx) {{ if ctx.frame < 0 {{ ctx.instantiate("{name}"); }} }}"#);
        let named = tick(&mut game(root, &named));
        let open =
            format!(r#"fn update(ctx) {{ if ctx.frame == 2 {{ ctx.instantiate("{name}"); }} }}"#);
        let mut open = game(root, &open);
        assert!(open.game().ui_layout().rects.len() > 226);
        println!(
            "sliders {sliders}, buttons {buttons}: named {named:.4} ms, open {:.4} ms",
            tick(&mut open)
        );
    }
}

/// A window that scripts only name is not worked on, and an open one only
/// when something about it changes.
#[test]
fn an_interface_at_rest_is_not_laid_out() {
    let root = Temp::new("ui-rest");
    let root = &root.0;
    let name = window(root, true, true);
    let mut game = game(
        root,
        &format!(
            r#"fn update(ctx) {{
                if ctx.key_down("1") {{ ctx.state.window = ctx.instantiate("{name}"); }}
                if ctx.key_down("2") {{ let bar = ctx.state.window.child("Row 0").child("Bar"); bar.value = 0.75; }}
                if ctx.key_down("3") {{ let window = ctx.state.window; window.destroy(); }}
            }}"#
        ),
    );
    let mut step = |key: &str| {
        game.set_key(key, true);
        for _ in 0..2 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        game.set_key(key, false);
        let changed = game.game().ui_layouts();
        for _ in 0..60 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        assert_eq!(game.game().ui_layouts(), changed, "at rest after {key}");
        let layout = game.game().ui_layout();
        (changed, layout.rects.len())
    };
    let (start, few) = step("0");
    let (opened, all) = step("1");
    assert!(opened > start && all == few + 226, "{few} {all}");
    let (moved, _) = step("2");
    assert!(moved > opened);
    let (closed, left) = step("3");
    assert!(closed > moved && left == few);
}
