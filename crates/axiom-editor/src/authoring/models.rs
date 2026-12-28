//! glTF/GLB/FBX/OBJ import: a model file of the asset root is converted once into
//! native meshes, textures and material manifests in a folder beside it,
//! plus a prefab (`<folder>.aprefab`) whose root holds the model's node
//! hierarchy. Dropping a model into the Scene or Hierarchy places that
//! prefab (importing first when needed). Source files are never modified.
use crate::shell::ProjectSession;
use axiom_animation::avatar::{Avatar, AvatarKind, AVATAR_FILE};
use axiom_animation::model::{ModelClip, ModelSkin, RestBone};
use axiom_assets::import_options::ImportOptions;
use axiom_assets::Manifest;
use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

pub fn is_model(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".gltf", ".glb", ".fbx", ".obj"]
        .iter()
        .any(|extension| lower.ends_with(extension))
}

/// Whether an `.obj` is the work of the editor: a mesh in the folder of an
/// imported model, or of a Terrain. It is not a model to import.
pub fn is_part(root: &Path, path: &str) -> bool {
    let Some((folder, name)) = path.rsplit_once('/') else {
        return false;
    };
    let numbered = |start: &str| {
        let number = name.strip_prefix(start);
        let number = number.and_then(|rest| rest.strip_suffix(".obj"));
        number.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    };
    numbered("mesh-")
        && (root.join(format!("{folder}.aprefab")).is_file()
            || root.join(folder).join("material-0.json").is_file())
        || numbered("terrain-") && folder.starts_with("Terrains/")
}

fn check_model(root: &Path, path: &str) -> Result<()> {
    if !is_model(path) {
        return Err(Error(format!(
            "{path} is not a .gltf, .glb, .fbx or .obj model"
        )));
    }
    if is_part(root, path) {
        return Err(Error(format!(
            "{path} is a part of an imported model; use the model or its prefab"
        )));
    }
    Ok(())
}

/// Import `path` again (Unity's Reimport): the generated folder and prefab
/// are replaced; on failure the previous ones are restored. Objects already
/// placed show the new meshes and pictures at once: file names are the same.
/// Those nobody changed get the parts and places of the new prefab too.
pub fn reimport(session: &mut ProjectSession, path: &str) -> Result<Value> {
    let root = session.root().to_path_buf();
    check_model(&root, path)?;
    let prefab = prefab_path(path).ok_or_else(|| Error("bad model path".into()))?;
    let folder = prefab.trim_end_matches(".aprefab").to_owned();
    // Resolve inside the asset root before touching anything.
    crate::authoring::files::resolve(&root, path, false)?;
    let before = Kept::read(&root, &folder);
    let old = Old::read(session, &prefab, &folder);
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
    let result = import_keeping(session, path, before);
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
    session.drop_clips(&folder);
    session.files_changed();
    if result.is_ok() {
        renew_placed(session, &prefab, old)?;
    }
    result
}

/// What was set in the files of a former import and is set in those of the
/// next one too.
#[derive(Default)]
pub(crate) struct Kept {
    avatar: Option<Avatar>,
    /// By the name of the clip.
    clips: BTreeMap<String, ModelClip>,
}

impl Kept {
    fn read(root: &Path, folder: &str) -> Self {
        let files = std::fs::read_dir(root.join(folder)).into_iter().flatten();
        let clips = files.flatten().filter_map(|entry| {
            let path = entry.path();
            let clip = path.extension().is_some_and(|kind| kind == "aanim");
            let mut clip = clip.then(|| ModelClip::load(&path).ok())??;
            // Only what is set, not the keys.
            clip.channels = Vec::new();
            clip.skeleton = Vec::new();
            Some((clip.name.clone(), clip))
        });
        Self {
            avatar: read_avatar(root, folder),
            clips: clips.collect(),
        }
    }

    /// Set a new clip as the one of its name was.
    fn give(&self, path: &Path) -> Result<()> {
        if self.clips.is_empty() {
            return Ok(());
        }
        let mut clip = ModelClip::load(path)?;
        let Some(before) = self.clips.get(&clip.name) else {
            return Ok(());
        };
        let as_new = clip.clone();
        clip.looping = clip.looping.or(before.looping);
        if clip.events.is_empty() {
            clip.events.clone_from(&before.events);
            clip.events.retain(|event| event.time <= clip.duration);
        }
        if clip == as_new {
            return Ok(());
        }
        std::fs::write(path, clip.to_json()?).map_err(|error| Error(error.to_string()))
    }
}

