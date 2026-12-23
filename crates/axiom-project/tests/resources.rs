//! What a build packs because a script names it.
use axiom_assets::surfaces::{MaterialFile, SurfaceMaterial};
use axiom_project::{Project, ScriptComponent};
use axiom_scene::{Document, Node, Scene, Transform};

#[test]
fn materials_named_in_scripts_are_packed_with_their_pictures() {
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
        r#"fn start(ctx) { ctx.state.look = "Materials/Grass.amat"; }"#,
    )
    .unwrap();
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
    std::fs::remove_dir_all(&root).unwrap();
    assert!(files.contains("Materials/Grass.amat"), "{files:?}");
    assert!(files.contains("Materials/grass.png"), "{files:?}");
    assert!(!files.contains("Materials/Unused.amat"), "{files:?}");
}
