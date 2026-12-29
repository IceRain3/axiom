//! Prefab authoring: create a `.aprefab` from an object, place instances,
//! apply instance changes to the file (and the other instances), revert
//! and unpack. Every step is one undo step of the scene; files are only
//! written when creating or applying.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_project::Prefab;

/// File name for an object: letters, digits, spaces, `-` and `_`.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let stem = stem.trim();
    if stem.is_empty() {
        "Prefab".into()
    } else {
        stem.into()
    }
}

/// Save object `id` (with children) as a prefab in `folder` ("" = root,
/// default "Prefabs") and link the object to it; returns the file path.
pub fn create(session: &mut ProjectSession, id: u32, folder: Option<&str>) -> Result<String> {
    let project = session.project();
    let name = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .map(|node| node.name.clone())
        .ok_or_else(|| Error(format!("no object {id}")))?;
    let prefab = project.export_prefab(id)?;
    let folder = folder.unwrap_or("Prefabs").trim_matches('/').to_owned();
    let directory = if folder.is_empty() {
        session.root().to_path_buf()
    } else {
        axiom_project::check_prefab_path(&format!("{folder}/x.aprefab"))?;
        session.root().join(&folder)
    };
    std::fs::create_dir_all(&directory).map_err(|error| Error(error.to_string()))?;
    let stem = file_stem(&name);
    let mut file = format!("{stem}.aprefab");
    for number in 1..1000 {
        if !directory.join(&file).exists() {
            break;
        }
        file = format!("{stem} {number}.aprefab");
    }
    let path = if folder.is_empty() {
        file
    } else {
        format!("{folder}/{file}")
    };
    prefab.save(session.root(), &path)?;
    let candidate = session.project().stage_link_prefab(id, &path)?;
    session.commit_prefab(candidate, false)?;
    session.files_changed();
    Ok(path)
}

/// Place an instance of the prefab at `path`; returns its root id.
pub fn instantiate(
    session: &mut ProjectSession,
    path: &str,
    parent: Option<u32>,
    at: Option<[f32; 3]>,
) -> Result<u32> {
    let prefab = Prefab::load(session.root(), path)?;
    let (mut candidate, root) = session
        .project()
        .stage_instantiate(&prefab, path, parent, at)?;
    adopt_mesh_settings(&mut candidate, session.project(), session.root());
    session.check(&candidate)?;
    session.commit_prefab(candidate, true)?;
    session.select(Some(root))?;
    Ok(root)
}

/// Colour and PBR values of the manifest of a mesh.
pub(crate) fn own_look(
    root: &std::path::Path,
    path: &str,
) -> Result<axiom_assets::MaterialSettings> {
    let mut store = axiom_assets::AssetStore::default();
    let id = store.load(root, std::path::Path::new(path))?;
    let material = &store.get(id)?.material;
    Ok(axiom_assets::MaterialSettings::from_manifest(material))
}

/// Meshes new to the scene take their colour and PBR values from their
/// manifests (an imported model's materials), not the defaults. Those whose
/// files are gone keep the defaults.
pub(crate) fn adopt_mesh_settings(
    candidate: &mut axiom_project::Project,
    before: &axiom_project::Project,
    root: &std::path::Path,
) {
    let new: Vec<String> = candidate
        .visual
        .materials
        .keys()
        .filter(|path| !before.visual.materials.contains_key(*path))
        .filter(|path| {
            axiom_assets::builtin::Primitive::from_path(std::path::Path::new(path)).is_none()
        })
        .cloned()
        .collect();
    for path in new {
        if let Ok(look) = own_look(root, &path) {
            candidate.visual.materials.insert(path, look);
        }
    }
}

/// The instance of an object: (root, path).
fn instance(session: &ProjectSession, id: u32) -> Result<(u32, String)> {
    session
        .project()
        .prefab_instance(id)
        .map(|(root, path)| (root, path.to_owned()))
        .ok_or_else(|| Error("the object is not part of a prefab instance".into()))
}