/// What an import had made before the next one.
struct Old {
    prefab: Option<axiom_project::Prefab>,
    /// The looks of the materials the scene shows, by manifest.
    looks: Vec<(String, axiom_assets::MaterialSettings)>,
}

impl Old {
    fn read(session: &ProjectSession, prefab: &str, folder: &str) -> Self {
        let inside = format!("{folder}/");
        let shown = session.project().visual.materials.keys();
        let looks = shown.filter(|path| path.starts_with(&inside));
        let looks = looks.filter_map(|path| {
            let look = super::prefabs::own_look(session.root(), path).ok()?;
            Some((path.clone(), look))
        });
        Self {
            prefab: axiom_project::Prefab::load(session.root(), prefab).ok(),
            looks: looks.collect(),
        }
    }
}

/// Show objects placed before as the model is now. A copy with changes of
/// its own keeps its parts; only their meshes are new.
fn renew_placed(session: &mut ProjectSession, path: &str, old: Old) -> Result<()> {
    let mut candidate = session.project().clone();
    let mut changed = false;
    for (path, before) in old.looks {
        let Some(shown) = candidate.visual.materials.get_mut(&path) else {
            continue;
        };
        // One the author changed in the scene stays.
        if let (true, Ok(now)) = (
            *shown == before,
            super::prefabs::own_look(session.root(), &path),
        ) {
            changed |= now != before;
            *shown = now;
        }
    }
    let new = axiom_project::Prefab::load(session.root(), path)?;
    let mut own = 0;
    if let Some(old) = &old.prefab {
        let placed = session.project().prefabs.iter();
        let placed: Vec<u32> = placed
            .filter(|(_, linked)| linked.as_str() == path)
            .map(|(root, _)| *root)
            .collect();
        for root in placed {
            if !session.project().prefab_modified(root, &new)? {
                continue;
            }
            if session.project().prefab_modified(root, old)? {
                own += 1;
            } else {
                candidate = candidate.stage_revert_instance(root, &new)?;
                changed = true;
            }
        }
    }
    if own > 0 {
        let text = format!("{path}: placed copies with changes of their own: {own}; they keep their parts and places, and have the new meshes. Revert them in the Inspector to get the model as it is now");
        session.log(
            crate::shell::LogLevel::Warning,
            "import",
            text,
            Some(path.to_owned()),
            None,
        );
    }
    if !changed {
        session.show_again();
        return Ok(());
    }
    candidate.validate_assets(session.root())?;
    session.commit_prefab(candidate, true)
}

/// What the author chose for the import of a model, in a file beside it, so
/// that a reimport and other computers have it too.
#[derive(Debug, Default, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ImportFile {
    settings: ImportOptions,
    /// What the prefab was made with.
    applied: ImportOptions,
}

/// `Models/Duck.glb` → `Models/Duck.glb.aimport`.
pub(crate) fn settings_path(model: &str) -> String {
    format!("{model}.aimport")
}

impl ImportFile {
    fn load(root: &Path, model: &str) -> Result<Self> {
        let path = settings_path(model);
        let bytes = match std::fs::read(root.join(&path)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(Error(format!("{path}: {error}"))),
        };
        let told = |error: String| Error(format!("the import settings {path}: {error}"));
        let file: Self = serde_json::from_slice(&bytes).map_err(|error| told(error.to_string()))?;
        file.settings.validate().map_err(|error| told(error.0))?;
        Ok(file)
    }

    /// Models imported as they are need no file.
    fn save(&self, root: &Path, model: &str) -> Result<()> {
        let path = root.join(settings_path(model));
        if *self == Self::default() && !path.exists() {
            return Ok(());
        }
        let text = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        let half = root.join(format!("{}.tmp", settings_path(model)));
        std::fs::write(&half, text)
            .and_then(|()| std::fs::rename(&half, &path))
            .map_err(|error| Error(format!("{}: {error}", path.display())))
    }
}

/// The import settings of a model for the inspector; `pending`: it has to be
/// imported again for them.
pub fn settings_context(root: &Path, model: &str) -> Value {
    match ImportFile::load(root, model) {
        Ok(file) => json!({"settings": file.settings, "pending": file.settings != file.applied}),
        Err(error) => json!({"settings": ImportOptions::default(), "error": error.0}),
    }
}

