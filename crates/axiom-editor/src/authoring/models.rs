//! glTF/GLB/FBX import: a model file of the asset root is converted once into
//! native meshes, textures and material manifests in a folder beside it,
//! plus a prefab (`<folder>.aprefab`) whose root holds the model's node
//! hierarchy. Dropping a model into the Scene or Hierarchy places that
//! prefab (importing first when needed). Source files are never modified.
use crate::shell::ProjectSession;
use axiom_assets::Manifest;
use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::{json, Value};
use std::path::Path;

pub fn is_model(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".gltf") || lower.ends_with(".glb") || lower.ends_with(".fbx")
}

/// Import `path` again (Unity's Reimport): the generated folder and prefab
/// are replaced; on failure the previous ones are restored. Objects already
/// placed keep working, since file names are the same.
pub fn reimport(session: &mut ProjectSession, path: &str) -> Result<Value> {
    if !is_model(path) {
        return Err(Error(format!("{path} is not a .gltf, .glb or .fbx model")));
    }
    let root = session.root().to_path_buf();
    let prefab = prefab_path(path).ok_or_else(|| Error("bad model path".into()))?;
    let folder = prefab.trim_end_matches(".aprefab").to_owned();
    // Resolve inside the asset root before touching anything.
    crate::authoring::files::resolve(&root, path, false)?;
    let backup = |name: &str| root.join(format!("{name}.reimport-backup"));
    let moved: Vec<&str> = [prefab.as_str(), folder.as_str()]
        .into_iter()
        .filter(|name| root.join(name).exists())
        .collect();
    for name in &moved {
        let _ = std::fs::remove_dir_all(backup(name));
        let _ = std::fs::remove_file(backup(name));
        std::fs::rename(root.join(name), backup(name)).map_err(|error| Error(error.to_string()))?;
    }
    let result = import(session, path);
    for name in &moved {
        let saved = backup(name);
        if result.is_ok() {
            if saved.is_dir() {
                let _ = std::fs::remove_dir_all(&saved);
            } else {
                let _ = std::fs::remove_file(&saved);
            }
        } else {
            let _ = std::fs::rename(&saved, root.join(name));
        }
    }
    session.files_changed();
    result
}

/// The prefab an import of `path` writes (or wrote): `Models/Duck.glb` →
/// `Models/Duck.aprefab`.
pub fn prefab_path(path: &str) -> Option<String> {
    let (stem, _) = path.rsplit_once('.')?;
    Some(format!("{stem}.aprefab"))
}

/// Convert `path` (a .gltf, .glb or .fbx under the asset root). Returns
/// `{prefab, folder, nodes, meshes, triangles, warnings}`.
pub fn import(session: &mut ProjectSession, path: &str) -> Result<Value> {
    if !is_model(path) {
        return Err(Error(format!("{path} is not a .gltf, .glb or .fbx model")));
    }
    let root = session.root().to_path_buf();
    let source = crate::authoring::files::resolve(&root, path, false)?;
    let prefab = prefab_path(path).ok_or_else(|| Error("bad model path".into()))?;
    if root.join(&prefab).exists() {
        return Err(Error(format!(
            "{prefab} already exists; delete it (and its folder) to import again"
        )));
    }
    let folder = prefab.trim_end_matches(".aprefab").to_owned();
    if root.join(&folder).exists() {
        return Err(Error(format!(
            "{folder} already exists; delete it to import again"
        )));
    }
    let package = if path.to_ascii_lowercase().ends_with(".fbx") {
        axiom_assets::fbx_import::convert(&source)?
    } else {
        axiom_assets::gltf_import::convert(&source)?
    };
    package.write_new(&root.join(&folder))?;
    let result = finish(session, &folder, &prefab, path);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(root.join(&folder));
        let _ = std::fs::remove_file(root.join(&prefab));
    }
    session.files_changed();
    let (nodes, meshes) = result?;
    // What the static import left out goes to the Console.
    let left_out = package.report.warnings.iter();
    let left_out = left_out.map(|warning| format!("{path}: {warning}"));
    for warning in left_out.chain(heavy_skin(path, package.report.skinned_vertices)) {
        session.log(
            crate::shell::LogLevel::Warning,
            "import",
            warning,
            Some(path.to_owned()),
            None,
        );
    }
    Ok(json!({
        "prefab": prefab,
        "folder": folder,
        "nodes": nodes,
        "meshes": meshes,
        "triangles": package.report.triangles,
        "skins": package.report.skins,
        "skinned_vertices": package.report.skinned_vertices,
        "animations": package.report.animations,
        "warnings": package.report.warnings,
    }))
}

