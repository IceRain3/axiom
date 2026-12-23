//! What lists, meshes and modules cost a tick. Run by hand with the module
//! of `cells.module.rs`:
//! `AXIOM_MODULE=cells.wasm cargo test --release -p axiom-game --features modules --test module_cost -- --ignored --nocapture`
#![cfg(feature = "modules")]
use axiom_game::behaviors::ScriptSource;
use axiom_game::modules::ModuleSource;
use axiom_game::{Game, Input, Rules};
use axiom_scene::{Document, Node, Scene, Transform};
use std::sync::Arc;
use std::time::Instant;

#[test]
#[ignore = "a measurement"]
fn lists_meshes_and_modules() {
    let Some(path) = std::env::var_os("AXIOM_MODULE") else {
        eprintln!("skipped: AXIOM_MODULE not set");
        return;
    };
    let module = ModuleSource {
        path: "cells.wasm".into(),
        bytes: Arc::new(std::fs::read(path).unwrap()),
        settings: Default::default(),
    };
    let rhai_walk = "for at in 0..4096 { ctx.state.ints[at] = at; }";
    for (name, body) in [
        ("nothing", ""),
        ("Rhai: a list of 4096 numbers", rhai_walk),
        ("module: 4096 cells, 6 neighbours", "ctx.state.m.run(\"open_sides\", [ctx.state.cells]);"),
        ("module: a list of 4096 numbers", "ctx.state.m.run(\"fill\", [ctx.state.floats, 0.5]);"),
        ("module: a mesh of 10082 triangles", "ctx.state.m.run(\"field\", [ctx.state.mesh, 0.5]);"),
        (
            "background: about 100 ms of work",
            "if !(\"job\" in ctx.state) || ctx.state.job.done { ctx.state.job = ctx.state.m.start(\"slow\", [ctx.state.floats, 9000]); ctx.state.jobs += 1; }",
        ),
    ] {
        let source = format!(
            r#"fn start(ctx) {{
                ctx.state.m = ctx.get_module("cells.wasm");
                ctx.state.cells = bytes(4096);
                for at in 0..4096 {{ if at % 3 != 0 {{ ctx.state.cells[at] = 1; }} }}
                ctx.state.ints = ints(4096);
                ctx.state.floats = floats(4096);
                ctx.state.mesh = ctx.create_mesh(#{{}});
                ctx.state.jobs = 0;
            }}
            fn update(ctx) {{ {body} ctx.globals.jobs = ctx.state.jobs; }}"#
        );
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "A".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        let scripts = [ScriptSource {
            node: 1,
            path: "a.rhai".into(),
            source,
            ..Default::default()
        }];
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_behaviors(&scripts)?;
            setup.set_modules(std::slice::from_ref(&module))
        })
        .unwrap();
        game.step(Input::default()).unwrap();
        let mut costs: Vec<f64> = (0..200)
            .map(|_| {
                let start = Instant::now();
                game.step(Input::default()).unwrap();
                let cost = start.elapsed().as_secs_f64() * 1000.0;
                // Frames go on beside the work.
                if name.starts_with("background") {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                cost
            })
            .collect();
        costs.sort_by(f64::total_cmp);
        println!("{name}: {:.3} ms, worst {:.3}", costs[100], costs[199]);
    }
}
