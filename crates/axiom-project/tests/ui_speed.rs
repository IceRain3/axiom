//! What large windows cost a frame: cells of a picture and a text, at rest
//! and with changes in every tick. Run by hand:
//! `cargo test --release -p axiom-project --all-features --test ui_speed --
//! --ignored --nocapture`.
#![cfg(feature = "desktop")]
use axiom_game::ui_canvas::{CanvasPainter, CanvasScene};
use axiom_project::{Project, ProjectSettings};
use axiom_render::gpu3d::{GpuContext, Renderer3d};
use axiom_render::scene3d::Camera3d;
use axiom_scene::{Document, Node, Scene};
use serde_json::json;
use std::time::Instant;

fn node(id: u32, parent: Option<u32>) -> Node {
    Node {
        id,
        name: format!("N{id}"),
        parent,
        transform: Default::default(),
        asset: None,
    }
}

/// So many cells on a canvas of 1280 by 720.
fn window(count: u32) -> Project {
    let cells = (0..count).flat_map(|at| {
        let first = at * 2 + 10;
        [node(first, Some(2)), node(first + 1, Some(first))]
    });
    let nodes = [node(1, None), node(2, None)].into_iter().chain(cells);
    let nodes: Vec<Node> = nodes.collect();
    let ids: Vec<u32> = nodes.iter().map(|node| node.id).collect();
    let scene = Scene::new(Document { version: 1, nodes }).unwrap();
    let mut project = Project::from_scene(&std::env::temp_dir(), &scene, None, None).unwrap();
    project.empty_nodes.extend(ids);
    let columns = (count as f32 * 16.0 / 9.0).sqrt().ceil() as u32;
    let side = 1280.0 / columns as f32;
    let (mut rects, mut images, mut texts) = (json!({}), json!({}), json!({}));
    for at in 0..count {
        let (first, x, y) = (at * 2 + 10, at % columns, at / columns);
        rects[first.to_string()] = json!({"anchor_min": [0, 1], "anchor_max": [0, 1],
            "pivot": [0, 1], "size_delta": [side - 1.0, side - 1.0],
            "anchored_position": [x as f32 * side, -(y as f32) * side]});
        rects[(first + 1).to_string()] =
            json!({"anchor_min": [0, 0], "anchor_max": [1, 1], "size_delta": [0, 0]});
        images[first.to_string()] = json!({"color": [0.2, 0.3, 0.4, 1.0]});
        texts[(first + 1).to_string()] = json!({"text": format!("{:04}", at), "font_size": 7,
            "color": [1, 1, 1, 1], "vertical_overflow": "overflow",
            "horizontal_overflow": "overflow"});
    }
    project.ui = serde_json::from_value(json!({"canvases": {"2": {}}, "rect_transforms": rects,
        "images": images, "texts": texts}))
    .unwrap();
    project
}

#[test]
#[ignore = "a measurement"]
fn ui_speed() {
    let root = std::env::temp_dir().join(format!("axiom-ui-speed-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let context = pollster::block_on(GpuContext::headless()).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let frames = if std::env::var("AXIOM_UI_SPEED").is_ok() {
        600
    } else {
        60
    };
    let changes = [
        ("at rest", ""),
        (
            "one text",
            "let one = ctx.state.t; one.text = `${ctx.frame % 9000 + 1000}`;",
        ),
        (
            "one colour",
            "let one = c[7]; one.color = color(0.1, (ctx.frame % 10) / 10.0, 0.2);",
        ),
        (
            "one place",
            "let one = c[7]; one.ui_position = vec3(ctx.frame % 50, -20, 0);",
        ),
        (
            "100 places",
            "for i in 0..100 { let one = c[i]; one.ui_position = vec3(i * 9 + ctx.frame % 7, -20, 0); }",
        ),
    ];
    for count in [100, 1000, 5000] {
        for (name, change) in changes {
            // One of them, like "5000 one text".
            let wanted = std::env::var("AXIOM_UI_SPEED");
            if wanted.is_ok_and(|own| own != format!("{count} {name}")) {
                continue;
            }
            let source = format!(
                "fn start(ctx) {{ let c = []; for i in 0..100 {{ c.push(ctx.find(`N${{i * 2 + 10}}`)); }} ctx.state.c = c; ctx.state.t = ctx.find(\"N25\"); }}
                 fn update(ctx) {{ let c = ctx.state.c; {change} }}"
            );
            std::fs::write(root.join("Main.rhai"), source).unwrap();
            let project = window(count)
                .stage_script(1, Some("Main.rhai".into()))
                .unwrap();
            let input = ProjectSettings::default().compile_input().unwrap();
            let mut game = project.start_project_game(&root, &input).unwrap();
            game.set_pointer(axiom_game::events::PointerInput {
                size: [1280.0, 720.0],
                ..Default::default()
            });
            let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
            let mut painter = CanvasPainter::default();
            painter.set_root(&root);
            let mut target = None;
            let mut times = [Vec::new(), Vec::new(), Vec::new()];
            for frame in 0..frames {
                let start = Instant::now();
                game.advance(axiom_game::FIXED_DT).unwrap();
                let tick = start.elapsed().as_secs_f64() * 1000.0;
                let own = game.game();
                let start = Instant::now();
                renderer.effects_mut().clear();
                painter
                    .draw(
                        &mut renderer,
                        &CanvasScene {
                            components: own.ui_components().unwrap(),
                            layout: own.ui_layout(),
                            widgets: own.widgets(),
                            world: &|_| None,
                            stamp: own.ui_stamp(),
                            touched: &|since| own.ui_touched(since),
                        },
                    )
                    .unwrap();
                let draw = start.elapsed().as_secs_f64() * 1000.0;
                renderer
                    .render_to(&mut target, [1280, 720], &[], &Camera3d::default())
                    .unwrap();
                if frame >= 20 {
                    times[0].push(tick);
                    times[1].push(draw);
                    times[2].push(renderer.stats().encode_submit_ms);
                }
                context.device().poll(wgpu::Maintain::Wait);
            }
            let [tick, draw, submit] = times.map(|mut own| {
                own.sort_by(f64::total_cmp);
                own[own.len() / 2]
            });
            let draws = renderer.stats().effect_draw_calls;
            println!("{count:5} {name:10}: tick {tick:6.2}, draw {draw:6.2}, submit {submit:6.2}, whole {:6.2} ms, {draws} draws", tick + draw + submit);
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
