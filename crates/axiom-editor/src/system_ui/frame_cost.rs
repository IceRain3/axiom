//! What a frame of the whole editor costs without a window: the interface,
//! its panels and the Scene or Game view of a scene of 1028 objects, almost
//! all switched off. Run by hand, in release:
//! `AXIOM_TEST_PLUGINS=$PWD/plugins cargo test --release -p axiom-editor
//! --features desktop --lib whole_frame_cost -- --ignored --nocapture`
use super::*;
use axiom_project::{EffectKind, Project};
use serde_json::json;

/// Seconds this thread has worked: without a graphics card its driver
/// draws on other threads, and waiting for them says nothing. Elsewhere
/// than on Linux it is the time of the clock.
fn worked(start: Instant) -> f64 {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|text| text.split(' ').next()?.parse::<f64>().ok())
        .map_or_else(|| start.elapsed().as_secs_f64(), |ns| ns / 1e9)
}

const ROOMS: u32 = 25;
/// The second room, an empty object.
const SCROLLBAR: u32 = 45;
const IN_ROOM: u32 = 40;

const SCRIPT: &str = "fn update(ctx) { ctx.position.y += 0.001; }";

/// 25 rooms (one switched on) with cubes, bodies, scripts, texts and
/// sprites, a light and a camera.
fn write_scene(root: &Path) -> PathBuf {
    std::fs::create_dir_all(root.join("Scripts")).unwrap();
    std::fs::write(root.join("Scripts/Rise.rhai"), SCRIPT).unwrap();
    let mut nodes = vec![
        json!({"id": 1, "name": "Sun", "transform": {"translation": [0, 5, 0], "rotation": [0.8, 0.3, 0.0], "scale": 1}}),
        json!({"id": 2, "name": "Camera", "transform": {"translation": [0, 3, 14], "rotation": [0, 0, 0], "scale": 1}}),
        json!({"id": 3, "name": "Floor", "transform": {"translation": [0, -0.5, 0], "rotation": [0, 0, 0], "scale": 1}, "asset": "__axiom_builtin__/cube.json"}),
    ];
    let mut inactive = Vec::new();
    let mut empty = vec![1, 2];
    let mut bodies = Vec::new();
    let mut scripts = serde_json::Map::new();
    let mut texts = Vec::new();
    let mut sprites = Vec::new();
    let mut id = 3;
    for room in 0..ROOMS {
        id += 1;
        let owner = id;
        empty.push(owner);
        if room > 0 {
            inactive.push(owner);
        }
        nodes.push(json!({"id": owner, "name": format!("Room {room}"), "transform": {"translation": [f64::from(room) * 20.0, 0, 0], "rotation": [0, 0, 0], "scale": 1}}));
        for item in 0..IN_ROOM {
            id += 1;
            let at = [
                f64::from(item % 8) * 1.5 - 5.0,
                0.5 + f64::from(item / 8) * 1.2,
                f64::from(item % 5),
            ];
            let mut node = json!({"id": id, "name": format!("Item {room}.{item}"), "parent": owner,
                "transform": {"translation": at, "rotation": [0, 0, 0], "scale": 1}});
            match item % 10 {
                0 => texts.push(id),
                1 => sprites.push(id),
                _ => node["asset"] = json!("__axiom_builtin__/cube.json"),
            }
            if item % 10 < 2 {
                empty.push(id);
            } else if item % 10 < 5 {
                bodies.push(
                    json!({"node": id, "half_extents": [0.5, 0.5, 0.5], "dynamic": item % 10 == 4}),
                );
            } else if item % 10 == 6 && item < 30 {
                scripts.insert(id.to_string(), json!("Scripts/Rise.rhai"));
            }
            nodes.push(node);
        }
    }
    bodies.push(json!({"node": 3, "half_extents": [40, 0.5, 40], "dynamic": false}));
    let material = json!({"tint": [1, 1, 1, 1], "pbr": {"metallic": 0, "roughness": 0.8, "emissive": [0, 0, 0]}, "normal_strength": 0, "normal_flip_y": false});
    let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/orb-run/Scenes/orb-run-scripted.ascene");
    let mut file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sample).unwrap()).unwrap();
    for unused in ["audio", "particles"] {
        file.as_object_mut().unwrap().remove(unused);
    }
    file["scene"]["nodes"] = nodes.into();
    file["high_id"] = json!(id);
    file["empty_nodes"] = json!(empty);
    file["inactive"] = json!(inactive);
    file["scripts"] = scripts.into();
    file["rules"]["bodies"] = bodies.into();
    file["visual"]["materials"] = json!({ "__axiom_builtin__/cube.json": material });
    let mut project: Project = serde_json::from_value(file).unwrap();
    for id in texts {
        let text = json!({"text": format!("Sign number {id}\nits second line")});
        project
            .effects
            .set(id, EffectKind::TextMesh, Some(Some(text)))
            .unwrap();
    }
    for id in sprites {
        project
            .effects
            .set(id, EffectKind::SpriteRenderer, Some(None))
            .unwrap();
    }
    // A Scrollbar with a call: its section lists the scene's objects.
    use axiom_project::UiComponentKind;
    let call = json!({"on_value_changed": [{"target": 10, "function": "moved"}]});
    for (kind, settings) in [
        (UiComponentKind::RectTransform, json!({})),
        (UiComponentKind::Image, json!({})),
        (UiComponentKind::Scrollbar, call),
    ] {
        project
            .ui
            .set(SCROLLBAR, kind, Some(Some(settings)))
            .unwrap();
    }
    // A walker: the Scene view shows the floors it walks on.
    project.navigation.agents.insert(20, Default::default());
    let path = root.join("Scenes/Rooms.ascene");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string(&project).unwrap()).unwrap();
    path
}