/// Write the instance to its prefab file and update the other instances.
pub fn apply(session: &mut ProjectSession, id: u32) -> Result<String> {
    let (root, path) = instance(session, id)?;
    // Without its file the instance makes it anew.
    let before = match Prefab::load(session.root(), &path) {
        Ok(before) => before,
        Err(_) if !session.root().join(&path).exists() => session.project().export_prefab(root)?,
        Err(error) => return Err(error),
    };
    let (prefab, known) = session.project().export_instance(root, &before)?;
    let prefab = prefab.placed_as(&before);
    let candidate = known.stage_update_instances(&path, &before, &prefab)?;
    write(session, &path, &prefab, candidate)?;
    Ok(path)
}

/// Write a prefab and publish the scene whose instances follow it.
fn write(
    session: &mut ProjectSession,
    path: &str,
    prefab: &Prefab,
    candidate: axiom_project::Project,
) -> Result<()> {
    session.check(&candidate)?;
    prefab.save(session.root(), path)?;
    session.commit_prefab(candidate, true)?;
    session.files_changed();
    Ok(())
}

/// One thing the instance has of its own goes to the file and to the other
/// instances.
pub fn apply_override(session: &mut ProjectSession, id: u32, token: &str) -> Result<()> {
    let (root, path) = instance(session, id)?;
    let before = Prefab::load(session.root(), &path)?;
    let project = session.project();
    let prefab = project.stage_apply_override(root, token, &before)?;
    let candidate = project.stage_take_override(root, token, &path, &before, &prefab)?;
    write(session, &path, &prefab, candidate)
}

/// One thing the instance has of its own is as in the file again.
pub fn revert_override(session: &mut ProjectSession, id: u32, token: &str) -> Result<()> {
    let (root, path) = instance(session, id)?;
    let prefab = Prefab::load(session.root(), &path)?;
    let candidate = session
        .project()
        .stage_revert_override(root, token, &prefab)?;
    session.check(&candidate)?;
    session.commit_prefab(candidate, true)
}

/// Replace the instance's content from its prefab file.
pub fn revert(session: &mut ProjectSession, id: u32) -> Result<()> {
    let (root, path) = instance(session, id)?;
    let prefab = Prefab::load(session.root(), &path)?;
    let candidate = session.project().stage_revert_instance(root, &prefab)?;
    session.check(&candidate)?;
    session.commit_prefab(candidate, true)
}

/// Turn the instance into ordinary objects.
pub fn unpack(session: &mut ProjectSession, id: u32) -> Result<()> {
    let (root, _) = instance(session, id)?;
    let mut candidate = session.project().clone();
    candidate.prefabs.remove(&root);
    candidate.prefab_links.remove(&root);
    session.commit_prefab(candidate, false)
}

/// Prefab section context of an object.
pub fn info(session: &ProjectSession, id: u32) -> serde_json::Value {
    let Some((root, path)) = session.project().prefab_instance(id) else {
        return serde_json::json!({ "id": id, "instance": null });
    };
    let loaded = session.cached_prefab(path);
    let (exists, own) = match &loaded {
        Ok(prefab) => (
            true,
            session
                .project()
                .prefab_overrides(root, prefab)
                .unwrap_or_default(),
        ),
        Err(_) => (false, Vec::new()),
    };
    // A list nobody could read is no help.
    const SHOWN: usize = 200;
    serde_json::json!({
        "id": id,
        "instance": {
            "root": root,
            "path": path,
            "is_root": root == id,
            "exists": exists,
            "modified": !own.is_empty(),
            "count": own.len(),
            "overrides": own.iter().take(SHOWN).collect::<Vec<_>>(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_file_names() {
        assert_eq!(file_stem("Enemy: Big/2"), "Enemy_ Big_2");
        assert_eq!(file_stem("  "), "Prefab");
    }
}