/// Vertices of a character ten of which move in about 7 ms.
const HEAVY_SKIN: usize = 20_000;

/// Advice for a model whose bones move too many vertices.
fn heavy_skin(path: &str, vertices: usize) -> Option<String> {
    (vertices > HEAVY_SKIN).then(|| {
        format!(
            "{path}: тяжёлая модель с костями, вершин: {vertices}. Их двигает процессор, и несколько таких персонажей замедлят игру. Упростите модель до {HEAVY_SKIN} вершин или меньше и переимпортируйте."
        )
    })
}

/// Point the package at its folder and save the prefab.
fn finish(
    session: &ProjectSession,
    folder: &str,
    prefab: &str,
    source: &str,
) -> Result<(usize, usize)> {
    let root = session.root();
    let directory = root.join(folder);
    let prefixed = |file: &str| format!("{folder}/{file}");
    // Manifests name their mesh and textures relative to the asset root.
    let mut meshes = 0;
    let mut clips = Vec::new();
    for entry in std::fs::read_dir(&directory).map_err(|error| Error(error.to_string()))? {
        let entry = entry.map_err(|error| Error(error.to_string()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(number) = name
            .strip_prefix("anim-")
            .and_then(|rest| rest.strip_suffix(".aanim"))
            .and_then(|number| number.parse::<usize>().ok())
        {
            clips.push((number, prefixed(&name)));
            continue;
        }
        if !(name.starts_with("material-") && name.ends_with(".json")) {
            continue;
        }
        let file = entry.path();
        let bytes = std::fs::read(&file).map_err(|error| Error(error.to_string()))?;
        let mut manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|error| Error(error.to_string()))?;
        manifest.mesh = prefixed(&manifest.mesh);
        manifest.texture = prefixed(&manifest.texture);
        if let Some(normal) = &mut manifest.normal_map {
            normal.texture = prefixed(&normal.texture);
        }
        if let Some(skin) = &mut manifest.skin {
            *skin = prefixed(skin);
        }
        let text =
            serde_json::to_vec_pretty(&manifest).map_err(|error| Error(error.to_string()))?;
        std::fs::write(&file, text).map_err(|error| Error(error.to_string()))?;
        meshes += 1;
    }
    let scene_file = directory.join("scene.json");
    let scene =
        Scene::from_json(&std::fs::read(&scene_file).map_err(|error| Error(error.to_string()))?)?;
    std::fs::remove_file(&scene_file).map_err(|error| Error(error.to_string()))?;
    // One root named after the model holds the glTF scene's top nodes.
    let mut nodes = scene.document().nodes.clone();
    let wrapper = nodes.iter().map(|node| node.id).max().unwrap_or(0) + 1;
    for node in &mut nodes {
        if node.parent.is_none() {
            node.parent = Some(wrapper);
        }
        if let Some(asset) = &mut node.asset {
            *asset = prefixed(asset);
        }
    }
    let name = Path::new(source).file_stem().map_or_else(
        || "Model".into(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    nodes.insert(
        0,
        Node {
            id: wrapper,
            name,
            parent: None,
            transform: Transform::default(),
            asset: None,
        },
    );
    let count = nodes.len();
    let scene = Scene::new(Document { version: 1, nodes })?;
    let mut project = axiom_project::Project::from_scene(root, &scene, None, None)?;
    // The wrapper and every node without a mesh (bones, pivots) are empty
    // objects, not default cubes.
    project.empty_nodes.extend(
        scene
            .document()
            .nodes
            .iter()
            .filter(|node| node.asset.is_none())
            .map(|node| node.id),
    );
    // The model's clips play on its root, like Unity's Animator.
    clips.sort();
    clips.truncate(axiom_game::animators::MAX_ANIMATOR_CLIPS);
    if !clips.is_empty() {
        let settings = axiom_project::AnimatorSettings {
            clips: clips.into_iter().map(|(_, path)| path).collect(),
            ..Default::default()
        };
        project = project.stage_animator(wrapper, Some(settings))?;
    }
    project.validate_assets(root)?;
    project.export_prefab(wrapper)?.save(root, prefab)?;
    Ok((count, meshes))
}

/// The prefab for a dropped model: imported now unless done before.
pub fn prefab_for(session: &mut ProjectSession, path: &str) -> Result<String> {
    let prefab = prefab_path(path).ok_or_else(|| Error("bad model path".into()))?;
    if session.root().join(&prefab).is_file() {
        return Ok(prefab);
    }
    import(session, path)?;
    Ok(prefab)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_characters_are_reported() {
        assert_eq!(heavy_skin("a.fbx", 0), None);
        assert_eq!(heavy_skin("a.fbx", HEAVY_SKIN), None);
        let text = heavy_skin("a.fbx", 69_000).unwrap();
        assert!(text.starts_with("a.fbx: ") && text.contains("69000"));
    }

    #[test]
    fn imports_a_gltf_as_a_prefab_once_and_places_it() {
        let root = std::env::temp_dir().join(format!("axiom-model-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf");
        for entry in std::fs::read_dir(&demo).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), root.join("Models").join(entry.file_name())).unwrap();
        }
        let mut session = ProjectSession::new(&root).unwrap();
        let report = import(&mut session, "Models/demo.gltf").unwrap();
        assert_eq!(report["prefab"], "Models/demo.aprefab");
        assert_eq!(report["meshes"], 2);
        assert!(root.join("Models/demo/material-0.json").is_file());
        assert!(!root.join("Models/demo/scene.json").exists());
        assert!(
            import(&mut session, "Models/demo.gltf").is_err(),
            "imported once"
        );
        assert!(import(&mut session, "Models/missing.gltf").is_err());
        // Dropping the model again reuses the prefab.
        let prefab = prefab_for(&mut session, "Models/demo.gltf").unwrap();
        let id = crate::authoring::prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let project = session.project();
        let root_node = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .unwrap();
        assert_eq!(root_node.name, "demo");
        assert!(project.empty_nodes.contains(&id));
        // Nodes without meshes stay empty after placing the prefab.
        for node in &project.scene.nodes {
            assert_eq!(
                node.asset.is_none(),
                project.empty_nodes.contains(&node.id),
                "{}",
                node.name
            );
        }
        let meshes: Vec<&String> = project
            .scene
            .nodes
            .iter()
            .filter_map(|node| node.asset.as_ref())
            .collect();
        assert_eq!(meshes.len(), 3);
        assert!(meshes.iter().all(|path| path.starts_with("Models/demo/")));
        // Mesh colours come from the glTF materials, not the defaults.
        let settings = &project.visual.materials[meshes[0]];
        let manifest: Manifest =
            serde_json::from_slice(&std::fs::read(root.join(meshes[0])).unwrap()).unwrap();
        assert_eq!(settings.tint, manifest.tint);
        project.validate_assets(&root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn fbx_models_and_animation_files_import_and_share_clips() {
        let root = std::env::temp_dir().join(format!("axiom-fbx-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fbx");
        for name in ["wave.fbx", "Wave Only.fbx"] {
            std::fs::copy(source.join(name), root.join("Models").join(name)).unwrap();
        }
        let mut session = ProjectSession::new(&root).unwrap();
        let report = import(&mut session, "Models/wave.fbx").unwrap();
        assert_eq!(report["animations"], 1);
        let report = import(&mut session, "Models/Wave Only.fbx").unwrap();
        assert_eq!(
            (report["animations"].as_u64(), report["meshes"].as_u64()),
            (Some(1), Some(0))
        );
        // Reimport replaces the generated files and keeps working.
        reimport(&mut session, "Models/wave.fbx").unwrap();
        assert!(root.join("Models/wave/anim-0.aanim").is_file());
        assert!(!root.join("Models/wave.reimport-backup").exists());
        let prefab = prefab_for(&mut session, "Models/wave.fbx").unwrap();
        let id = crate::authoring::prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let mut settings = session.project().animators.components[&id].clone();
        settings.clips.push("Models/Wave Only/anim-0.aanim".into());
        settings.clip = 1;
        session.set_animator(id, Some(settings)).unwrap();
        let reports = session.animator_reports(id);
        assert_eq!(reports.len(), 2);
        assert!(reports
            .iter()
            .all(|report| report.missing == 0 && !report.retargeted));
        let joint = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.name == "mixamorig:Joint")
            .unwrap()
            .id;
        let mut runtime = session.project().start_game(&root).unwrap();
        // Half way through the looping clip: 45° of its 90°.
        for _ in 0..30 {
            runtime.advance(1.0 / 60.0).unwrap();
        }
        let game = runtime.game();
        assert_eq!(
            game.animator_status(id).unwrap().clip.as_deref(),
            Some("Wave Only")
        );
        let turned = game.node_world(joint).unwrap().x_axis;
        assert!(
            (turned.y - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.05,
            "the joint turns towards +Y: {turned:?}"
        );
        drop(runtime);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn skinned_models_get_bones_an_animator_and_play() {
        let root = std::env::temp_dir().join(format!("axiom-skin-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/skin.gltf");
        std::fs::copy(source, root.join("Models/skin.gltf")).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let report = import(&mut session, "Models/skin.gltf").unwrap();
        assert_eq!(
            (report["skins"].as_u64(), report["animations"].as_u64()),
            (Some(1), Some(1))
        );
        let prefab = prefab_for(&mut session, "Models/skin.gltf").unwrap();
        let id = crate::authoring::prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let project = session.project().clone();
        assert_eq!(
            project.animators.components[&id].clips,
            vec!["Models/skin/anim-0.aanim".to_owned()]
        );
        let node = |name: &str| {
            project
                .scene
                .nodes
                .iter()
                .find(|node| node.name == name)
                .unwrap()
                .clone()
        };
        let (mesh, joint, bone_root) = (node("Mesh"), node("Joint"), node("Root"));
        let asset_path = mesh.asset.clone().unwrap();
        let manifest: Manifest =
            serde_json::from_slice(&std::fs::read(root.join(&asset_path)).unwrap()).unwrap();
        assert_eq!(manifest.skin.as_deref(), Some("Models/skin/skin-0.askin"));
        // The skin binds to the placed copy's bones.
        let mut store = axiom_assets::AssetStore::default();
        let loaded = store.load(&root, Path::new(&asset_path)).unwrap();
        let asset = store.get(loaded).unwrap();
        let nodes: Vec<axiom_game::skinning::SkinNode<'_>> = project
            .scene
            .nodes
            .iter()
            .map(|node| axiom_game::skinning::SkinNode {
                id: node.id,
                parent: node.parent,
                name: &node.name,
            })
            .collect();
        let mut skinned = axiom_game::skinning::SkinnedMesh::bind(
            &root,
            &nodes,
            mesh.id,
            &asset,
            &mut Default::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(skinned.joints, vec![bone_root.id, joint.id]);
        // Play: the Animator turns the joint and the mesh follows it.
        let mut runtime = project.start_game(&root).unwrap();
        let rest = runtime.game().node_world(joint.id).unwrap();
        let inputs: Vec<u32> = skinned.inputs().collect();
        let worlds = |game: &axiom_game::Game| -> std::collections::BTreeMap<u32, glam::Mat4> {
            game.node_worlds(inputs.clone()).into_iter().collect()
        };
        let first = worlds(runtime.game());
        assert!(skinned.deform(|id| first.get(&id).copied()));
        // Nothing moved: nothing to upload, until the copy is a new one.
        assert!(!skinned.deform(|id| first.get(&id).copied()));
        skinned.reset();
        assert!(skinned.deform(|id| first.get(&id).copied()));
        let bind: Vec<[f32; 3]> = skinned.vertices().iter().map(|v| v.position).collect();
        runtime.advance(0.5).unwrap();
        let game = runtime.game();
        assert_eq!(
            game.animator_status(id).unwrap().clip.as_deref(),
            Some("Bend")
        );
        let turned = game.node_world(joint.id).unwrap();
        assert!(
            (turned.x_axis - rest.x_axis).length() > 1e-3,
            "{rest:?} → {turned:?}"
        );
        let later = worlds(game);
        assert!(skinned.deform(|id| later.get(&id).copied()));
        assert!(skinned
            .vertices()
            .iter()
            .zip(&bind)
            .any(
                |(vertex, bind)| (glam::Vec3::from(vertex.position) - glam::Vec3::from(*bind))
                    .length()
                    > 1e-3
            ));
        drop(runtime);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