struct Editor {
    app: Application,
    menu: Menu,
    panels: Panels,
    view: Box<dyn SceneView>,
    textures: ViewTextures,
    context: egui::Context,
    start: Instant,
    time: f64,
    /// Seconds of the parts of a frame: panels, tick, interface, views.
    parts: [f64; 5],
}

impl Editor {
    fn frame(&mut self) {
        let start = self.start;
        let mut last = worked(start);
        let mut lap = |part: &mut f64| {
            let now = worked(start);
            *part += now - last;
            last = now;
        };
        self.panels
            .wasm
            .refresh_frame(self.app.engine(), Duration::from_millis(3));
        lap(&mut self.parts[0]);
        let session = self
            .app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>()
            .unwrap();
        self.view.tick(session).unwrap();
        lap(&mut self.parts[1]);
        self.time += 1.0 / 120.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 1080.0),
            )),
            time: Some(self.time),
            ..Default::default()
        };
        let (menu, panels) = (&mut self.menu, &mut self.panels);
        let (view, textures) = (&mut self.view, &mut self.textures);
        let output = self.context.run(input, |ctx| {
            let mut canvas = Canvas {
                view: Some(&mut **view),
                textures: &mut *textures,
            };
            menu.ui(ctx, session, &mut canvas, panels);
        });
        let _ = self
            .context
            .tessellate(output.shapes, output.pixels_per_point);
        lap(&mut self.parts[2]);
        for (kind, _) in self.textures.take_requests() {
            // A tiny picture: here the processor draws it.
            self.view.render_view(kind, [16, 16]).unwrap();
        }
        lap(&mut self.parts[3]);
        self.panels.wasm.apply(self.app.engine_mut());
        lap(&mut self.parts[4]);
    }

    fn measure(&mut self, label: &str) {
        for _ in 0..30 {
            self.frame();
        }
        let frames = 200;
        self.parts = [0.0; 5];
        let mut times = Vec::new();
        for _ in 0..frames {
            let before = worked(self.start);
            self.frame();
            times.push((worked(self.start) - before) * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        let [panels, tick, interface, views, apply] =
            self.parts.map(|part| part * 1000.0 / f64::from(frames));
        eprintln!(
            "{label:<24} median {:6.2}, 99% {:6.2} ms; panels {panels:.2}, tick {tick:.2}, interface {interface:.2}, views {views:.2}, apply {apply:.2}",
            times[times.len() / 2],
            times[times.len() * 99 / 100],
        );
    }
}

#[test]
#[ignore = "a measurement"]
fn whole_frame_cost() {
    let plugins = PathBuf::from(std::env::var_os("AXIOM_TEST_PLUGINS").unwrap());
    let root = std::env::temp_dir().join(format!("axiom-frame-cost-{}", std::process::id()));
    let scene = write_scene(&root);
    let mut app =
        crate::shell::build_with_wasm_plugins(&root, Vec::new(), Vec::new(), None, Some(&plugins))
            .unwrap();
    let gpu = pollster::block_on(GpuContext::headless()).unwrap();
    let services = app.engine_mut().services_mut();
    let driver = *services.get::<SceneDriver>().unwrap();
    let view = (driver.create)(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
    services
        .get_mut::<ProjectSession>()
        .unwrap()
        .open(&scene, &root)
        .unwrap();
    let mut editor = Editor {
        app,
        menu: Menu::default(),
        panels: Panels {
            workspace: Default::default(),
            wasm: Default::default(),
        },
        view,
        textures: ViewTextures::new([
            (ViewKind::Scene, egui::TextureId::User(0)),
            (ViewKind::Game, egui::TextureId::User(1)),
        ]),
        context: egui::Context::default(),
        start: Instant::now(),
        time: 0.0,
        parts: [0.0; 5],
    };
    editor.measure("edit");
    let select = |editor: &mut Editor, id: serde_json::Value| {
        editor
            .app
            .engine_mut()
            .invoke("project_session.select", json!({ "id": id }))
            .unwrap();
    };
    select(&mut editor, json!(9));
    editor.measure("edit, selected");
    let mut worst = 0.0_f64;
    for id in 10..40 {
        select(&mut editor, json!(id));
        let before = worked(editor.start);
        editor.frame();
        worst = worst.max((worked(editor.start) - before) * 1000.0);
        (0..5).for_each(|_| editor.frame());
    }
    eprintln!("the slowest frame after a click: {worst:.2} ms");
    select(&mut editor, json!(null));
    editor.frame();
    select(&mut editor, json!(SCROLLBAR));
    let before = worked(editor.start);
    editor.frame();
    let cost = (worked(editor.start) - before) * 1000.0;
    eprintln!("the frame after a click on a Scrollbar: {cost:.2} ms");
    select(&mut editor, json!(null));
    let session = editor
        .app
        .engine_mut()
        .services_mut()
        .get_mut::<ProjectSession>()
        .unwrap();
    editor.view.play(session, PlayCommand::Play).unwrap();
    editor.panels.workspace.focus(EditorTab::Game);
    editor.measure("play");
    select(&mut editor, json!(9));
    editor.measure("play, selected");
    if std::env::var_os("AXIOM_KEEP_SCENE").is_none() {
        let _ = std::fs::remove_dir_all(&root);
    }
}