/// Keep import settings for a model. They are used by its next import.
pub fn set_settings(session: &ProjectSession, model: &str, settings: ImportOptions) -> Result<()> {
    let root = session.root();
    check_model(root, model)?;
    crate::authoring::files::resolve(root, model, false)?;
    settings.validate()?;
    let applied = ImportFile::load(root, model).unwrap_or_default().applied;
    ImportFile { settings, applied }.save(root, model)
}

/// The prefab an import of `path` writes (or wrote): `Models/Duck.glb` →
/// `Models/Duck.aprefab`.
pub fn prefab_path(path: &str) -> Option<String> {
    let (stem, _) = path.rsplit_once('.')?;
    Some(format!("{stem}.aprefab"))
}

/// Convert `path` (a .gltf, .glb, .fbx or .obj under the asset root). Returns
/// `{prefab, folder, nodes, meshes, triangles, warnings}`.
pub fn import(session: &mut ProjectSession, path: &str) -> Result<Value> {
    import_keeping(session, path, Kept::default())
}

/// [`import`], with what was corrected in the avatar of a former one.
fn import_keeping(session: &mut ProjectSession, path: &str, before: Kept) -> Result<Value> {
    let root = session.root().to_path_buf();
    let imported = convert(&root, path, before);
    session.files_changed();
    Ok(imported?.tell(session))
}

/// A model that was converted, with what there is to say about it.
pub(crate) struct Imported {
    pub path: String,
    pub prefab: String,
    pub report: Value,
    pub warnings: Vec<String>,
}

impl Imported {
    /// What the import left out goes to the Console.
    pub fn tell(self, session: &mut ProjectSession) -> Value {
        for warning in self.warnings {
            session.log(
                crate::shell::LogLevel::Warning,
                "import",
                warning,
                Some(self.path.clone()),
                None,
            );
        }
        self.report
    }
}

/// Convert a model of the asset root and write its folder and prefab. It
/// needs no session, so that large ones are converted off the frame.
pub(crate) fn convert(root: &Path, path: &str, before: Kept) -> Result<Imported> {
    check_model(root, path)?;
    let source = crate::authoring::files::resolve(root, path, false)?;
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
    let mut settings = ImportFile::load(root, path)?;
    let lower = path.to_ascii_lowercase();
    let mut package = if lower.ends_with(".fbx") || lower.ends_with(".obj") {
        axiom_assets::fbx_import::convert(&source)?
    } else {
        axiom_assets::gltf_import::convert(&source)?
    };
    settings.settings.apply(&mut package)?;
    package.write_new(&root.join(&folder))?;
    settings.applied = settings.settings;
    let result = finish(root, &folder, &prefab, path, &before, &settings)
        .and_then(|counts| settings.save(root, path).map(|()| counts));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(root.join(&folder));
        let _ = std::fs::remove_file(root.join(&prefab));
    }
    let (nodes, meshes) = result?;
    let left_out = package.report.warnings.iter();
    let left_out = left_out.map(|warning| format!("{path}: {warning}"));
    Ok(Imported {
        path: path.to_owned(),
        warnings: left_out
            .chain(heavy_skin(path, package.report.skinned_vertices))
            .collect(),
        report: json!({
            "prefab": prefab,
            "folder": folder,
            "nodes": nodes,
            "meshes": meshes,
            "triangles": package.report.triangles,
            "skins": package.report.skins,
            "skinned_vertices": package.report.skinned_vertices,
            "animations": package.report.animations,
            "warnings": package.report.warnings,
        }),
        prefab,
    })
}

/// Vertices above which a character is meant for close-ups, not for crowds.
const HEAVY_SKIN: usize = 20_000;

/// Advice for a model with too many vertices for a crowd.
fn heavy_skin(path: &str, vertices: usize) -> Option<String> {
    (vertices > HEAVY_SKIN).then(|| {
        format!(
            "{path}: тяжёлая модель с костями, вершин: {vertices}. Каждый такой персонаж рисуется и в кадре, и в тенях, поэтому толпа замедлит игру. Упростите модель до {HEAVY_SKIN} вершин или меньше и переимпортируйте."
        )
    })
}

