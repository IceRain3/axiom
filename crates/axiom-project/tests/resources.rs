//! What a build packs because a script names it.
use axiom_assets::surfaces::{MaterialFile, SurfaceMaterial};
use axiom_project::{Project, ScriptComponent};
use axiom_scene::{Document, Node, Scene, Transform};

#[test]
fn files_named_in_scripts_are_packed_with_what_they_need() {
    let root = std::env::temp_dir().join(format!("axiom-named-{}", std::process::id()));
    std::fs::create_dir_all(root.join("Materials")).unwrap();
    std::fs::write(root.join("Materials/grass.png"), b"picture").unwrap();
    let material = MaterialFile::new(SurfaceMaterial {
        albedo: Some("Materials/grass.png".into()),
        ..Default::default()
    });
    let text = serde_json::to_vec(&material).unwrap();
    std::fs::write(root.join("Materials/Grass.amat"), &text).unwrap();
    std::fs::write(root.join("Materials/Unused.amat"), &text).unwrap();
    std::fs::write(
        root.join("ground.rhai"),
        r#"fn start(ctx) { ctx.state.look = "Materials/Grass.amat";
            ctx.model = "Models/tree.json"; ctx.model = "Sounds/step.wav";
            ctx.state.sum = ctx.get_module("Modules/sum.wasm").run("add", [2, 3]); }"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("Models")).unwrap();
    std::fs::create_dir_all(root.join("Sounds")).unwrap();
    std::fs::write(root.join("Sounds/step.wav"), b"sound").unwrap();
    for file in ["Models/tree.mesh", "Models/bark.png"] {
        std::fs::write(root.join(file), b"data").unwrap();
    }
    std::fs::write(
        root.join("Models/tree.json"),
        r#"{"mesh": "Models/tree.mesh", "texture": "Models/bark.png", "tint": [1, 1, 1, 1]}"#,
    )
    .unwrap();
    // (module (func (export "add") (param i32 i32) (result i32)
    //   (i32.add (local.get 0) (local.get 1))))
    let module = b"\0asm\x01\0\0\0\x01\x07\x01\x60\x02\x7f\x7f\x01\x7f\x03\x02\x01\0\
        \x07\x07\x01\x03add\0\0\x0a\x09\x01\x07\0\x20\0\x20\x01\x6a\x0b";
    std::fs::create_dir_all(root.join("Modules")).unwrap();
    std::fs::write(root.join("Modules/sum.wasm"), module).unwrap();
    std::fs::write(root.join("Modules/sum.wasm.json"), r#"{"call_ms": 100}"#).unwrap();
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![Node {
            id: 1,
            name: "Ground".into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        }],
    });
    let mut project = Project::from_scene(&root, &scene.unwrap(), None, None).unwrap();
    let component: ScriptComponent =
        serde_json::from_value(serde_json::json!({"path": "ground.rhai"})).unwrap();
    project.scripts.insert(1, vec![component]);
    let files = project.resource_files(&root).unwrap();
    // The game has its module before the first tick.
    let mut game = project.start_game(&root).unwrap();
    game.advance(1.0 / 60.0).unwrap();
    std::fs::write(root.join("Modules/sum.wasm.json"), r#"{"call": 100}"#).unwrap();
    let wrong = project.start_game(&root).err().unwrap();
    assert!(
        wrong.0.contains("Modules/sum.wasm.json: unknown field"),
        "{wrong}"
    );
    std::fs::remove_dir_all(&root).unwrap();
    assert!(files.contains("Materials/Grass.amat"), "{files:?}");
    assert!(files.contains("Materials/grass.png"), "{files:?}");
    assert!(!files.contains("Materials/Unused.amat"), "{files:?}");
    for file in [
        "Models/tree.json",
        "Models/tree.mesh",
        "Models/bark.png",
        "Sounds/step.wav",
    ] {
        assert!(files.contains(file), "{file}: {files:?}");
    }
    assert!(files.contains("Modules/sum.wasm"), "{files:?}");
    assert!(files.contains("Modules/sum.wasm.json"), "{files:?}");
}