/// Point the package at its folder and save the prefab.
fn finish(
    root: &Path,
    folder: &str,
    prefab: &str,
    source: &str,
    before: &Kept,
    settings: &ImportFile,
) -> Result<(usize, usize)> {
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
            before.give(&entry.path())?;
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
        for file in [&mut manifest.skin, &mut manifest.shapes]
            .into_iter()
            .flatten()
        {
            *file = prefixed(file);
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
    let mut avatar = None;
    let bones: Vec<_> = nodes
        .iter()
        .filter(|node| node.id != wrapper)
        .map(|node| Bone {
            id: node.id,
            parent: node.parent.filter(|parent| *parent != wrapper),
            name: &node.name,
            transform: &node.transform,
            asset: node.asset.as_deref(),
        })
        .collect();
    if let Some(mut made) = avatar_of(root, &bones, !clips.is_empty())? {
        if let Some(before) = &before.avatar {
            made.keep(before);
        }
        let file = prefixed(AVATAR_FILE);
        std::fs::write(root.join(&file), made.to_json()?)
            .map_err(|error| Error(error.to_string()))?;
        avatar = Some(file);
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
    if !clips.is_empty() {
        let settings = axiom_project::AnimatorSettings {
            clips: clips.into_iter().map(|(_, path)| path).collect(),
            avatar,
            ..Default::default()
        };
        project = project.stage_animator(wrapper, Some(settings))?;
    }
    if settings.settings.mesh_collider {
        let bodies = mesh_colliders(root, &scene)?;
        project.rules = Some(axiom_game::Rules::physics_only(bodies));
    }
    project.validate_assets(root)?;
    project.export_prefab(wrapper)?.save(root, prefab)?;
    Ok((count, meshes))
}

/// A Mesh Collider for every object of a model whose mesh has no bones: those
/// move, and the triangles of a collider do not.
fn mesh_colliders(root: &Path, scene: &Scene) -> Result<Vec<axiom_game::BodySpec>> {
    let mut store = axiom_assets::AssetStore::default();
    let mut bodies = Vec::new();
    for (node, world) in scene.iter() {
        let Some(path) = &node.asset else { continue };
        let loaded = store.load(root, Path::new(path))?;
        let asset = store.get(loaded)?;
        if asset.material.skin.is_some() {
            continue;
        }
        let places = asset.mesh.vertices.iter().map(|vertex| {
            let place = glam::Vec3::from_array(vertex.position);
            world.transform_vector3(place)
        });
        let (low, high) = places.fold(
            (glam::Vec3::INFINITY, glam::Vec3::NEG_INFINITY),
            |(low, high), place| (low.min(place), high.max(place)),
        );
        let half = ((high - low) * 0.5).clamp(glam::Vec3::splat(0.005), glam::Vec3::splat(500.0));
        let mut body = axiom_game::BodySpec {
            node: node.id,
            half_extents: half.to_array(),
            shape: axiom_game::ColliderShape::Mesh,
            collision: Default::default(),
            dynamic: false,
            physics: axiom_game::BodyPhysics::fresh(),
            collider: Default::default(),
        };
        body.collider.center = ((low + high) * 0.5).to_array();
        bodies.push(body);
    }
    Ok(bodies)
}

/// An object of a model.
struct Bone<'a> {
    id: u32,
    parent: Option<u32>,
    name: &'a str,
    transform: &'a Transform,
    asset: Option<&'a str>,
}

/// The avatar of a model's objects, parents first; None when no bones hold
/// a mesh of it and it is not `animated` either.
fn avatar_of(root: &Path, objects: &[Bone<'_>], animated: bool) -> Result<Option<Avatar>> {
    if objects.len() > axiom_animation::model::MAX_RIG_NODES {
        return Ok(None);
    }
    let mut places: BTreeMap<u32, usize> = BTreeMap::new();
    let mut nodes: Vec<RestBone> = Vec::new();
    let mut skins = Vec::new();
    for object in objects {
        let parent = object
            .parent
            .and_then(|parent| places.get(&parent).copied());
        let (scale, rotation, translation) =
            object.transform.matrix()?.to_scale_rotation_translation();
        places.insert(object.id, nodes.len());
        if let Some(asset) = object.asset.filter(|asset| asset.ends_with(".json")) {
            let bytes =
                std::fs::read(root.join(asset)).map_err(|error| Error(error.to_string()))?;
            let manifest: Manifest =
                serde_json::from_slice(&bytes).map_err(|error| Error(error.to_string()))?;
            if let Some(skin) = manifest.skin {
                skins.push((nodes.len(), ModelSkin::load(&root.join(skin))?));
            }
        }
        nodes.push(RestBone {
            path: match parent {
                Some(parent) => format!("{}/{}", nodes[parent].path, object.name),
                None => object.name.to_owned(),
            },
            parent,
            translation: translation.to_array(),
            rotation: rotation.to_array(),
            scale: scale.to_array(),
        });
    }
    if skins.is_empty() && !animated {
        return Ok(None);
    }
    let skins: Vec<_> = skins.iter().map(|(node, skin)| (*node, skin)).collect();
    Ok(Some(Avatar::of_model(nodes, &skins)))
}

fn read_avatar(root: &Path, folder: &str) -> Option<Avatar> {
    Avatar::load(&root.join(folder).join(AVATAR_FILE)).ok()
}

/// The avatar of a resource: an `.aavatar` file is its own, a model has one
/// in its folder (which may not be there yet).
pub fn avatar_path(path: &str) -> Option<String> {
    if path.ends_with(".aavatar") {
        return Some(path.to_owned());
    }
    let prefab = prefab_path(path).filter(|_| is_model(path))?;
    let folder = prefab.trim_end_matches(".aprefab");
    Some(format!("{folder}/{AVATAR_FILE}"))
}

/// What the inspector shows of an avatar.
pub fn avatar_context(session: &ProjectSession, path: &str) -> Value {
    let Some(file) = avatar_path(path).filter(|file| session.root().join(file).is_file()) else {
        return Value::Null;
    };
    let avatar = match Avatar::load(&session.root().join(&file)) {
        Ok(avatar) => avatar,
        Err(error) => return json!({"path": file, "error": error.0}),
    };
    let parts: Vec<Value> = Avatar::parts()
        .map(|part| {
            json!({
                "part": part,
                "bone": avatar.parts.get(&part),
                "required": Avatar::required(&part),
            })
        })
        .collect();
    let bones: Vec<&String> = avatar.skeleton.iter().map(|bone| &bone.path).collect();
    json!({
        "path": file,
        "kind": avatar.kind,
        "parts": parts,
        "missing": avatar.missing(),
        "bones": bones,
    })
}

/// A change of an avatar.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AvatarEdit {
    /// The model file, or the `.aavatar` itself.
    pub path: String,
    #[serde(default)]
    pub kind: Option<AvatarKind>,
    /// Another bone for a part of the body; no `bone`: it has none.
    #[serde(default)]
    pub part: Option<String>,
    #[serde(default)]
    pub bone: Option<String>,
    /// Find the parts anew by the names; for a model imported before there
    /// were avatars also make the file.
    #[serde(default)]
    pub detect: bool,
}

pub fn edit_avatar(session: &mut ProjectSession, edit: &AvatarEdit) -> Result<Value> {
    let root = session.root().to_path_buf();
    crate::authoring::files::resolve(&root, &edit.path, false)?;
    let path = avatar_path(&edit.path)
        .ok_or_else(|| Error(format!("{} is not a model or an avatar", edit.path)))?;
    let file = root.join(&path);
    let mut avatar = if file.is_file() {
        Avatar::load(&file)?
    } else if edit.detect {
        let prefab = prefab_path(&edit.path).unwrap_or_default();
        let prefab = axiom_project::Prefab::load(&root, &prefab)?;
        let objects = prefab.clip.objects.iter();
        // The first is the model itself.
        let top = prefab.clip.objects.first().map(|object| object.key);
        let bones: Vec<_> = objects
            .skip(1)
            .map(|object| Bone {
                id: object.key,
                parent: object.parent.filter(|parent| Some(*parent) != top),
                name: &object.name,
                transform: &object.transform,
                asset: object.asset.as_deref(),
            })
            .collect();
        avatar_of(&root, &bones, true)?
            .ok_or_else(|| Error(format!("{} has too many objects for an avatar", edit.path)))?
    } else {
        return Err(Error(format!(
            "{} has no avatar yet: make one with detect",
            edit.path
        )));
    };
    if edit.detect {
        avatar.detect();
    }
    if let Some(kind) = edit.kind {
        avatar.kind = kind;
    }
    if let Some(part) = &edit.part {
        avatar.set_part(part, edit.bone.as_deref())?;
    }
    let bytes = avatar.to_json()?;
    let temporary = file.with_extension(format!("aavatar.{}.tmp", std::process::id()));
    let written = std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, &file))
        .map_err(|error| Error(error.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written?;
    session.files_changed();
    session.script_source_changed()?;
    Ok(avatar_context(session, &path))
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

    /// An OBJ is a model; the meshes an import wrote are not, though they
    /// have the same extension, and one of that name elsewhere is.
    #[test]
    fn an_obj_is_a_model_but_not_the_meshes_of_an_import() {
        use crate::authoring::files::kind_in;
        let root = std::env::temp_dir().join(format!("axiom-obj-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let root = root.canonicalize().unwrap();
        let obj = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        std::fs::write(root.join("Models/tri.obj"), obj).unwrap();
        std::fs::write(root.join("Models/mesh-7.obj"), obj).unwrap();
        std::fs::write(root.join("Models/old.dae"), "").unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        import(&mut session, "Models/tri.obj").unwrap();
        let id =
            crate::authoring::prefabs::instantiate(&mut session, "Models/tri.aprefab", None, None);
        assert!(id.is_ok(), "{id:?}");
        let part = "Models/tri/mesh-0.obj";
        assert!(root.join(part).is_file());
        assert_eq!(kind_in(&root, part, false), "data");
        assert_eq!(kind_in(&root, "Models/tri.obj", false), "model");
        assert_eq!(kind_in(&root, "Models/mesh-7.obj", false), "model");
        assert_eq!(kind_in(&root, "Terrains/a/terrain-3.obj", false), "data");
        let error = import(&mut session, part).unwrap_err();
        assert!(error.0.contains("a part of an imported model"), "{error}");
        assert!(import(&mut session, "Models/old.dae").is_err());
        let told = crate::authoring::assets::context(&session, "Models/old.dae").unwrap();
        assert_eq!(told["unsupported"], true);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Placed copies get the places of the parts of the new model; one with
    /// changes of its own keeps them, and the Console tells.
    #[test]
    fn placed_copies_follow_a_model_imported_again() {
        let root = std::env::temp_dir().join(format!("axiom-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let root = root.canonicalize().unwrap();
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let model = "Models/demo.gltf";
        std::fs::copy(samples.join("gltf/demo.gltf"), root.join(model)).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        import(&mut session, model).unwrap();
        let place = |session: &mut ProjectSession| {
            let path = "Models/demo.aprefab";
            crate::authoring::prefabs::instantiate(session, path, None, None).unwrap()
        };
        let [plain, own] = [place(&mut session), place(&mut session)];
        // The first part below the root that is moved from its parent.
        let part = |session: &ProjectSession, root: u32| {
            let nodes = &session.project().scene.nodes;
            let mut line = std::collections::BTreeSet::from([root]);
            let below = nodes.iter().filter(|node| {
                let own = node.parent.is_some_and(|parent| line.contains(&parent));
                own && line.insert(node.id)
            });
            let mut below = below.collect::<Vec<_>>().into_iter();
            let moved = |node: &&axiom_scene::Node| node.transform.translation != [0.0; 3];
            below.find(moved).cloned().unwrap()
        };
        let before = part(&session, plain);
        let mut changed = part(&session, own);
        changed.transform.translation[1] += 5.0;
        session
            .edit_node(changed.id, changed.name.clone(), changed.transform)
            .unwrap();
        let wanted = ImportOptions {
            scale: 2.0,
            ..Default::default()
        };
        set_settings(&session, model, wanted).unwrap();
        reimport(&mut session, model).unwrap();
        let after = part(&session, plain).transform.translation;
        for (now, was) in after.iter().zip(before.transform.translation) {
            assert!((now - was * 2.0).abs() < 1e-4, "{after:?}");
        }
        assert_eq!(part(&session, own).transform, changed.transform);
        let told = session
            .console()
            .filter(|entry| entry.text.contains("changes of their own: 1"));
        assert_eq!(told.count(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Settings stay beside the model, are used by each import, and move and
    /// go with it.
    #[test]
    fn import_settings_are_kept_and_used() {
        use crate::authoring::files;
        let root = std::env::temp_dir().join(format!("axiom-aimport-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let root = root.canonicalize().unwrap();
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let model = "Models/wave.fbx";
        std::fs::copy(samples.join("fbx/wave.fbx"), root.join(model)).unwrap();
        let obj = "v 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n";
        std::fs::write(root.join("Models/tri.obj"), obj).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        import(&mut session, model).unwrap();
        let beside = |path: &str| root.join(settings_path(path));
        assert!(!beside(model).exists(), "the usual import needs no file");
        let wanted = ImportOptions {
            animations: false,
            ..Default::default()
        };
        set_settings(&session, model, wanted).unwrap();
        assert_eq!(settings_context(&root, model)["pending"], true);
        assert!(root.join("Models/wave/anim-0.aanim").exists());
        reimport(&mut session, model).unwrap();
        assert!(!root.join("Models/wave/anim-0.aanim").exists());
        let context = settings_context(&root, model);
        assert_eq!(context["pending"], false);
        assert_eq!(context["settings"]["animations"], false);
        // A size and colliders: what the prefab gets.
        let wanted = ImportOptions {
            scale: 3.0,
            mesh_collider: true,
            ..Default::default()
        };
        set_settings(&session, "Models/tri.obj", wanted).unwrap();
        import(&mut session, "Models/tri.obj").unwrap();
        let prefab = axiom_project::Prefab::load(&root, "Models/tri.aprefab").unwrap();
        let colliders = prefab
            .clip
            .objects
            .iter()
            .filter_map(|object| object.collider.as_ref());
        let shapes: Vec<_> = colliders
            .map(|body| (body.shape, body.half_extents))
            .collect();
        assert_eq!(
            shapes,
            [(axiom_game::ColliderShape::Mesh, [1.5, 3.0, 0.005])]
        );
        crate::authoring::prefabs::instantiate(&mut session, "Models/tri.aprefab", None, None)
            .unwrap();
        // Skinned meshes get none.
        set_settings(&session, model, wanted).unwrap();
        reimport(&mut session, model).unwrap();
        let prefab = axiom_project::Prefab::load(&root, "Models/wave.aprefab").unwrap();
        assert!(prefab
            .clip
            .objects
            .iter()
            .all(|object| object.collider.is_none()));
        // The Mesh Filter offers the mesh by the model and the object.
        let id = session.project().scene.nodes[1].id;
        let context = crate::project_commands::mesh_component(&session, id, "mesh_filter");
        let meshes = context.unwrap()["meshes"].as_array().unwrap().clone();
        let own = meshes
            .iter()
            .find(|mesh| mesh["path"] == "Models/tri/material-0.json")
            .unwrap();
        let label = own["label"].as_str().unwrap();
        assert!(
            label.starts_with("tri / ") && !label.contains("material"),
            "{label}"
        );
        // It is renamed and deleted with its model.
        files::rename(&mut session, model, "hi.fbx").unwrap();
        assert!(!beside(model).exists() && beside("Models/hi.fbx").is_file());
        let gone = files::prepare_delete(&session, "Models/hi.fbx").unwrap();
        files::commit_delete(&mut session, &gone).unwrap();
        assert!(!beside("Models/hi.fbx").exists());
        // What cannot be used is told, and changes nothing.
        let wrong = ImportOptions {
            scale: 0.0,
            ..wanted
        };
        assert!(set_settings(&session, "Models/tri.obj", wrong).is_err());
        assert!(set_settings(&session, "Models/none.obj", wanted).is_err());
        std::fs::write(beside("Models/tri.obj"), "{oops").unwrap();
        let error = reimport(&mut session, "Models/tri.obj").unwrap_err();
        assert!(error.0.contains("tri.obj.aimport"), "{error}");
        assert!(root.join("Models/tri.aprefab").is_file());
        assert!(settings_context(&root, "Models/tri.obj")["error"].is_string());
        std::fs::remove_dir_all(&root).unwrap();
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
    fn avatars_are_made_corrected_kept_and_shared() {
        let root = std::env::temp_dir().join(format!("axiom-avatars-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/skin.gltf");
        for name in ["a.gltf", "b.gltf"] {
            std::fs::copy(&source, root.join("Models").join(name)).unwrap();
        }
        std::fs::write(root.join("notes.txt"), "").unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        import(&mut session, "Models/a.gltf").unwrap();
        import(&mut session, "Models/b.gltf").unwrap();
        let file = "Models/a/avatar.aavatar";
        let shown = avatar_context(&session, "Models/a.gltf");
        assert_eq!(
            (&shown["path"], &shown["kind"]),
            (&json!(file), &json!("generic"))
        );
        let bones = shown["bones"].as_array().unwrap().clone();
        assert!(bones.contains(&json!("Root/Joint")), "{bones:?}");
        assert!(shown["missing"]
            .as_array()
            .unwrap()
            .contains(&json!("hips")));
        let edit = |path: &str| AvatarEdit {
            path: path.into(),
            ..Default::default()
        };
        // By hand, on the model or on the file itself.
        let hips = AvatarEdit {
            kind: Some(AvatarKind::Humanoid),
            part: Some("hips".into()),
            bone: Some("Root/Joint".into()),
            ..edit("Models/a.gltf")
        };
        let before = session.revision();
        let shown = edit_avatar(&mut session, &hips).unwrap();
        assert_eq!(
            shown["parts"][0],
            json!({"part": "hips", "bone": "Root/Joint", "required": true})
        );
        assert!(session.revision() > before, "reports are made anew");
        assert_eq!(avatar_context(&session, file), shown);
        for (path, part, bone) in [
            (file, "tail", "Root"),
            (file, "hips", "Root/Nobody"),
            ("notes.txt", "hips", "Root"),
            ("Models/none.gltf", "hips", "Root"),
        ] {
            let bad = AvatarEdit {
                part: Some(part.into()),
                bone: Some(bone.into()),
                ..edit(path)
            };
            assert!(edit_avatar(&mut session, &bad).is_err(), "{path} {part}");
        }
        // Another import keeps it, and what was set for a clip; finding anew
        // does not.
        let clip_file = root.join("Models/a/anim-0.aanim");
        let mut clip = ModelClip::load(&clip_file).unwrap();
        (clip.looping, clip.duration) = (Some(false), 60.0);
        for (time, name) in [(0.1, "step"), (50.0, "late")] {
            clip.events.push(axiom_animation::model::ClipEvent {
                time,
                name: name.into(),
                value: None,
            });
        }
        std::fs::write(&clip_file, clip.to_json().unwrap()).unwrap();
        reimport(&mut session, "Models/a.gltf").unwrap();
        let clip = ModelClip::load(&clip_file).unwrap();
        assert!(clip.looping == Some(false) && clip.duration < 60.0);
        assert!(clip.events.len() == 1 && clip.events[0].name == "step");
        assert_eq!(avatar_context(&session, file), shown);
        let detect = AvatarEdit {
            detect: true,
            ..edit(file)
        };
        let shown = edit_avatar(&mut session, &detect).unwrap();
        assert!(shown["parts"][0]["bone"].is_null());
        // A model imported before there were avatars gets one.
        std::fs::remove_file(root.join("Models/b/avatar.aavatar")).unwrap();
        assert!(avatar_context(&session, "Models/b.gltf").is_null());
        assert!(edit_avatar(&mut session, &edit("Models/b.gltf")).is_err());
        let detect = AvatarEdit {
            detect: true,
            ..edit("Models/b.gltf")
        };
        let made = edit_avatar(&mut session, &detect).unwrap();
        let sorted = |bones: &Value| {
            let mut bones: Vec<String> = serde_json::from_value(bones.clone()).unwrap();
            bones.sort();
            bones
        };
        assert_eq!(sorted(&made["bones"]), sorted(&json!(bones)));
        // The avatar of one model on the other, then one that is gone.
        let prefab = prefab_for(&mut session, "Models/b.gltf").unwrap();
        let id = crate::authoring::prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let mut settings = session.project().animators.components[&id].clone();
        assert_eq!(settings.avatar.as_deref(), Some("Models/b/avatar.aavatar"));
        settings.avatar = Some(file.into());
        session.set_animator(id, Some(settings.clone())).unwrap();
        session.project().start_game(&root).unwrap();
        settings.avatar = Some("Models/none.aavatar".into());
        assert!(session
            .project()
            .stage_animator(id, Some(settings))
            .unwrap()
            .validate_assets(&root)
            .is_err());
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
