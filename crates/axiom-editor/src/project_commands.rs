//! Command API of the authoring project (`project_session.*`). The same
//! operations the native tools perform, discoverable by agents and usable by
//! sandboxed tool plugins. Adding and deleting objects only *request* the
//! action: the editor shows its usual catalog or confirmation dialog, so no
//! command can silently delete user content.
use crate::shell::{Keep, PrefabRequest, ProjectSession};
use axiom_assets::surfaces::SurfaceMaterial;
use axiom_core::{Error, PluginContext, Result, Services};
use axiom_game::BodySpec;
use axiom_plugin_sdk::ui::TreeRow;
use axiom_project::{CameraSettings, Repeatable};
use axiom_scene::Transform;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

fn session(services: &Services) -> Result<&ProjectSession> {
    services
        .get::<ProjectSession>()
        .ok_or_else(|| Error("project session unavailable".into()))
}

fn session_mut(services: &mut Services) -> Result<&mut ProjectSession> {
    services
        .get_mut::<ProjectSession>()
        .ok_or_else(|| Error("project session unavailable".into()))
}

fn parse<T: for<'de> Deserialize<'de>>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(format!("invalid input: {error}")))
}

/// Snapshot used by hierarchy tools: document order, parents, selection and
/// the revision guards for edits.
pub fn nodes(session: &ProjectSession) -> Value {
    let project = session.project();
    let nodes: Vec<Value> = project
        .objects()
        .map(|node| {
            json!({
                "id": node.id,
                "name": node.name,
                "parent": node.parent.filter(|parent| !project.scaffold.contains(parent)),
                "camera": project.cameras.components.contains_key(&node.id),
                "light": project.lights.components.get(&node.id).map(|light| light.kind),
                "audio": project.audio.components.contains_key(&node.id),
                "particles": project.particles.components.contains_key(&node.id),
                "animator": project.animators.components.contains_key(&node.id),
                "prefab": project.prefabs.get(&node.id),
                "inactive": project.inactive.contains(&node.id),
                "asset": node.asset,
            })
        })
        .collect();
    json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "selected": session.selected(),
        "selection": session.selection(),
        "scene": scene_name(session),
        "dirty": session.is_dirty(),
        "prefab": session.prefab_state(),
        "nodes": nodes,
    })
}

/// The scene's name: its file without extensions, or Untitled.
fn scene_name(session: &ProjectSession) -> String {
    if let Some(open) = session.prefab_state().filter(|_| session.in_prefab()) {
        return open.name;
    }
    session
        .path()
        .and_then(|path| path.file_name())
        .map(|name| {
            let name = name.to_string_lossy();
            let name = name.strip_suffix(".ascene").unwrap_or(&name);
            name.strip_suffix(".axiom.json").unwrap_or(name).to_owned()
        })
        .unwrap_or_else(|| "Без имени".into())
}

/// The rows of the Hierarchy: children under their parents in document
/// order, or, with a filter, the objects whose names contain it.
pub(crate) fn scene_rows(
    project: &axiom_project::Project,
    collapsed: &[u32],
    filter: &str,
) -> Vec<TreeRow> {
    let mut places: HashMap<u32, usize> = HashMap::new();
    let nodes: Vec<_> = project.objects().collect();
    places.extend(nodes.iter().enumerate().map(|(at, node)| (node.id, at)));
    let parent = |at: usize| nodes[at].parent.and_then(|id| places.get(&id).copied());
    let row = |at: usize, depth: u32, dim: bool, blue: bool| {
        let node = nodes[at];
        let id = node.id;
        let icon = if project.prefabs.contains_key(&id) {
            "prefab"
        } else if let Some(light) = project.lights.components.get(&id) {
            match light.kind {
                axiom_project::LightKind::Directional => "directional_light",
                axiom_project::LightKind::Point => "point_light",
                axiom_project::LightKind::Spot => "spot_light",
            }
        } else if project.cameras.components.contains_key(&id) {
            "camera"
        } else if node.asset.is_some() {
            "object"
        } else if project.audio.components.contains_key(&id) {
            "speaker"
        } else if project.particles.components.contains_key(&id) {
            "particles"
        } else if project.animators.components.contains_key(&id) {
            "animator"
        } else {
            "object"
        };
        let row = TreeRow::new(id.to_string(), node.name.clone(), depth).icon(icon);
        let row = row.dim(dim);
        if blue {
            row.accent()
        } else {
            row
        }
    };
    let off = |at: usize| project.inactive.contains(&nodes[at].id);
    let prefab = |at: usize| project.prefabs.contains_key(&nodes[at].id);
    let query = filter.trim().to_lowercase();
    if !query.is_empty() {
        // Whether something is so for the object or one above it.
        let above = |at: usize, is: &dyn Fn(usize) -> bool| {
            let mut current = Some(at);
            for _ in 0..=nodes.len() {
                match current {
                    Some(at) if is(at) => return true,
                    Some(at) => current = parent(at),
                    None => return false,
                }
            }
            false
        };
        return (0..nodes.len())
            .filter(|&at| nodes[at].name.to_lowercase().contains(&query))
            .map(|at| row(at, 0, above(at, &off), above(at, &prefab)))
            .collect();
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    let mut stack: Vec<(usize, u32, bool, bool)> = Vec::new();
    for at in 0..nodes.len() {
        match parent(at) {
            Some(parent) => children[parent].push(at),
            None => stack.push((at, 0, false, false)),
        }
    }
    stack.reverse();
    let collapsed: HashSet<u32> = collapsed.iter().copied().collect();
    let mut rows = Vec::with_capacity(nodes.len());
    while let Some((at, depth, dim, blue)) = stack.pop() {
        let (dim, blue) = (dim || off(at), blue || prefab(at));
        let mut row = row(at, depth, dim, blue);
        let kids = &children[at];
        let expanded = !collapsed.contains(&nodes[at].id);
        if !kids.is_empty() {
            row = row.expandable(expanded);
        }
        rows.push(row);
        if expanded {
            stack.extend(kids.iter().rev().map(|&kid| (kid, depth + 1, dim, blue)));
        }
    }
    rows
}

/// The object and, when it is part of a multi-selection, every selected
/// object: section edits apply to all of them.
fn selection_of(session: &ProjectSession, id: u32) -> Vec<u32> {
    if session.selection().len() > 1 && session.selection().contains(&id) {
        session.selection().to_vec()
    } else {
        vec![id]
    }
}

/// The project's scripts for Add Component › Scripts: path, how many
/// objects use each, whether it is starred and its place among the last
/// ones added (at most 500).
fn script_files(session: &ProjectSession) -> Vec<Value> {
    let project = session.project();
    let mut users: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, path) in project.script_paths() {
        *users.entry(path).or_default() += 1;
    }
    // Read the cached listing without copying it (this runs every frame
    // the Inspector is drawn).
    let mut listing = session.file_listing();
    if listing
        .as_ref()
        .is_none_or(|listing| listing.scanned.elapsed() > LISTING_TTL)
    {
        *listing = Some(scan(session.root()));
    }
    let menu = session.script_menu();
    let (recent, favorites) = (menu.recent(session.root()), menu.favorites(session.root()));
    listing
        .as_ref()
        .map(|listing| {
            listing
                .entries
                .iter()
                .filter(|entry| entry["dir"] != true)
                .filter_map(|entry| entry["path"].as_str())
                .filter(|path| path.ends_with(".rhai"))
                .take(500)
                .map(|path| {
                    json!({
                        "path": path,
                        "users": users.get(path).copied().unwrap_or(0),
                        "favorite": favorites.iter().any(|known| known == path),
                        "recent": recent.iter().position(|known| known == path),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Everything the Inspector and its sections show for one object.
pub fn object(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    let node = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| Error(format!("no object {id}")))?;
    let material = project.surfaces.assignments.get(&id);
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "name": node.name,
        "active": !project.inactive.contains(&id),
        "tag": project.tags.get(&id),
        "parent": node.parent,
        "asset": node.asset,
        "transform": session.shown_transform(id).unwrap_or(node.transform),
        "camera": project.cameras.components.get(&id).map(|settings| json!({
            "settings": settings,
            "main": project.cameras.main == Some(id),
        })),
        "light": project.lights.components.get(&id).map(|settings| {
            // A second sun or a local light past the limit is not drawn.
            let ignored = project
                .resolved_lights()
                .is_ok_and(|lights| lights.ignored.contains(&id));
            json!({ "settings": settings, "ignored": ignored })
        }),
        "audio": project.audio.components.get(&id),
        "particles": project.particles.components.get(&id),
        "animator": project.animators.components.get(&id),
        "collider": project.collider(id),
        "collider_without_mesh": project.has_bare_collider(id),
        // Further components of kinds the object has several of: commands
        // take their ids like the object's.
        "components": project
            .extras_of(id)
            .map(|node| json!({"id": node, "component": project.extras[&node].component}))
            .collect::<Vec<_>>(),
        "component_of": project.extras.get(&id).map(|extra| extra.owner),
        "script": project.scripts_of(id).first().map(|script| &script.path),
        "script_count": project.scripts_of(id).len(),
        "script_files": script_files(session),
        "script_sort": session.script_menu().sort(session.root()),
        "script_add_blocked": crate::authoring::scripts::add_reason(session, id),
        "material": material.map(|name| json!({
            "name": name,
            "definition": project.surfaces.materials.get(name),
        })),
        "materials": crate::authoring::material_choices(session),
        "collider_add_blocked": crate::authoring::colliders::add_reason(session, id),
        "rigidbody_add_blocked": crate::authoring::colliders::rigidbody_reason(session, id),
        // Every selected object when this one is part of a multi-selection:
        // section edits apply to all of them.
        "selection": selection_of(session, id),
    }))
}

/// What a script declares, cached by source (the section asks every
/// frame): its fields, order and functions, or why it does not load.
fn script_info_cached(
    source: &str,
) -> std::result::Result<axiom_game::script_fields::ScriptInfo, String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    type Cache = std::collections::BTreeMap<
        u64,
        std::result::Result<axiom_game::script_fields::ScriptInfo, String>,
    >;
    static CACHE: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    let key = hasher.finish();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = cache.get_or_insert_with(Default::default);
    if let Some(found) = cache.get(&key) {
        return found.clone();
    }
    let info = axiom_game::behaviors::script_info(source).map_err(|error| error.0);
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(key, info.clone());
    info
}

/// Script section context: the object's script components in order, each
/// with its source, what it declares and the field values set on this
/// object; project scripts; why adding is blocked.
pub fn script(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let components: Vec<Value> = project
        .scripts_of(id)
        .iter()
        .enumerate()
        .map(|(slot, component)| {
            let (source, error) =
                match axiom_project::Project::read_script(session.root(), &component.path) {
                    Ok(source) => (Some(source), None),
                    Err(error) => (None, Some(error.0)),
                };
            let (info, info_error) = match source.as_deref().map(script_info_cached) {
                Some(Ok(info)) => (Some(info), None),
                Some(Err(error)) => (None, Some(error)),
                None => (None, None),
            };
            // Field values as shown: the object's or the default; object
            // references as ids.
            let values: serde_json::Map<String, Value> = info
                .iter()
                .flat_map(|info| &info.fields)
                .map(|spec| {
                    let value = component
                        .fields
                        .get(&spec.name)
                        .map(crate::shell::stored_to_runtime)
                        .filter(|value| axiom_game::script_fields::check_value(spec, value).is_ok())
                        .unwrap_or_else(|| spec.default.clone());
                    (spec.name.clone(), value)
                })
                .collect();
            json!({
                "slot": slot,
                "path": component.path,
                "enabled": component.enabled,
                "source": source,
                "error": error,
                "info": info,
                "info_error": info_error,
                "values": values,
                "set": component.fields.keys().collect::<Vec<_>>(),
            })
        })
        .collect();
    let scripts: Vec<Value> = files(session)["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| {
                    entry["path"]
                        .as_str()
                        .is_some_and(|path| path.ends_with(".rhai"))
                })
                .map(|entry| entry["path"].clone())
                .collect()
        })
        .unwrap_or_default();
    // Files for asset fields (only when a script declares one).
    let wants_assets = components.iter().any(|component| {
        component["info"]["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field["kind"] == "asset"))
    });
    let assets: Vec<Value> = if wants_assets {
        files(session)["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["dir"] != true)
            .take(2000)
            .map(|entry| json!({"path": entry["path"], "kind": entry["kind"]}))
            .collect()
    } else {
        Vec::new()
    };
    // Data assets for data fields, with the script each holds.
    let wants_data = components.iter().any(|component| {
        component["info"]["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field["kind"] == "data"))
    });
    let data_assets: Vec<Value> = if wants_data {
        files(session)["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["path"].as_str())
            .filter(|path| path.ends_with(".adata"))
            .take(200)
            .filter_map(|path| {
                let asset = axiom_project::Project::read_data_asset(session.root(), path).ok()?;
                let script = asset
                    .script
                    .rsplit('/')
                    .next()?
                    .trim_end_matches(".rhai")
                    .to_owned();
                Some(json!({"path": path, "script": script}))
            })
            .collect()
    } else {
        Vec::new()
    };
    let first = components.first();
    let objects = object_names(session, id, &json!(components));
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "components": components,
        // The first script, for tools written before several scripts.
        "path": first.map(|first| first["path"].clone()),
        "source": first.map(|first| first["source"].clone()),
        "error": first.map(|first| first["error"].clone()),
        "scripts": scripts,
        "objects": objects,
        "assets": assets,
        "data_assets": data_assets,
        "attach_blocked": crate::authoring::scripts::add_reason(session, id),
        "selection": selection_of(session, id),
    }))
}

/// Audio section context: the Audio Source, usable clip files and preview.
/// Audio components section context: the object's Audio Listener, Reverb
/// Zone and filters, whether it has an Audio Source, and the other object
/// with the listener.
pub fn audio_effects(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let listener = project.audio_effects.listener();
    let listener_name = listener.filter(|other| *other != id).and_then(|other| {
        project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == other)
            .map(|node| node.name.clone())
    });
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "effects": project.audio_effects.components.get(&id).copied().unwrap_or_default(),
        "source": project.audio.components.contains_key(&id),
        "listener_elsewhere": listener_name,
        "playing": session.audio().playing(),
    }))
}

/// Paths of the project's files with one of the `extensions`.
fn project_files(session: &ProjectSession, extensions: &[&str]) -> Vec<Value> {
    if extensions.is_empty() {
        return Vec::new();
    }
    let ends = |path: &str| {
        let lower = path.to_ascii_lowercase();
        extensions.iter().any(|end| lower.ends_with(end))
    };
    files(session)["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["path"].as_str())
        .filter(|path| ends(path))
        .map(|path| json!(path))
        .collect()
}

/// Context of an effect component section (Halo, Lens Flare, Line and
/// Trail Renderer, Projector, Visual Effect): the object's settings or
/// null, the selected objects with the same component, and (for
/// projectors) the project's images.
pub fn effect(session: &ProjectSession, id: u32, kind: axiom_project::EffectKind) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let selection: Vec<u32> = session
        .selection()
        .iter()
        .copied()
        .filter(|&other| project.effects.has(other, kind))
        .collect();
    use axiom_project::EffectKind;
    // Files the section picks from: images, video clips or UXML documents.
    let extensions: &[&str] = match kind {
        EffectKind::Projector
        | EffectKind::Billboard
        | EffectKind::SpriteShape
        | EffectKind::Terrain
        | EffectKind::Tilemap
        | EffectKind::SpriteRenderer
        | EffectKind::DecalProjector
        | EffectKind::Skybox
        | EffectKind::ReflectionProbe => &[".png", ".jpg", ".jpeg"],
        EffectKind::Video => &[".avi", ".gif"],
        EffectKind::UiDocument => &[".uxml"],
        EffectKind::TextMesh => FONTS,
        _ => &[],
    };
    let images = project_files(session, extensions);
    let name = |id: u32| {
        project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map_or_else(String::new, |node| node.name.clone())
    };
    let mut extra = serde_json::Map::new();
    match kind {
        EffectKind::Tilemap | EffectKind::TilemapRenderer => {
            let parent = project
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .and_then(|node| node.parent)
                .filter(|parent| project.effects.grids.contains_key(parent));
            extra.insert(
                "grid".into(),
                parent.map_or(
                    Value::Null,
                    |parent| json!({"id": parent, "name": name(parent)}),
                ),
            );
            extra.insert(
                "brush".into(),
                json!(session
                    .tile_brush()
                    .filter(|brush| brush.id == id)
                    .map(|brush| if brush.erase { "erase" } else { "paint" })),
            );
            extra.insert(
                "has_renderer".into(),
                json!(project.effects.has(id, EffectKind::TilemapRenderer)),
            );
        }
        EffectKind::Video => {
            let info = project
                .effects
                .video_players
                .get(&id)
                .filter(|video| !video.clip.is_empty())
                .and_then(|video| {
                    let path = axiom_assets::resolve_file(
                        session.root(),
                        std::path::Path::new(&video.clip),
                    )
                    .ok()?;
                    Some(match axiom_assets::video::VideoClip::open(&path) {
                        Ok(clip) => {
                            let info = clip.info();
                            json!({"width": info.width, "height": info.height,
                                "frames": info.frame_count, "duration": info.duration})
                        }
                        Err(error) => json!({"error": error.to_string()}),
                    })
                });
            extra.insert("clip_info".into(), info.unwrap_or(Value::Null));
            extra.insert(
                "has_mesh".into(),
                json!(
                    !project.empty_nodes.contains(&id)
                        && project
                            .scene
                            .nodes
                            .iter()
                            .any(|node| node.id == id && node.asset.is_some())
                ),
            );
        }
        EffectKind::SpriteRenderer => {
            let size = project
                .effects
                .sprite_renderers
                .get(&id)
                .filter(|sprite| !sprite.image.is_empty())
                .and_then(|sprite| {
                    let path = axiom_assets::resolve_file(
                        session.root(),
                        std::path::Path::new(&sprite.image),
                    )
                    .ok()?;
                    image::image_dimensions(path).ok()
                });
            extra.insert("image_size".into(), json!(size.map(|(w, h)| [w, h])));
        }
        EffectKind::Skybox | EffectKind::FlareLayer | EffectKind::StreamingController => {
            let camera = project.cameras.components.get(&id);
            extra.insert("is_camera".into(), json!(camera.is_some()));
            extra.insert("clear".into(), json!(camera.map(|camera| camera.clear)));
        }
        EffectKind::LodGroup | EffectKind::LightAnchor => {
            // LOD renderers: the object and everything under it; anchor
            // targets: any object.
            let mut inside = std::collections::BTreeSet::from([id]);
            if kind == EffectKind::LodGroup && !session.brief_lists() {
                let mut changed = true;
                while changed {
                    changed = false;
                    for node in &project.scene.nodes {
                        if node.parent.is_some_and(|parent| inside.contains(&parent))
                            && inside.insert(node.id)
                        {
                            changed = true;
                        }
                    }
                }
            }
            let mut objects = object_names(session, id, &json!(project.effects.get(id, kind)));
            if kind == EffectKind::LodGroup && !session.brief_lists() {
                let within = |object: &Value| {
                    let id = object["id"].as_u64().and_then(|id| u32::try_from(id).ok());
                    id.is_some_and(|id| inside.contains(&id))
                };
                objects.retain(within);
            }
            extra.insert("objects".into(), Value::Array(objects));
            extra.insert(
                "is_light".into(),
                json!(project.lights.components.contains_key(&id)),
            );
        }
        EffectKind::Director => {
            let objects = object_names(session, id, &json!(project.effects.get(id, kind)));
            let mut clips = serde_json::Map::new();
            for (object, settings) in project.animators.players() {
                let names: Vec<Value> = settings
                    .clips
                    .iter()
                    .filter_map(|path| Some(json!(session.clip_info(path).ok()?.name)))
                    .collect();
                clips.insert(object.to_string(), Value::Array(names));
            }
            extra.insert("objects".into(), Value::Array(objects));
            extra.insert("clips".into(), Value::Object(clips));
            extra.insert(
                "sources".into(),
                json!(project.audio.components.keys().collect::<Vec<_>>()),
            );
        }
        _ => {}
    }
    let mut context = json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.effects.get(id, kind),
        "selection": selection,
        "images": images,
        "playing": session.is_playing(),
    });
    if let Value::Object(map) = &mut context {
        map.extend(extra);
    }
    Ok(context)
}

/// Files of fonts texts can use.
const FONTS: &[&str] = &[".ttf", ".otf"];

/// `{id, name}` of the scene's objects. For a section of the Inspector
/// ([`ProjectSession::brief_lists`]) only of `id` and those that `settings`
/// name: the host itself lists the rest (`SceneObjects` of a select).
fn object_names(session: &ProjectSession, id: u32, settings: &Value) -> Vec<Value> {
    let named = session.brief_lists().then(|| numbers_in(id, settings));
    session
        .project()
        .objects()
        .filter(|node| named.as_ref().is_none_or(|named| named.contains(&node.id)))
        .map(|node| json!({"id": node.id, "name": node.name}))
        .collect()
}

/// `id` and every whole number in `settings`: the objects these may name.
fn numbers_in(id: u32, settings: &Value) -> HashSet<u32> {
    let mut found = HashSet::from([id]);
    let mut open = vec![settings];
    while let Some(value) = open.pop() {
        match value {
            Value::Array(items) => open.extend(items),
            Value::Object(map) => open.extend(map.values()),
            _ => found.extend(value.as_u64().and_then(|id| u32::try_from(id).ok())),
        }
    }
    found
}

/// The event handlers in the scripts of objects, by object id: of all, or
/// for a section of the Inspector of those it names.
fn functions_of(
    session: &ProjectSession,
    id: u32,
    settings: &Value,
) -> serde_json::Map<String, Value> {
    let named = session.brief_lists().then(|| numbers_in(id, settings));
    let mut known: HashMap<&str, Arc<Vec<String>>> = HashMap::new();
    let scripts = session.project().scripts.iter();
    scripts
        .filter(|(node, _)| named.as_ref().is_none_or(|named| named.contains(node)))
        .map(|(node, list)| {
            let mut names: Vec<String> = Vec::new();
            for component in list {
                let handlers = known.entry(&component.path).or_insert_with(|| {
                    axiom_assets::surfaces::resource_path(session.root(), &component.path)
                        .map_or_else(|_| Arc::default(), |file| handlers_in(&file))
                });
                for name in handlers.iter() {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
            (node.to_string(), json!(names))
        })
        .collect()
}

/// When a script was changed and how long it is, and its handlers.
type KnownScript = (Option<SystemTime>, u64, Arc<Vec<String>>);

/// The event handlers of a script file, read again only after it changed.
fn handlers_in(file: &Path) -> Arc<Vec<String>> {
    static KNOWN: Mutex<BTreeMap<PathBuf, KnownScript>> = Mutex::new(BTreeMap::new());
    let Some(meta) = file.metadata().ok().filter(|meta| meta.len() <= 256 * 1024) else {
        return Arc::default();
    };
    let (changed, size) = (meta.modified().ok(), meta.len());
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, length, names)) = known.get(file) {
        if changed.is_some() && (*at, *length) == (changed, size) {
            return names.clone();
        }
    }
    let source = std::fs::read_to_string(file).unwrap_or_default();
    let names = Arc::new(event_handlers(&source));
    if known.len() >= 4096 {
        known.clear();
    }
    known.insert(file.to_owned(), (changed, size, names.clone()));
    names
}

/// Functions taking `(ctx, event)` in a script's source (event handlers).
fn event_handlers(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find("fn ") {
        let after = &rest[start + 3..];
        rest = after;
        let name: String = after
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let Some(open) = after.find('(') else { break };
        let Some(close) = after[open..].find(')') else {
            break;
        };
        let params = &after[open + 1..open + close];
        if !name.is_empty()
            && params
                .split(',')
                .filter(|param| !param.trim().is_empty())
                .count()
                == 2
            && !names.contains(&name)
            && names.len() < 64
        {
            names.push(name);
        }
    }
    names
}

/// Context of an event component section: the object's settings or null,
/// the selected objects with it, and what the section offers: scene
/// objects, input actions, the scripts' event functions, whether the
/// object has a camera and where the Event System is.
pub fn event_component(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::EventComponentKind,
) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let selection: Vec<u32> = session
        .selection()
        .iter()
        .copied()
        .filter(|&other| project.events.has(other, kind))
        .collect();
    let objects = object_names(session, id, &json!(project.events.get(id, kind)));
    let actions: Vec<String> = session
        .project_settings()
        .map(|settings| {
            settings
                .input
                .iter()
                .map(|action| action.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut functions = serde_json::Map::new();
    if kind == axiom_project::EventComponentKind::Trigger {
        functions = functions_of(session, id, &json!(project.events.get(id, kind)));
    }
    let event_system = project.events.event_system().map(|system| {
        let name = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == system)
            .map_or(String::new(), |node| node.name.clone());
        json!({"id": system, "name": name, "module": project.events.input_modules.contains_key(&system)})
    });
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.events.get(id, kind),
        "selection": selection,
        "objects": objects,
        "actions": actions,
        "functions": functions,
        "has_camera": project.cameras.components.contains_key(&id),
        "event_system": event_system,
        "playing": session.is_playing(),
    }))
}

/// Context of a layout section: the settings or null, the selected objects
/// with the component, the canvas the object is under (with its render
/// mode), the layout group driving it, and its rectangle laid out for a
/// reference screen (the canvas's scaler resolution, else 1920×1080).
pub fn ui_component(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::UiComponentKind,
) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let parent_of = |id: u32| {
        project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.parent)
    };
    let selection: Vec<u32> = session
        .selection()
        .iter()
        .copied()
        .filter(|&other| project.ui.has(other, kind))
        .collect();
    // The canvas the object is (under).
    let mut canvas = None;
    let mut current = Some(id);
    let mut steps = 0;
    while let Some(node) = current {
        if project.ui.canvases.contains_key(&node) {
            canvas = Some(node);
        }
        steps += 1;
        if steps > 256 {
            break;
        }
        current = parent_of(node);
    }
    let screen = canvas
        .and_then(|canvas| project.ui.canvas_scalers.get(&canvas))
        .filter(|scaler| scaler.mode == axiom_project::UiScaleMode::ScaleWithScreenSize)
        .map_or([1920.0, 1080.0], |scaler| scaler.reference_resolution);
    let layout = project.ui_layout_in(session.root(), screen);
    let rect = layout.rects.get(&id).map(|rect| {
        json!({
            "size": rect.size,
            "screen": rect.screen_bounds(),
        })
    });
    let driver = parent_of(id).and_then(|parent| {
        let ui = &project.ui;
        let ignored = ui
            .layout_elements
            .get(&id)
            .is_some_and(|element| element.ignore_layout);
        if ignored {
            return None;
        }
        if ui.horizontal_groups.contains_key(&parent) {
            Some("Horizontal Layout Group")
        } else if ui.vertical_groups.contains_key(&parent) {
            Some("Vertical Layout Group")
        } else if ui.grid_groups.contains_key(&parent) {
            Some("Grid Layout Group")
        } else {
            None
        }
    });
    // The UI tab's graphics and controls also pick images, objects and
    // script functions.
    use axiom_project::UiComponentKind as Ui;
    let widget = !matches!(
        kind,
        Ui::RectTransform
            | Ui::Canvas
            | Ui::CanvasScaler
            | Ui::CanvasGroup
            | Ui::HorizontalLayoutGroup
            | Ui::VerticalLayoutGroup
            | Ui::GridLayoutGroup
            | Ui::LayoutElement
            | Ui::ContentSizeFitter
            | Ui::AspectRatioFitter
    );
    let mut extra = serde_json::Map::new();
    if widget {
        let objects = object_names(session, id, &json!(project.ui.get(id, kind)));
        let images: Vec<Value> = files(session)["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["path"].as_str())
            .filter(|path| {
                let lower = path.to_ascii_lowercase();
                [".png", ".jpg", ".jpeg"]
                    .iter()
                    .any(|extension| lower.ends_with(extension))
            })
            .take(500)
            .map(|path| json!(path))
            .collect();
        let functions = functions_of(session, id, &json!(project.ui.get(id, kind)));
        extra.insert("objects".into(), Value::Array(objects));
        extra.insert("images".into(), Value::Array(images));
        if kind == Ui::Text {
            extra.insert("fonts".into(), json!(project_files(session, FONTS)));
        }
        extra.insert("functions".into(), Value::Object(functions));
    }
    let mut context = json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.ui.get(id, kind),
        "selection": selection,
        "canvas": canvas.map(|canvas| json!({
            "id": canvas,
            "render_mode": project.ui.canvases[&canvas].render_mode,
            "is_self": canvas == id,
        })),
        "screen": screen,
        "rect": rect,
        "driven_by": driver,
        "playing": session.is_playing(),
    });
    if let Value::Object(map) = &mut context {
        map.extend(extra);
    }
    Ok(context)
}

/// Meshes a Mesh Filter can hold: the built-in primitives, then the
/// project's model meshes (not skinned ones), as `{path, label}`.
fn mesh_choices(session: &ProjectSession) -> Vec<Value> {
    let mut out: Vec<Value> = axiom_assets::builtin::Primitive::ALL
        .into_iter()
        .map(|primitive| json!({"path": primitive.path(), "label": primitive.name()}))
        .collect();
    let mut paths: std::collections::BTreeSet<String> = session
        .project()
        .scene
        .nodes
        .iter()
        .filter_map(|node| node.asset.clone())
        .filter(|path| axiom_assets::builtin::Primitive::from_path(Path::new(path)).is_none())
        .collect();
    let files = files(session);
    for entry in files["entries"].as_array().into_iter().flatten() {
        let Some(path) = entry["path"].as_str() else {
            continue;
        };
        let name = path.rsplit('/').next().unwrap_or(path);
        if entry["dir"] == false && name.starts_with("material-") && name.ends_with(".json") {
            paths.insert(path.to_owned());
        }
    }
    let mut known: std::collections::BTreeMap<String, usize> = Default::default();
    for path in paths.into_iter().take(300) {
        if session.is_skinned(&path) {
            continue;
        }
        let label = mesh_label(session, &path);
        // Two of one name are told apart: the choice is made by the label.
        let count = known.entry(label.clone()).or_default();
        *count += 1;
        let label = match *count {
            1 => label,
            count => format!("{label} ({count})"),
        };
        out.push(json!({"path": path, "label": label}));
    }
    out
}

/// The model and the object that shows a mesh, `Knight / Helmet`, instead of
/// `Models/Knight/material-3.json`; the path when no model has it.
fn mesh_label(session: &ProjectSession, path: &str) -> String {
    let found = || {
        let (folder, _) = path.rsplit_once('/')?;
        let prefab = session.cached_prefab(&format!("{folder}.aprefab")).ok()?;
        let model = folder.rsplit('/').next()?;
        let objects = &prefab.clip.objects;
        let shows = objects
            .iter()
            .find(|object| object.asset.as_deref() == Some(path))?;
        // The meshes of one object are its children `Part 1`, `Part 2`.
        let part = shows.name.starts_with("Part ") || shows.name.starts_with("Primitive ");
        let above = objects
            .iter()
            .find(|object| part && Some(object.key) == shows.parent);
        Some(match above {
            Some(above) => format!("{model} / {} / {}", above.name, shows.name),
            None => format!("{model} / {}", shows.name),
        })
    };
    found().unwrap_or_else(|| path.to_owned())
}

/// Context of a Mesh Filter, Mesh Renderer or Skinned Mesh Renderer
/// section (`kind`: mesh_filter, mesh_renderer, skinned_mesh_renderer).
pub fn mesh_component(session: &ProjectSession, id: u32, kind: &str) -> Result<Value> {
    let project = session.project();
    let node = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| Error(format!("no object {id}")))?;
    let (filter, renderer, skinned) = session.mesh_components(id);
    let has = |other: u32| {
        let (f, r, s) = session.mesh_components(other);
        match kind {
            "mesh_filter" => f,
            "mesh_renderer" => r,
            _ => s,
        }
    };
    let selection: Vec<u32> = selection_of(session, id)
        .into_iter()
        .filter(|other| has(*other))
        .collect();
    let mut out = json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind,
        "selection": selection,
        "mesh": node.asset,
        "playing": session.is_playing(),
    });
    match kind {
        "mesh_filter" => {
            out["settings"] = if filter {
                json!({ "mesh": node.asset })
            } else {
                Value::Null
            };
            out["meshes"] = json!(mesh_choices(session));
        }
        "mesh_renderer" => {
            out["settings"] = if renderer {
                json!(project
                    .meshes
                    .renderers
                    .get(&id)
                    .copied()
                    .unwrap_or_default())
            } else {
                Value::Null
            };
            out["material"] = json!(project.surfaces.assignments.get(&id));
            out["materials"] = json!(crate::authoring::material_choices(session));
            out["has_mesh"] = json!(node.asset.is_some());
        }
        "skinned_mesh_renderer" => {
            out["settings"] = if skinned {
                json!(project.meshes.skin(id))
            } else {
                Value::Null
            };
            // The skin's bones: how many, and the first (the root bone).
            let skin = node.asset.as_deref().and_then(|path| {
                let file = axiom_assets::resolve_file(session.root(), Path::new(path)).ok()?;
                let manifest: Value =
                    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
                let skin_path = manifest["skin"].as_str()?;
                let file = axiom_assets::resolve_file(session.root(), Path::new(skin_path)).ok()?;
                axiom_animation::model::ModelSkin::load(&file).ok()
            });
            let shapes = node.asset.as_deref();
            let shapes = shapes.map(|path| shapes_of(session.root(), path));
            let own = project.meshes.shapes.get(&id);
            let shapes = shapes.into_iter().flatten().map(|(name, weight)| {
                let set = own.and_then(|own| own.get(&name)).copied();
                json!({"name": name, "weight": set.unwrap_or(weight), "own": weight})
            });
            out["shapes"] = json!(shapes.collect::<Vec<_>>());
            out["bones"] = json!(skin.as_ref().map(|skin| skin.joints.len()));
            out["root_bone"] = json!(skin.as_ref().and_then(|skin| skin.joints.first()));
            out["material"] = json!(project.surfaces.assignments.get(&id));
            out["materials"] = json!(crate::authoring::material_choices(session));
        }
        other => return Err(Error(format!("unknown mesh component {other}"))),
    }
    Ok(out)
}

/// The shapes of the mesh at `path` with the weights of the model.
pub(crate) fn shapes_of(root: &Path, path: &str) -> Vec<(String, f32)> {
    let read = || {
        let file = axiom_assets::resolve_file(root, Path::new(path)).ok()?;
        let manifest: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
        let shapes = manifest["shapes"].as_str()?;
        axiom_assets::shapes::MeshShapes::shared(root, shapes).ok()
    };
    let shapes = read();
    let shapes = shapes.iter().flat_map(|own| &own.shapes);
    shapes.map(|own| (own.name.clone(), own.weight)).collect()
}

/// Context of a navigation section: settings or null, selection, the
/// scene's objects (targets, link ends), and the baked floors.
pub fn nav_component(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::NavComponentKind,
) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let selection: Vec<u32> = selection_of(session, id)
        .into_iter()
        .filter(|other| project.navigation.has(*other, kind))
        .collect();
    let objects = object_names(session, id, &json!(project.navigation.get(id, kind)));
    let mesh = session.nav_mesh();
    let scene = axiom_scene::Scene::new(project.scene.clone()).ok();
    let position = |node: u32| {
        scene
            .as_ref()
            .and_then(|scene| scene.world_matrix(node).ok())
            .map(|matrix| matrix.w_axis.truncate())
    };
    // Whether the object (or a link end) stands on the floors.
    let on_floor = |node: Option<u32>, lift: f32, range: f32| -> Value {
        match (node.and_then(position), &mesh) {
            (Some(point), Some(mesh)) => json!(mesh
                .nearest(point - glam::Vec3::Y * lift, range, &[])
                .is_some()),
            _ => Value::Null,
        }
    };
    let mut out = json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.navigation.get(id, kind),
        "selection": selection,
        "objects": objects,
        "baked": mesh.as_ref().map(|mesh| json!({
            "walkable": mesh.walkable_count(),
            "cell": mesh.cell_size(),
        })),
        "playing": session.is_playing(),
    });
    match kind {
        axiom_project::NavComponentKind::NavMeshAgent => {
            let lift = project
                .navigation
                .agents
                .get(&id)
                .map_or(0.0, |agent| agent.base_offset);
            out["on_navmesh"] = on_floor(Some(id), lift, 2.0);
        }
        axiom_project::NavComponentKind::OffMeshLink => {
            let link = project.navigation.links.get(&id);
            out["start_connected"] = on_floor(link.and_then(|link| link.start), 0.0, 1.5);
            out["end_connected"] = on_floor(link.and_then(|link| link.end), 0.0, 1.5);
        }
        axiom_project::NavComponentKind::NavMeshObstacle => {}
    }
    Ok(out)
}

/// Context of a Player Input or Player Input Manager section: settings or
/// null, the selected objects with it, the project's input actions and
/// the scene's Player Input objects (in player order) and manager.
pub fn player_component(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::PlayerComponentKind,
) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let name = |id: u32| {
        project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map_or(String::new(), |node| node.name.clone())
    };
    let selection: Vec<u32> = session
        .selection()
        .iter()
        .copied()
        .filter(|&other| project.players.has(other, kind))
        .collect();
    let settings = session.project_settings().unwrap_or_default();
    let actions: Vec<String> = settings
        .input
        .iter()
        .map(|action| action.name.clone())
        .collect();
    let pads = settings.input.iter().any(|action| {
        action
            .negative
            .iter()
            .chain(&action.positive)
            .any(|key| axiom_project::PAD_NAMES.contains(&key.as_str()))
    });
    let players: Vec<Value> = project
        .players
        .players
        .keys()
        .map(|&player| json!({"id": player, "name": name(player)}))
        .collect();
    let manager = project
        .players
        .managers
        .keys()
        .next()
        .map(|&manager| json!({"id": manager, "name": name(manager)}));
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.players.get(id, kind),
        "selection": selection,
        "actions": actions,
        "gamepad_bindings": pads,
        "players": players,
        "manager": manager,
        "playing": session.is_playing(),
    }))
}

pub fn audio(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let clips: Vec<Value> = files(session)["entries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| {
                    entry["path"]
                        .as_str()
                        .is_some_and(|path| axiom_project::check_audio_path(path).is_ok())
                })
                .map(|entry| entry["path"].clone())
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "source": project.audio.components.get(&id),
        "clips": clips,
        "previewing": session.audio().previewing() == Some(id),
        "playing": session.audio().playing(),
        "selection": selection_of(session, id),
    }))
}

/// Particle section context: the object's Particle System and selection.
pub fn particles(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "settings": project.particles.components.get(&id),
        "selection": selection_of(session, id),
        "max_particles": axiom_project::MAX_PARTICLES,
        "images": project_files(session, &[".png", ".jpg", ".jpeg"]),
    }))
}

/// Paths of the objects under an Animator that takes its way from one of
/// them.
fn bones_under(
    project: &axiom_project::Project,
    id: u32,
    settings: Option<&axiom_project::AnimatorSettings>,
) -> Vec<String> {
    if !settings.is_some_and(|settings| settings.root_motion) {
        return Vec::new();
    }
    let mut children: BTreeMap<u32, Vec<&axiom_scene::Node>> = BTreeMap::new();
    for node in &project.scene.nodes {
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(node);
        }
    }
    let mut paths = Vec::new();
    let mut open = vec![(id, String::new())];
    while let Some((at, above)) = open.pop() {
        // More are no skeleton; and a scene that goes in a ring ends.
        if paths.len() >= 2048 {
            break;
        }
        for node in children.get(&at).into_iter().flatten().rev() {
            open.push((node.id, format!("{above}{}/", node.name)));
        }
        if !above.is_empty() {
            paths.push(above.trim_end_matches('/').to_owned());
        }
    }
    paths
}

/// Animator section context: settings, each clip's name and length (or
/// the error reading it), the clip files of the project and the preview.
pub fn animator(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let settings = project.animators.components.get(&id);
    let reports = session.animator_reports(id);
    let clips: Vec<Value> = settings
        .map(|settings| settings.clips.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|path| match session.clip_info(path) {
            Ok(info) => {
                let report = reports.iter().find(|report| &report.path == path);
                json!({"path": path, "name": info.name, "duration": info.duration,
                    "channels": info.channels,
                    "retargeted": report.is_some_and(|report| report.retargeted),
                    "mapped": report.map_or(0, |report| report.mapped),
                    "missing": report.map_or(0, |report| report.missing),
                    "dropped": report.and_then(|report| report.dropped.as_ref())})
            }
            Err(error) => json!({"path": path, "error": error}),
        })
        .collect();
    let preview = session
        .animator_preview()
        .filter(|(root, _)| *root == id)
        .map(|(_, clip)| clip);
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "settings": settings,
        "clips": clips,
        "available": animation_files(session),
        "avatars": files_of(session, "avatar"),
        "controllers": files_of(session, "controller"),
        "bones": bones_under(project, id, settings),
        "preview": preview,
        "playing": session.is_playing(),
        "selection": selection_of(session, id),
    }))
}

/// Legacy Animation section context: settings or null, the project's
/// clip files and each clip's name and length.
pub fn animation(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let settings = project.animators.legacy.get(&id);
    let clips: Vec<Value> = settings
        .map(|settings| settings.clips.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|path| match session.clip_info(path) {
            Ok(info) => json!({"path": path, "name": info.name, "duration": info.duration}),
            Err(error) => json!({"path": path, "error": error}),
        })
        .collect();
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": "animation",
        "settings": settings,
        "clips": clips,
        "available": animation_files(session),
        "has_animator": project.animators.components.contains_key(&id),
        "playing": session.is_playing(),
        "selection": selection_of(session, id),
    }))
}

/// Constraint section context: settings or null, selection and the
/// scene's objects (sources, up object).
pub fn constraint(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::ConstraintKind,
) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let selection: Vec<u32> = selection_of(session, id)
        .into_iter()
        .filter(|other| project.constraints.has(*other, kind))
        .collect();
    let objects = object_names(session, id, &json!(project.constraints.get(id, kind)));
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.constraints.get(id, kind),
        "selection": selection,
        "objects": objects,
        "playing": session.is_playing(),
    }))
}

/// Context of a physics component section (joints, Articulation Body,
/// Constant Force, Character Controller, Wheel Collider, Cloth).
pub fn physics(
    session: &ProjectSession,
    id: u32,
    kind: axiom_project::PhysicsKind,
) -> Result<Value> {
    let project = session.project();
    let node = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| Error(format!("no object {id}")))?;
    let selection: Vec<u32> = selection_of(session, id)
        .into_iter()
        .filter(|other| project.physics.has(*other, kind))
        .collect();
    let objects = object_names(session, id, &json!(project.physics.get(id, kind)));
    // A Wheel Collider drives the nearest Rigidbody above it.
    let mut vehicle = None;
    let mut current = node.parent;
    while let Some(parent) = current {
        if project.collider(parent).is_some_and(|spec| spec.dynamic) {
            vehicle = Some(parent);
            break;
        }
        current = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == parent)
            .and_then(|node| node.parent);
    }
    let articulated_parent = {
        let parents: std::collections::BTreeMap<u32, u32> = project
            .scene
            .nodes
            .iter()
            .filter_map(|node| Some((node.id, node.parent?)))
            .collect();
        axiom_game::physics_runtime::articulated_parent(&project.physics, &parents, id)
    };
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "kind": kind.name(),
        "settings": project.physics.get(id, kind),
        "selection": selection,
        "objects": objects,
        "has_rigidbody": project.collider(project.owner_of(id)).is_some_and(|spec| spec.dynamic),
        "has_mesh": node.asset.is_some(),
        "vehicle": vehicle,
        "articulated_parent": articulated_parent,
        "playing": session.is_playing(),
    }))
}

/// Whether a clip was written by the import of a model, which makes it anew
/// when it is done again.
pub(crate) fn is_imported_clip(root: &Path, path: &str) -> bool {
    let Some((folder, name)) = path.rsplit_once('/') else {
        return false;
    };
    let number = name.strip_prefix("anim-");
    let number = number.and_then(|name| name.strip_suffix(".aanim"));
    let number = number.is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()));
    number && root.join(format!("{folder}.aprefab")).is_file()
}

/// The Animator window: graphs of states.
fn controller_commands(context: &mut PluginContext) -> Result<()> {
    context.read_command(
        "animator_graph",
        "What the Animator window shows: {open, in_game, near: the Animator of the selection {id, name, controller (.acontroller or null)} or null, error}; with an open controller also {path, id and name of the object whose Animator is watched, controller (see set_animator_graph), clips (names of the clips the Animator has), changed (not saved), running: {values (of the parameters, in their order), layers [{state, from, share (of the transition, 0..1), phase (0..1)}]} or null}.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _| Ok(session(services)?.controller_context()),
    )?;
    context.command(
        "open_animator_graph",
        "Open the controller of the Animator on object id, or of the file path, in the Animator window; both null: close it.",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]},"path":{"type":["string","null"]}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Open {
                #[serde(default)]
                id: Option<u32>,
                #[serde(default)]
                path: Option<String>,
            }
            let Open { id, path } = parse(input)?;
            session_mut(services)?.open_controller(id, path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "new_animator_graph",
        "Make a controller for the Animator on object id, with a state for each of its clips, give it to the Animator and open it. path: an .acontroller file that is not there yet (default: a free name in Animations). Returns the path.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"path":{"type":["string","null"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"string"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct New {
                id: u32,
                #[serde(default)]
                path: Option<String>,
            }
            let New { id, path } = parse(input)?;
            Ok(json!(session_mut(services)?.new_controller(id, path)?))
        },
    )?;
    context.command(
        "set_animator_graph",
        "Replace the open controller (undoable; a running game has it at once): {version: 1, parameters [{name, kind number|integer|flag|trigger, value (at the start; 1 and 0 for true and false)}], layers [{name, bones [names or paths; none: all], weight 0..1, additive, start (a state; empty: the first), states [{name, motion {clip: name} | {line: {by: parameter, points [{at, clip}]}} | {plane: {by: [x, y], points [{at: [x, y], clip}], directional (mixed by direction and distance from the middle, for steps to all sides; else by the places)}}, speed, speed_by (a parameter), looping (null: as the clip or the Animator is set), place [x, y]}], transitions [{from (null: any state), to, seconds, after (part of the state that has to play, 1 its end; null: do not wait), interrupt, when [{parameter, is greater|less|equal|differs|on|off, value}]}]}]}. The first layer has the whole body. Clips are named as the Animator has them, so characters can share a controller. Scripts set parameters with ctx.set_animation(\"speed\", 2.0).",
        json!({"type":"object","properties":{"controller":{"type":"object"}},"required":["controller"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Set {
                controller: axiom_animation::controller::Controller,
            }
            let Set { controller } = parse(input)?;
            session_mut(services)?.set_controller(controller)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "save_animator_graph",
        "Write changed controllers to their files (saving the scene does it too).",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _| {
            session_mut(services)?.save_controllers()?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "try_animator_parameter",
        "Set a parameter of the open controller in the running game, to try the graph (nothing is saved).",
        json!({"type":"object","properties":{"name":{"type":"string"},"value":{"type":"number"}},"required":["name","value"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Try {
                name: String,
                value: f32,
            }
            let Try { name, value } = parse(input)?;
            session_mut(services)?.try_parameter(&name, value)?;
            Ok(Value::Null)
        },
    )
}

/// The Animation window: editing clips.
fn animation_window_commands(context: &mut PluginContext) -> Result<()> {
    use crate::shell::{AnimationView, KeyAction, KeyPlace};
    context.read_command(
        "animation_window",
        "What the Animation window shows: {open, in_game, selected, selected_name, near: the Animator of the selection {id, name, clips} or null}; with an open clip also {id (the Animator's object), name, clips [{path, name, error, changed}], clip, clip_name, time, duration, looping (null: as the Animator is set), events [{time, name, value}], rate, playing, recording, whole, ik, all_bones, also, changed (not saved), imported (an import of the model makes the file anew), foreign (of another skeleton: save a copy to edit it), moved (objects it moves), times (of all keys), rows [{id, name, times}] (of the selected bones, or all), ends [{id, name, held {id, name} or null}] (hands and feet)}.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _| Ok(session(services)?.animation_context()),
    )?;
    context.command(
        "open_animation",
        "Open a clip of the Animator on object id in the Animation window (clip: its .aanim path; none: the one of the start); id null closes it. The Scene view shows the clip at the time of the window.",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]},"clip":{"type":["string","null"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Open {
                id: Option<u32>,
                #[serde(default)]
                clip: Option<String>,
            }
            let Open { id, clip } = parse(input)?;
            session_mut(services)?.open_animation(id.map(|id| (id, clip)))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animation_view",
        "Change what the Animation window shows and does; omitted fields stay: time (seconds), playing, recording (moving bones and objects under the Animator, by set_transform or in the Scene view, changes the clip), whole (a change is added to all of the clip instead of making a key), also (paths of other clips of the Animator that get changes of a whole clip too), ik (moving a hand or a foot bends the arm or the leg), rate (frames a second of the time line), all_bones.",
        json!({"type":"object","properties":{"time":{"type":"number"},"playing":{"type":"boolean"},"recording":{"type":"boolean"},"whole":{"type":"boolean"},"also":{"type":"array","items":{"type":"string"}},"ik":{"type":"boolean"},"rate":{"type":"number"},"all_bones":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let view: AnimationView = parse(input)?;
            session_mut(services)?.set_animation_view(view)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "pose_bone",
        "Give a bone or object under the Animator of the open clip a local transform {translation, rotation (radians), scale} at the time shown: a key, or with whole on a change of the whole clip. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"transform":{"type":"object"}},"required":["id","transform"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EditTransform { id, transform } = parse(input)?;
            session_mut(services)?.pose_node(id, transform)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "animation_keys",
        "Keys of the open clip: action add (a key of what the clip has there), move, copy or delete; keys [[object id, time], …], the id of the Animator meaning everything the clip moves; by: seconds, for move and copy. Moved and copied keys take the place of those that are there. Undoable.",
        json!({"type":"object","properties":{"action":{"enum":["add","move","copy","delete"]},"keys":{"type":"array","items":{"type":"array"}},"by":{"type":"number"}},"required":["action","keys"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Keys {
                action: KeyAction,
                keys: Vec<KeyPlace>,
                #[serde(default)]
                by: f32,
            }
            let Keys { action, keys, by } = parse(input)?;
            session_mut(services)?.edit_keys(action, &keys, by)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animation_length",
        "Make the open clip end at duration seconds; keys after that go. Undoable.",
        json!({"type":"object","properties":{"duration":{"type":"number"}},"required":["duration"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Length {
                duration: f32,
            }
            let Length { duration } = parse(input)?;
            session_mut(services)?.set_animation_length(duration)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animation_looping",
        "Whether the open clip repeats: looping true, false, or null: as the Animator that plays it is set. play_animation(…, #{ looping: … }) goes before it. Undoable.",
        json!({"type":"object","properties":{"looping":{"type":["boolean","null"]}},"required":["looping"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Looping {
                looping: Option<bool>,
            }
            let Looping { looping } = parse(input)?;
            session_mut(services)?.set_animation_looping(looping)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animation_events",
        "Set all events of the open clip: events [{time (seconds), name, value (a text, a number, true or false; optional)}]. When the clip passes one, on_animation_event(ctx, event) of the scripts on the Animator's object and above it is called once with #{name, value, clip, time, layer, object}. Undoable.",
        json!({"type":"object","properties":{"events":{"type":"array","items":{"type":"object"}}},"required":["events"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Events {
                events: Vec<axiom_animation::model::ClipEvent>,
            }
            let Events { events } = parse(input)?;
            session_mut(services)?.set_animation_events(events)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animation_value",
        "A key of the open clip for something of an object besides its place. property: \"active\", \"color\" (red, green, blue, alpha), \"emission\" (red, green, blue), \"light\" (brightness), \"alpha\" (of an interface element or Canvas Group) or {\"shape\": name}; value: that many numbers, or one number, or true/false. time: seconds, the time shown without it. animation_window lists in can what the selected object has. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"property":{"type":["string","object"]},"value":{"type":["number","boolean","array"]},"time":{"type":["number","null"]}},"required":["id","property","value"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Given {
                Flag(bool),
                One(f32),
                All(Vec<f32>),
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Key {
                id: u32,
                property: axiom_animation::model::Value,
                value: Given,
                #[serde(default)]
                time: Option<f32>,
            }
            let Key {
                id,
                property,
                value,
                time,
            } = parse(input)?;
            let value = match value {
                Given::Flag(on) => vec![f32::from(u8::from(on))],
                Given::One(value) => vec![value],
                Given::All(values) => values,
            };
            session_mut(services)?.set_animation_value(id, &property, &value, time)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_animation_value",
        "Take away the key set_animation_value made at a time (the time shown without it); with all true, every key of that value: the clip leaves it alone then. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"property":{"type":["string","object"]},"time":{"type":["number","null"]},"all":{"type":"boolean"}},"required":["id","property"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Key {
                id: u32,
                property: axiom_animation::model::Value,
                #[serde(default)]
                time: Option<f32>,
                #[serde(default)]
                all: bool,
            }
            let Key {
                id,
                property,
                time,
                all,
            } = parse(input)?;
            session_mut(services)?.remove_animation_value(id, &property, time, all)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_mesh_shape",
        "How much of a shape of its mesh (a smile, a blink) an object has: weight, 1 is the whole shape; null: as the model says. The section skinned_mesh_renderer lists shapes [{name, weight, own}]. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"},"weight":{"type":["number","null"]}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Shape {
                id: u32,
                name: String,
                #[serde(default)]
                weight: Option<f32>,
            }
            let Shape { id, name, weight } = parse(input)?;
            session_mut(services)?.set_mesh_shape(id, &name, weight)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "pin_bone",
        "Hold a hand or a foot (id: one of the ends of animation_window) at an object as they are now, whatever is changed in the clip after that, or let it go (target null). With apply true all of the open clip is made so that what is held stays at its object (undoable).",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]},"target":{"type":["integer","null"]},"apply":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Hold {
                #[serde(default)]
                id: Option<u32>,
                #[serde(default)]
                target: Option<u32>,
                #[serde(default)]
                apply: bool,
            }
            let Hold { id, target, apply } = parse(input)?;
            let session = session_mut(services)?;
            if let Some(id) = id {
                session.pin_bone(id, target)?;
            }
            if apply {
                session.apply_pins()?;
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "new_animation",
        "Make a clip without keys for the Animator on object id (one is added when there is none), open it and turn recording on. path: an .aanim file that is not there yet (default: a free name in Animations); duration: seconds, 1 by default. Returns the path.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"path":{"type":["string","null"]},"duration":{"type":"number"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"string"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct New {
                id: u32,
                #[serde(default)]
                path: Option<String>,
                #[serde(default)]
                duration: Option<f32>,
            }
            let New { id, path, duration } = parse(input)?;
            let session = session_mut(services)?;
            Ok(json!(session.new_animation(id, path, duration.unwrap_or(1.0))?))
        },
    )?;
    context.command(
        "save_animation",
        "Save the changed clips (saving the scene does it too): without copy those of paths, or all; the running game has changes at once. With copy the open clip goes to another file: path (default: a free name beside the model), replace true: it takes the place of the old one in the Animator under the same name (default), false: it comes beside it, named like the file. A clip of another skeleton becomes one of this. Returns the paths written.",
        json!({"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"}},"copy":{"type":"boolean"},"path":{"type":["string","null"]},"replace":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"array"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Save {
                #[serde(default)]
                paths: Option<Vec<String>>,
                #[serde(default)]
                copy: bool,
                #[serde(default)]
                path: Option<String>,
                #[serde(default)]
                replace: Option<bool>,
            }
            let Save { paths, copy, path, replace } = parse(input)?;
            let session = session_mut(services)?;
            if copy {
                let path = session.save_animation_as(path, replace.unwrap_or(true))?;
                return Ok(json!([path]));
            }
            let paths = paths.unwrap_or_else(|| session.unsaved_clips());
            for path in &paths {
                session.save_clip(path)?;
            }
            Ok(json!(paths))
        },
    )?;
    context.command(
        "revert_animation",
        "Give up what was changed in the open clip since it was saved. Undoable.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _| {
            session_mut(services)?.revert_animation()?;
            Ok(Value::Null)
        },
    )
}

/// Animation clip files (`.aanim`) of the project, at most 256.
pub fn animation_files(session: &ProjectSession) -> Vec<String> {
    files_of(session, "animation")
}

fn files_of(session: &ProjectSession, kind: &str) -> Vec<String> {
    files(session)["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["kind"] == kind)
        .filter_map(|entry| entry["path"].as_str().map(str::to_owned))
        .take(256)
        .collect()
}

/// Clips for a new Animator: the `.aanim` files beside the meshes under
/// the object (an imported model's folder).
fn default_clips(session: &ProjectSession, id: u32) -> (Vec<String>, Option<String>) {
    let project = session.project();
    let mut inside = std::collections::BTreeSet::from([id]);
    let mut folders = std::collections::BTreeSet::new();
    for node in &project.scene.nodes {
        if node.parent.is_some_and(|parent| inside.contains(&parent)) || node.id == id {
            inside.insert(node.id);
            if let Some((folder, _)) = node
                .asset
                .as_deref()
                .and_then(|asset| asset.rsplit_once('/'))
            {
                folders.insert(format!("{folder}/"));
            }
        }
    }
    let clips: Vec<String> = animation_files(session)
        .into_iter()
        .filter(|path| {
            path.rsplit_once('/')
                .is_some_and(|(folder, _)| folders.contains(&format!("{folder}/")))
        })
        .collect();
    let avatar = files_of(session, "avatar").into_iter().find(|path| {
        path.rsplit_once('/')
            .is_some_and(|(folder, _)| folders.contains(&format!("{folder}/")))
    });
    (clips, avatar)
}

/// Start to build the open scene in the background.
pub(crate) fn build(services: &mut axiom_core::Services, run: bool) -> Result<()> {
    let driver = *services
        .get::<crate::system_builder::BuilderDriver>()
        .ok_or_else(|| Error("no builder is installed".into()))?;
    let session = session_mut(services)?;
    if session.project().scene.nodes.is_empty() {
        return Err(Error(
            "the open scene has no objects: open the scene of the game before building it".into(),
        ));
    }
    session.start_build(driver, run)?;
    let level = crate::shell::LogLevel::Info;
    session.log(level, "build", "Сборка проекта...", None, None);
    Ok(())
}

/// Material section context: assignment, definition and usable resources.
pub fn material(session: &ProjectSession, id: u32) -> Result<Value> {
    let project = session.project();
    if !project.scene.nodes.iter().any(|node| node.id == id) {
        return Err(Error(format!("no object {id}")));
    }
    let name = project.surfaces.assignments.get(&id);
    let (resources, error) = match crate::authoring::material_resources(session) {
        Ok(paths) => (paths, None),
        Err(error) => (Vec::new(), Some(error.0)),
    };
    Ok(json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "id": id,
        "name": name,
        "definition": name.and_then(|name| project.surfaces.materials.get(name)),
        "materials": crate::authoring::material_choices(session),
        "resources": resources,
        "resource_error": error,
        "has_mesh": project.scene.nodes.iter().any(|node| node.id == id && node.asset.is_some()),
        "selection": selection_of(session, id),
    }))
}

/// Inspector context: the selected object, or the selected file.
/// The editor-audio preview slot used for sound files (no object).
pub(crate) const FILE_PREVIEW: u32 = u32::MAX;

/// With more selected objects than this the Inspector's context lists only
/// the first few, for their names.
const MAX_LISTED: usize = 500;

pub fn inspect(session: &ProjectSession) -> Value {
    if let Some(id) = session.selected() {
        if let Ok(object) = object(session, id) {
            let selection = session.selection();
            let multi = (selection.len() > 1).then(|| {
                let chosen = session.selected_transforms();
                let differs = |of: fn(&Transform) -> [f32; 3]| {
                    let first = of(&chosen[0].1);
                    [0, 1, 2].map(|axis| {
                        let near = |value: f32| (value - first[axis]).abs() <= 1e-6;
                        chosen
                            .iter()
                            .any(|(_, transform)| !near(of(transform)[axis]))
                    })
                };
                let mixed = (!chosen.is_empty()).then(|| {
                    json!({
                        "translation": differs(|transform| transform.translation),
                        "rotation": differs(|transform| transform.rotation),
                        "scale": differs(|transform| transform.scale),
                    })
                });
                // Very many are counted, not listed.
                let listed = if chosen.len() > MAX_LISTED {
                    6
                } else {
                    chosen.len()
                };
                let objects: Vec<Value> = chosen[..listed]
                    .iter()
                    .map(|(node, transform)| {
                        json!({"id": node.id, "name": node.name, "transform": transform})
                    })
                    .collect();
                json!({"count": chosen.len(), "objects": objects, "mixed": mixed})
            });
            return json!({"object": object, "multi": multi, "file": null});
        }
    }
    let file = session
        .selected_file()
        .map(|file| file_context(session, file));
    json!({"object": null, "file": file})
}

const MAX_FILES: usize = 4000;
const MAX_FILE_DEPTH: usize = 8;
/// How long a listing is reused before the disk is scanned again.
const LISTING_TTL: std::time::Duration = std::time::Duration::from_millis(1500);
const MAX_PREVIEW_TEXT: u64 = 32 * 1024;

/// Cached result of a resource scan.
pub(crate) struct FileListing {
    scanned: std::time::Instant,
    entries: Vec<Value>,
    truncated: bool,
}

fn scan(root: &Path) -> FileListing {
    fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<Value>, truncated: &mut bool) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
        entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
        for entry in entries {
            if out.len() >= MAX_FILES {
                *truncated = true;
                return;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            // Import settings are shown with their model.
            if name.starts_with('.') || name.ends_with(".aimport") {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let file_kind = crate::authoring::files::kind_in(root, &relative, kind.is_dir());
            if kind.is_dir() {
                out.push(json!({"path": relative, "dir": true, "size": 0, "kind": file_kind}));
                if depth < MAX_FILE_DEPTH {
                    walk(root, &path, depth + 1, out, truncated);
                } else {
                    *truncated = true;
                }
            } else if kind.is_file() {
                let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                out.push(json!({"path": relative, "dir": false, "size": size, "kind": file_kind}));
            }
        }
    }
    let mut entries = Vec::new();
    let mut truncated = false;
    walk(root, root, 0, &mut entries, &mut truncated);
    FileListing {
        scanned: std::time::Instant::now(),
        entries,
        truncated,
    }
}

/// Project resources (files and folders under the asset root) in name
/// order, bounded in count and depth; hidden entries and links are skipped.
/// The scan is cached briefly and refreshed after file operations.
pub fn files(session: &ProjectSession) -> Value {
    let (entries, truncated) = {
        let mut listing = session.file_listing();
        if listing
            .as_ref()
            .is_none_or(|listing| listing.scanned.elapsed() > LISTING_TTL)
        {
            *listing = Some(scan(session.root()));
        }
        let listing = listing.as_ref().expect("listing was just scanned");
        (listing.entries.clone(), listing.truncated)
    };
    json!({
        "root": "Assets",
        "entries": entries,
        "truncated": truncated,
        "selected": session.selected_file().map(|file| file.relative_path.to_string_lossy().replace('\\', "/")),
        "scene": session.path().and_then(|path| crate::authoring::files::under_root(session, path)),
        "dirty": session.is_dirty(),
    })
}

/// Inspector context of a selected resource: kind, size, and a text
/// preview of small text files.
fn file_context(session: &ProjectSession, file: &crate::shell::FileSelection) -> Value {
    let path = file.relative_path.to_string_lossy().replace('\\', "/");
    let kind = crate::authoring::files::kind_in(session.root(), &path, file.directory);
    let text = (matches!(kind, "script" | "shader" | "data" | "text" | "scene")
        && file.size <= MAX_PREVIEW_TEXT)
        .then(|| std::fs::read(session.root().join(&file.relative_path)).ok())
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    json!({
        "path": path,
        "size": file.size,
        "dir": file.directory,
        "kind": kind,
        "text": text,
        "uses": crate::authoring::files::references(session.project(), &path),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Select {
    id: Option<u32>,
    #[serde(default)]
    mode: Option<crate::shell::SelectMode>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectMany {
    ids: Vec<u32>,
    #[serde(default)]
    mode: Option<crate::shell::SelectMode>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct MaybeIds {
    #[serde(default)]
    ids: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paste {
    clip: axiom_project::ObjectClip,
    /// An object id, null for the scene root, or omitted: next to the originals.
    #[serde(default, deserialize_with = "present")]
    parent: Option<Option<u32>>,
}

/// Tell an absent field (None) from an explicit null (Some(None)).
fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<u32>>, D::Error> {
    Option::<u32>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DeleteObjects {
    #[serde(default)]
    id: Option<u32>,
    #[serde(default)]
    ids: Option<Vec<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reparent {
    id: u32,
    parent: Option<u32>,
    #[serde(default)]
    generation: Option<u64>,
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parent {
    #[serde(default)]
    parent: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditTransform {
    id: u32,
    transform: Transform,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditCamera {
    id: u32,
    settings: CameraSettings,
    main: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetCollider {
    id: u32,
    spec: BodySpec,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveCollider {
    id: u32,
    #[serde(default)]
    generation: Option<u64>,
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetScript {
    id: u32,
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewMaterial {
    id: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssignMaterial {
    id: u32,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditMaterial {
    name: String,
    material: SurfaceMaterial,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateScript {
    id: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptFavorite {
    path: String,
    favorite: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptSort {
    sort: crate::authoring::script_menu::Sort,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachScript {
    id: u32,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteScript {
    path: String,
    original: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddCollider {
    #[serde(default)]
    id: Option<u32>,
    #[serde(default)]
    ids: Option<Vec<u32>>,
    shape: axiom_game::ColliderShape,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePath {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateFolder {
    #[serde(default)]
    parent: String,
    name: String,
    #[serde(default)]
    unique: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateFile {
    #[serde(default)]
    parent: String,
    name: String,
    template: String,
    #[serde(default)]
    unique: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameFile {
    path: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveFile {
    path: String,
    #[serde(default)]
    to: String,
}

fn register_history(context: &mut PluginContext) -> Result<()> {
    let empty = json!({"type":"object","additionalProperties":false});
    let result = json!({"type":"object","properties":{"changed":{"type":"boolean"},"can_undo":{"type":"boolean"},"can_redo":{"type":"boolean"}}});
    let report = |session: &ProjectSession, changed: bool| json!({"changed": changed, "can_undo": session.can_undo(), "can_redo": session.can_redo()});
    context.command(
        "undo",
        "Undo the last project change (a gizmo drag is one step). Returns {changed, can_undo, can_redo}.",
        empty.clone(),
        result.clone(),
        move |services, _| {
            let session = session_mut(services)?;
            let changed = session.undo()?;
            Ok(report(session, changed))
        },
    )?;
    context.command(
        "redo",
        "Redo the last undone project change. Returns {changed, can_undo, can_redo}.",
        empty.clone(),
        result,
        move |services, _| {
            let session = session_mut(services)?;
            let changed = session.redo()?;
            Ok(report(session, changed))
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogLine {
    #[serde(default = "info")]
    level: crate::shell::LogLevel,
    text: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
}

fn info() -> crate::shell::LogLevel {
    crate::shell::LogLevel::Info
}

/// Console lines and counts by level.
pub fn console(session: &ProjectSession) -> Value {
    let (mut info, mut warning, mut error) = (0, 0, 0);
    let entries: Vec<_> = session
        .console()
        .inspect(|entry| match entry.level {
            crate::shell::LogLevel::Info => info += 1,
            crate::shell::LogLevel::Warning => warning += 1,
            crate::shell::LogLevel::Error => error += 1,
        })
        .collect();
    // The editor's own lines and errors in its language; what scripts print
    // stays as printed.
    let entries: Vec<Value> = entries
        .into_iter()
        .map(|entry| {
            let mut line = json!(entry);
            let printed = entry.source == "script" && entry.level == crate::shell::LogLevel::Info;
            if !printed {
                line["text"] = json!(crate::i18n::t(&entry.text));
            }
            line
        })
        .collect();
    json!({
        "entries": entries,
        "counts": {"info": info, "warning": warning, "error": error},
        "playing": session.is_playing(),
        "clear_on_play": session.clear_on_play(),
    })
}

fn register_console(context: &mut PluginContext) -> Result<()> {
    context.read_command(
        "console",
        "Editor console: {entries: [{seq, level (info|warning|error), source, text, path, line, time}], counts, playing}. Script print/debug output and errors appear here while the game plays.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _| Ok(console(session(services)?)),
    )?;
    context.command(
        "clear_console",
        "Remove all console lines.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _| {
            session_mut(services)?.clear_console();
            Ok(Value::Null)
        },
    )?;
    context.command(
        "console_settings",
        "Console options {clear_on_play}: clear the console when Play starts.",
        json!({"type":"object","properties":{"clear_on_play":{"type":"boolean"}},"required":["clear_on_play"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let on = input
                .get("clear_on_play")
                .and_then(Value::as_bool)
                .ok_or_else(|| Error("clear_on_play must be true or false".into()))?;
            session_mut(services)?.set_clear_on_play(on);
            Ok(Value::Null)
        },
    )?;
    context.command(
        "log",
        "Write a console line {level: info|warning|error, text, path?, line?} (source: plugin).",
        json!({"type":"object","properties":{"level":{"enum":["info","warning","error"]},"text":{"type":"string"},"path":{"type":["string","null"]},"line":{"type":["integer","null"]}},"required":["text"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let LogLine { level, text, path, line } = parse(input)?;
            session_mut(services)?.log(level, "plugin", text, path, line);
            Ok(Value::Null)
        },
    )?;
    context.command(
        "save",
        "Save the open scene, or the prefab that is open for editing, over its file (Ctrl+S). Fails for a scene that was never saved; the person uses Save As then.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _| {
            session_mut(services)?.save()?;
            Ok(Value::Null)
        },
    )?;
    register_window(context)
}

/// Commands the editor's window carries out after the handler: its reply
/// tells how it went.
fn register_window(context: &mut PluginContext) -> Result<()> {
    use crate::shell::WindowRequest;
    let empty = json!({"type":"object","additionalProperties":false});
    let state = json!({"type":"object","properties":{"playing":{"type":"boolean"}}});
    context.command(
        "play",
        "Start the game in the Game tab (the ▶ button); a game that runs goes on. A scene the editor was started with or request_open asked for is opened first. Returns {playing} or the error that kept it from starting. Errors of scripts appear in console. Control channel only.",
        empty.clone(),
        state.clone(),
        |services, _| {
            session_mut(services)?.ask_window(WindowRequest::Play)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "stop",
        "Stop the game; its changes to the scene are undone, as with the ▶ button. Returns {playing}. Control channel only.",
        empty,
        state,
        |services, _| {
            session_mut(services)?.ask_window(WindowRequest::Stop)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "new_project",
        "Create a project in a folder (File › New Project) and open it: path is absolute, the folder is missing or empty. Fails when the open scene has unsaved changes, unless discard_changes is true. Returns {root, scene}. Control channel only.",
        json!({"type":"object","properties":{"path":{"type":"string"},"discard_changes":{"type":"boolean"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object","properties":{"root":{"type":"string"},"scene":{"type":"string"}}}),
        |services, input| {
            let NewProject {
                path,
                discard_changes,
            } = parse(input)?;
            if !path.is_absolute() {
                return Err(Error(format!("{} is not an absolute path", path.display())));
            }
            let session = session_mut(services)?;
            if session.is_dirty() && !discard_changes {
                return Err(Error(
                    "the open scene has unsaved changes: save it or pass discard_changes".into(),
                ));
            }
            session.ask_window(WindowRequest::NewProject(path))?;
            Ok(Value::Null)
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewProject {
    path: std::path::PathBuf,
    #[serde(default)]
    discard_changes: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenScene {
    path: String,
    #[serde(default)]
    discard_changes: bool,
}

fn register_files(context: &mut PluginContext) -> Result<()> {
    use crate::authoring::files;
    let path_schema = |description: &str| json!({"type":"object","properties":{"path":{"type":"string","description":description}},"required":["path"],"additionalProperties":false});
    let path_out = json!({"type":"object","properties":{"path":{"type":"string"}}});
    context.command(
        "create_folder",
        "Create a folder {parent (\"\" = root), name, unique}; unique picks \"name 1\" etc. when taken. Returns {path}.",
        json!({"type":"object","properties":{"parent":{"type":"string"},"name":{"type":"string"},"unique":{"type":"boolean"}},"required":["name"],"additionalProperties":false}),
        path_out.clone(),
        |services, input| {
            let CreateFolder { parent, name, unique } = parse(input)?;
            let path = files::create_folder(session(services)?, &parent, &name, unique)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "create_file",
        "Create a file {parent, name, template: script (.rhai behaviour) | scene (empty .ascene) | material (.amat with default settings) | text, unique}. Returns {path}.",
        json!({"type":"object","properties":{"parent":{"type":"string"},"name":{"type":"string"},"template":{"enum":["script","scene","material","text"]},"unique":{"type":"boolean"}},"required":["name","template"],"additionalProperties":false}),
        path_out.clone(),
        |services, input| {
            let CreateFile { parent, name, template, unique } = parse(input)?;
            let path = files::create_file(session(services)?, &parent, &name, &template, unique)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "rename_file",
        "Rename a file or folder {path, name (with extension)}; references of the open scene follow. Returns {path}.",
        json!({"type":"object","properties":{"path":{"type":"string"},"name":{"type":"string"}},"required":["path","name"],"additionalProperties":false}),
        path_out.clone(),
        |services, input| {
            let RenameFile { path, name } = parse(input)?;
            let path = files::rename(session_mut(services)?, &path, &name)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "move_file",
        "Move a file or folder {path, to (folder, \"\" = root)}; references of the open scene follow. Returns {path}.",
        json!({"type":"object","properties":{"path":{"type":"string"},"to":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        path_out.clone(),
        |services, input| {
            let MoveFile { path, to } = parse(input)?;
            let path = files::move_to(session_mut(services)?, &path, &to)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "duplicate_file",
        "Copy a file or folder next to itself as \"name 1\". Returns {path}.",
        path_schema("resource to copy"),
        path_out,
        |services, input| {
            let FilePath { path } = parse(input)?;
            let path = files::duplicate(session(services)?, &path)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "request_delete_file",
        "Ask the editor to delete a file or folder; the user confirms in a dialog. Files used by the open scene are refused.",
        path_schema("resource to delete"),
        json!({"type":"null"}),
        |services, input| {
            let FilePath { path } = parse(input)?;
            let session = session_mut(services)?;
            files::prepare_delete(session, &path)?;
            session.request_delete_file(&path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "request_open",
        "Open a scene file (.ascene, .axiom.json) of the asset root. When the open scene has unsaved changes, the editor asks the user in its window first: the reply is then {opened: false, waiting: why} and the scene is not open yet. discard_changes: true (control channel only) opens it without asking. On the control channel the reply {opened: true, scene} comes when the scene is open; plugins get {opened: false} at once.",
        json!({"type":"object","properties":{"path":{"type":"string","description":"scene file"},"discard_changes":{"type":"boolean"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object","properties":{"opened":{"type":"boolean"},"scene":{"type":"string"},"waiting":{"type":"string"}},"required":["opened"]}),
        |services, input| {
            let OpenScene {
                path,
                discard_changes,
            } = parse(input)?;
            let waits = session_mut(services)?.request_open(&path, discard_changes)?;
            let mut reply = json!({"opened": false});
            if waits {
                reply["waiting"] = json!("the open scene has unsaved changes: the editor's window asks the user about them; save first or pass discard_changes");
            }
            Ok(reply)
        },
    )?;
    context.command(
        "reveal",
        "Show a resource in the OS file manager (\"\" = the asset root).",
        path_schema("resource"),
        json!({"type":"null"}),
        |services, input| {
            let FilePath { path } = parse(input)?;
            files::reveal(session(services)?, &path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "open_external",
        "Open a script, shader, image, model, audio, data or text file with the OS default application.",
        path_schema("resource"),
        json!({"type":"null"}),
        |services, input| {
            let FilePath { path } = parse(input)?;
            files::open_external(session(services)?, &path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "refresh_files",
        "Scan the asset root again now (the listing is otherwise refreshed every 1.5 s).",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _| {
            session(services)?.files_changed();
            Ok(Value::Null)
        },
    )
}

fn register_components(context: &mut PluginContext) -> Result<()> {
    let id = json!({"type":"object","properties":{"id":{"type":"integer","minimum":0}},"required":["id"],"additionalProperties":false});
    let empty = json!({"type":"object","additionalProperties":false});
    context.read_command(
        "object",
        "One object with name, parent, transform and its camera, collider, script and material components.",
        id,
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            object(session(services)?, id)
        },
    )?;
    context.read_command(
        "inspect",
        "Inspector context: {object} for the selected object or {file} for the selected resource.",
        empty.clone(),
        json!({"type":"object"}),
        |services, _| Ok(inspect(session(services)?)),
    )?;
    context.read_command(
        "files",
        "Project resources under the asset root: {root, entries: [{path, dir, size, kind}], truncated, selected, scene (open scene path or null), dirty}. kind: folder, scene, script, shader, image, model, audio, data, text, file.",
        empty,
        json!({"type":"object"}),
        |services, _| Ok(files(session(services)?)),
    )?;
    context.command(
        "select_file",
        "Select a file or folder by path relative to the asset root (clears object selection).",
        json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let FilePath { path } = parse(input)?;
            session_mut(services)?.select_file(Path::new(&path))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_transforms",
        "Set several objects' local transforms in one undo step: {transforms: [{id, transform}]}.",
        json!({"type":"object","properties":{"transforms":{"type":"array","maxItems":16384,"items":{"type":"object"}}},"required":["transforms"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Item {
                id: u32,
                transform: Transform,
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                transforms: Vec<Item>,
            }
            let Input { transforms } = parse(input)?;
            session_mut(services)?.edit_transforms(
                transforms.into_iter().map(|item| (item.id, item.transform)).collect(),
            )?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "edit_selected",
        "Change the local transforms of all selected objects in one undo step: {field translation|rotation|scale, axis 0..2, value (radians for rotation), keep_proportions (scale: the other axes change by the same factor)}, or {reset: true}.",
        json!({"type":"object","properties":{"field":{"enum":["translation","rotation","scale"]},"axis":{"type":"integer","minimum":0,"maximum":2},"value":{"type":"number"},"keep_proportions":{"type":"boolean"},"reset":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(default, deny_unknown_fields)]
            #[derive(Default)]
            struct Input {
                field: String,
                axis: usize,
                value: Option<f32>,
                keep_proportions: bool,
                reset: bool,
            }
            let input: Input = parse(input)?;
            let value = input.value.filter(|value| value.is_finite());
            if !input.reset && (value.is_none() || input.axis > 2) {
                return Err(Error("expected an axis from 0 to 2 and a number".into()));
            }
            let (axis, value) = (input.axis, value.unwrap_or_default());
            let session = session_mut(services)?;
            let mut items = Vec::new();
            for (node, mut transform) in session.selected_transforms() {
                match input.field.as_str() {
                    _ if input.reset => transform = Transform::default(),
                    "translation" => transform.translation[axis] = value,
                    "rotation" => transform.rotation[axis] = value,
                    "scale" => {
                        let sized = |value: f32| {
                            value.abs().clamp(0.001, 1000.0).copysign(value)
                        };
                        let factor = sized(value) / sized(transform.scale[axis]);
                        if input.keep_proportions {
                            transform.scale = transform.scale.map(|size| sized(size * factor));
                        }
                        transform.scale[axis] = sized(value);
                    }
                    other => return Err(Error(format!("unknown field {other:?}"))),
                }
                items.push((node.id, transform));
            }
            session.edit_transforms(items)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_transform",
        "Set an object's local transform {translation, rotation (radians), scale}.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"transform":{"type":"object"}},"required":["id","transform"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EditTransform { id, transform } = parse(input)?;
            let session = session_mut(services)?;
            let name = session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.name.clone())
                .ok_or_else(|| Error(format!("no object {id}")))?;
            session.edit_node(id, name, transform)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "edit_camera",
        "Edit a camera component {settings: {fov_degrees 1..179, front_fov_degrees (of what is drawn over the world; none: the same), near (0.1) and far (2000) metres between which it sees, orthographic (null; else metres from the middle to the upper edge of the picture, everything in its size), clear skybox|solid_color, background [r,g,b] 0..1 (linear)}, main} of an object. With clear skybox the camera draws its object's Skybox component (or the default gradient sky).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":"object"},"main":{"type":"boolean"}},"required":["id","settings","main"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EditCamera { id, settings, main } = parse(input)?;
            session_mut(services)?.edit_camera(id, settings, main)?;
            Ok(Value::Null)
        },
    )?;
    let lighting_schema = json!({"type":"object","properties":{
        "directional":{"type":"object","properties":{"direction":{"type":"array"},"color":{"type":"array"},"intensity":{"type":"number"}}},
        "environment":{"type":"object","properties":{"enabled":{"type":"boolean"},"intensity":{"type":"number"},"rotation_degrees":{"type":"number"},"occlusion":{"type":"number"},"reflections":{"enum":["off","low","medium","high"]},"source":{"enum":["sky","studio"]}}},
        "post":{"type":"object","properties":{"enabled":{"type":"boolean"},"bloom":{"type":"boolean"},"exposure_ev":{"type":"number"},"threshold":{"type":"number"},"strength":{"type":"number"}}},
        "fog":{"type":"object","properties":{"enabled":{"type":"boolean"},"kind":{"enum":["linear","exponential","exponential_squared"]},"color":{"type":"array"},"density":{"type":"number"},"start":{"type":"number"},"end":{"type":"number"}}},
        "shadows":{"type":"boolean"},"local_lights":{"type":"boolean"},"normal_mapping":{"type":"boolean"},"antialiasing":{"enum":[0,2,4,8]}}});
    context.read_command(
        "lighting",
        "Scene lighting: the sun (directional: direction toward the light, linear color 0..1, intensity 0..32), environment (light from all around and reflections; source: sky, what the main camera shows behind the scene, or studio, a room with three lamps), post-processing (exposure, bloom), fog (meshes and particles go over into its linear color with the distance: linear from start to end metres, exponential kinds by density 0..1), shadows, local lights, normal mapping and antialiasing (samples of each pixel at the edges).",
        json!({"type":"object","additionalProperties":false}),
        lighting_schema.clone(),
        |services, _| {
            serde_json::to_value(session(services)?.project().lighting_settings())
                .map_err(|error| Error(error.to_string()))
        },
    )?;
    context.read_command(
        "project_settings",
        "Project Settings (ProjectSettings.json in the asset root): {settings: {version, product_name, window: {width, height, fullscreen}, input: [{name, negative: [key], positive: [key]}], build: {development, sound, run_after}, network: {enabled: scripts may talk to other computers}, script_memory_mb: most MiB of the lists and meshes of scripts, script_operations: most operations of one call of a script, audio_voices: most sounds at once}, keys: bindable key names, playing, error (an invalid file; settings are then the defaults)}.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _| {
            let session = session(services)?;
            let (settings, error) = match session.project_settings() {
                Ok(settings) => (settings, None),
                Err(error) => (axiom_project::ProjectSettings::default(), Some(error.0)),
            };
            Ok(json!({
                "settings": settings,
                "keys": axiom_project::KEY_NAMES
                    .iter()
                    .chain(axiom_project::PAD_NAMES.iter())
                    .collect::<Vec<_>>(),
                "playing": session.is_playing(),
                "error": error,
            }))
        },
    )?;
    context.command(
        "set_project_settings",
        "Validate and save Project Settings (the whole settings object, as returned by project_settings). Input actions apply at the next Play and in built games.",
        json!({"type":"object","properties":{"settings":{"type":"object"}},"required":["settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                settings: axiom_project::ProjectSettings,
            }
            let Input { settings } = parse(input)?;
            session_mut(services)?.set_project_settings(settings)?;
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "lighting_overview",
        "The Lighting window's context: {settings (as lighting), lights: [{id, name, kind, ignored, selected}], from_objects (light objects drive the scene; otherwise the default sun in settings.directional is used)}.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _| {
            let session = session(services)?;
            let project = session.project();
            let ignored = project
                .resolved_lights()
                .map(|lights| lights.ignored)
                .unwrap_or_default();
            let lights: Vec<Value> = project
                .scene
                .nodes
                .iter()
                .filter_map(|node| {
                    let light = project.lights.components.get(&node.id)?;
                    Some(json!({
                        "id": node.id,
                        "name": node.name,
                        "kind": light.kind,
                        "intensity": light.intensity,
                        "ignored": ignored.contains(&node.id),
                        "selected": session.selection().contains(&node.id),
                    }))
                })
                .collect();
            Ok(json!({
                "settings": project.lighting_settings(),
                "from_objects": !lights.is_empty(),
                "lights": lights,
            }))
        },
    )?;
    context.command(
        "set_lighting",
        "Replace the scene lighting settings (all fields, as returned by lighting); validated and undoable.",
        lighting_schema,
        json!({"type":"null"}),
        |services, input| {
            let settings: axiom_project::LightingSettings = parse(input)?;
            session_mut(services)?.set_lighting(settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "edit_light",
        "Edit an object's Light component: settings {kind: directional|point|spot, color [r,g,b] 0..1, intensity (sun 0..32, others 0..128), range 0.1..1000, spot_angle 4..178 (full cone, degrees), shadows (sun; point and spot lights cast none), shadow_distance 5..1000 metres from the camera (default 80)}. The light shines along the object's -Z axis.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":"object"}},"required":["id","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct EditLight {
                id: u32,
                settings: axiom_project::LightSettings,
            }
            let EditLight { id, settings } = parse(input)?;
            session_mut(services)?.edit_light(id, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_object",
        "Create an object and select it: type empty, camera, directional_light, point_light, spot_light, audio_source, particle_system, event_system (an EventSystem with its Standalone Input Module; one per scene), canvas (a screen Canvas with Rect Transform, Canvas Scaler and Graphic Raycaster, plus an EventSystem object when the scene has none), a ready element of the interface with all its parts linked: text, image, button, toggle, slider, scrollbar, scroll_view, dropdown, input_field, panel (in the parent when it is on a canvas, else on the first canvas, else on a new one), cube, sphere, cylinder, capsule, plane, quad or circle; optional parent id; optional at [x, y, z]: a point of the world (cameras and lamps are put above it), or for a child its place in the parent. Without at: the middle of the world. Returns {id}.",
        json!({"type":"object","properties":{"type":{"type":"string"},"parent":{"type":["integer","null"]},"at":{"type":["array","null"],"items":{"type":"number"},"minItems":3,"maxItems":3}},"required":["type"],"additionalProperties":false}),
        json!({"type":"object","properties":{"id":{"type":"integer"}}}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct AddObject {
                #[serde(rename = "type")]
                kind: String,
                #[serde(default)]
                parent: Option<u32>,
                #[serde(default)]
                at: Option<[f32; 3]>,
            }
            let AddObject { kind, parent, at } = parse(input)?;
            let kind = crate::object_catalog::ObjectType::parse(&kind)
                .ok_or_else(|| Error(format!("unknown object type {kind}")))?;
            let session = session_mut(services)?;
            let request = crate::object_catalog::AddRequest {
                parent,
                generation: session.document_generation(),
            };
            let id = session.add_object_at(request, kind, at)?;
            Ok(json!({ "id": id }))
        },
    )?;
    context.command(
        "frame_object",
        "Show an object with its children whole in the Scene view (F, or a double click in the Hierarchy) and select it. Objects of the interface have no place in the scene: they are only selected.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            session.request_frame(id)?;
            session.select(Some(id))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "bring_files",
        "Copy files and folders from outside of the project, as when they are dropped on the window: into folder (a folder of the project), or models into Models/ and, imported, to the point at [x, y, z] of the scene. Nothing is overwritten; files a .gltf or an .obj needs come along. The work goes on in the background, the Console tells its end. Control channel only.",
        json!({"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"minItems":1},"folder":{"type":"string"},"at":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3}},"required":["paths"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            use crate::authoring::bring::{start, Place};
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Bring {
                paths: Vec<std::path::PathBuf>,
                #[serde(default)]
                folder: Option<String>,
                #[serde(default)]
                at: Option<[f32; 3]>,
            }
            let Bring { paths, folder, at } = parse(input)?;
            let session = session_mut(services)?;
            if !session.hears_control() {
                return Err(Error(
                    "only the editor's control channel (--control-stdio) can do this".into(),
                ));
            }
            let place = match (folder, at) {
                (Some(folder), None) => Place::Folder(folder),
                (None, Some(at)) if at.iter().all(|v| v.is_finite()) => Place::Scene(at),
                _ => return Err(Error("name a folder or a point of the scene (at)".into())),
            };
            start(session, paths, place)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_collider",
        "Add or replace an object's collider; spec is {node, half_extents, shape, collision, dynamic, physics?: {mass, gravity_scale, damping, friction (0..100), bounciness (0..1), friction_combine and bounce_combine (average, minimum, multiply, maximum; old for scenes saved before there was a choice), rotate, trigger}}.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"spec":{"type":"object"}},"required":["id","spec"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let SetCollider { id, spec } = parse(input)?;
            session_mut(services)?.set_collider(id, spec)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_collider",
        "Remove an object's collider; pass generation/revision from project_session.object to reject stale edits.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"generation":{"type":"integer"},"revision":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let RemoveCollider {
                id,
                generation,
                revision,
            } = parse(input)?;
            let session = session_mut(services)?;
            let generation = generation.unwrap_or(session.document_generation());
            let revision = revision.unwrap_or(session.revision());
            session.remove_collider(id, generation, revision)?;
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "script",
        "Script section context: components [{slot, path, enabled, source, error, info {fields [{name, kind number|integer|toggle|text|vector|color|object|asset|choice|slider, default, min, max, options, asset}], order, functions, handlers}, info_error, values {field: value}, set [fields set on this object]}], path/source of the first script, scripts (project .rhai files), objects [{id, name}], assets [{path, kind}] (when a script has asset fields), data_assets [{path, script}] (when a script has data fields), attach_blocked, selection.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            script(session(services)?, id)
        },
    )?;
    context.read_command(
        "audio",
        "Audio section context: the object's Audio Source {clip, volume, pitch, loop, play_on_start, spatial, range} or null, audio files in the project, and whether its clip is being previewed.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            audio(session(services)?, id)
        },
    )?;
    context.read_command(
        "audio_effects",
        "Audio components section context: {id, effects: {listener, reverb_zone {min_distance, max_distance, room, decay_time, damping}, chorus {dry, wet, delay_ms, rate, depth}, distortion {level}, echo {delay_ms, decay, dry, wet}, high_pass {cutoff, resonance}, low_pass {cutoff, resonance}, reverb {dry, room, decay_time, damping}} (absent components omitted), source (has an Audio Source), listener_elsewhere (name of another object with the Audio Listener or null), playing}.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            audio_effects(session(services)?, id)
        },
    )?;
    context.read_command(
        "build_status",
        "Build Settings panel context: {settings: {development, sound, run_after}, product_name, window: {width, height, fullscreen} (the player window), building, seconds (of the running build), last: {ok, path, error, seconds, launched} or null, available (a builder is installed)}.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _input| {
            let available = services
                .get::<crate::system_builder::BuilderDriver>()
                .is_some();
            let session = session(services)?;
            let settings = session.project_settings()?;
            let (running, last) = session.build_status();
            Ok(json!({
                "settings": settings.build,
                "product_name": settings.product_name,
                "window": settings.window,
                "network": settings.network,
                "script_memory_mb": settings.script_memory_mb,
                "script_operations": settings.script_operations,
                "audio_voices": settings.audio_voices,
                "sound_volumes": settings.sound_volumes,
                "building": running.is_some(),
                "seconds": running,
                "last": last,
                "available": available,
            }))
        },
    )?;
    context.command(
        "build",
        "Build the game into the engine's builds folder in the background, with the Build Settings of ProjectSettings.json (development, sound). run: start the game when the build succeeds. A scene the editor was started with or request_open asked for is opened first (control channel); without objects in the scene it is an error. Progress and the result are in build_status and the Console, with warnings where scripts put paths of files together.",
        json!({"type":"object","properties":{"run":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Build {
                #[serde(default)]
                run: bool,
            }
            let Build { run } = parse(input)?;
            // The control channel may ask before the scene is open: the
            // window opens it first.
            if session(services)?.hears_control() {
                let request = crate::shell::WindowRequest::Build(run);
                session_mut(services)?.ask_window(request)?;
                return Ok(Value::Null);
            }
            build(services, run)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "open_build_folder",
        "Show the folder of the last successful build in the OS file manager.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _input| {
            let session = session(services)?;
            let folder = session
                .build_status()
                .1
                .and_then(|last| last.path.as_deref())
                .and_then(|path| std::path::Path::new(path).parent())
                .filter(|folder| folder.is_dir())
                .ok_or_else(|| Error("no build yet".into()))?
                .to_path_buf();
            crate::authoring::files::show_folder(&folder)?;
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "profiler",
        "Profiler panel context: {recording, count, latest: {frame_ms, game_ms, ticks, playing, submitted, visible, draw_calls, shadow_draw_calls, cull_ms, encode_ms, gpu_ms, particles}, average: {frame_ms, fps, game_ms, draw_calls}, max: {frame_ms, game_ms}, frame_ms: [..], game_ms: [..], scene: {objects, scripts, bodies, lights, particle_systems, audio_sources}}. Samples are editor frames (last 300).",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _input| {
            let session = session(services)?;
            let project = session.project();
            let mut report = session.profiler().report();
            report["scene"] = json!({
                "objects": project.objects().count(),
                "scripts": project.scripts.len(),
                "bodies": project.rules.as_ref().map_or(0, |rules| rules.bodies.len()),
                "lights": project.lights.components.len(),
                "particle_systems": project.particles.components.len(),
                "audio_sources": project.audio.components.len(),
            });
            Ok(report)
        },
    )?;
    context.command(
        "profiler_settings",
        "Pause or resume recording profiler samples: {recording}.",
        json!({"type":"object","properties":{"recording":{"type":"boolean"}},"required":["recording"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Recording {
                recording: bool,
            }
            let Recording { recording } = parse(input)?;
            session_mut(services)?
                .profiler_mut()
                .set_recording(recording);
            Ok(Value::Null)
        },
    )?;
    context.command(
        "clear_profiler",
        "Drop the recorded profiler samples.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _input| {
            session_mut(services)?.profiler_mut().clear();
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "add_object_target",
        "Add Object window context: {open, parent (id or null), parent_name, at (where the Scene view looks, or the middle of the parent), generation}. Create with add_object {type, parent, at}, then close with close_add_object.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object"}),
        |services, _input| {
            let session = session(services)?;
            let target = session.catalog_target();
            let parent = target.and_then(|target| target.parent);
            let parent_name = parent.and_then(|id| {
                session
                    .project()
                    .scene
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
                    .map(|node| node.name.clone())
            });
            Ok(json!({
                "open": target.is_some(),
                "parent": parent,
                "parent_name": parent_name,
                "at": match parent {
                    Some(_) => [0.0; 3],
                    None => session.view_point(),
                },
                "generation": session.document_generation(),
            }))
        },
    )?;
    context.command(
        "close_add_object",
        "Close the Add Object window.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _input| {
            session_mut(services)?.set_catalog_target(None);
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "particles",
        "Particle section context: {id, settings: {shape billboard|cube|sphere, rate, burst, lifetime, speed, spread_degrees, gravity, size [start,end], color_start, color_end, brightness, max_particles, looping, play_on_start, world_space, texture, soft_edges, blend alpha|additive} or null, selection, images (PNG/JPEG files of the project)}.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            particles(session(services)?, id)
        },
    )?;
    context.command(
        "add_particles",
        "Add a Particle System with default settings to an object (undoable). Scripts control it with ctx.play_particles = true, ctx.stop_particles = true and ctx.emit_particles = N.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            session.add_repeatable(&[id], Repeatable::Particles, |session, id| {
                session.set_particles(id, Some(Default::default()))
            })?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_particles",
        "Replace an object's Particle System settings (all fields optional, defaults otherwise): shape billboard|cube|sphere, rate 0..1000/s, burst 0..2000, lifetime 0.05..30 s, speed 0..100, spread_degrees 0..180 around local +Y, gravity -10..10, size [start, end] 0..10, color_start/color_end RGBA 0..1, brightness 0..20 (unlit glow), max_particles 1..2000, looping, play_on_start, world_space, texture (project image of a billboard, empty: none), soft_edges (billboards without an image: round points fading to the edge, otherwise squares), blend alpha|additive (light). The alpha of the colours is the opacity. Validated and undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":"object"}},"required":["id","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SetParticles {
                id: u32,
                settings: axiom_project::ParticleSettings,
            }
            let SetParticles { id, settings } = parse(input)?;
            session_mut(services)?.set_particles(id, Some(settings))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_particles",
        "Remove an object's Particle System (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            session_mut(services)?.set_particles(id, None)?;
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "animator",
        "Animator section context: {id, settings: {clips: [.aanim paths], clip (start index), play_on_start, looping, speed, layers: [{name, bones: [names or paths], weight 0..1, additive, looping, clip (start index or null)}]} or null, clips: [{path, name, duration, channels, retargeted (made for another humanoid skeleton and retargeted), mapped (bones it drives then), missing (channels without a bone), dropped (what a retargeted clip loses and why, or null)} or {path, error}], available: [.aanim files], avatars: [.aavatar files], controllers: [.acontroller files], bones: [paths of the objects under it; only with root_motion], preview: clip index or null, playing, selection}.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            animator(session(services)?, id)
        },
    )?;
    context.command(
        "add_animator",
        "Add an Animator to an object (undoable), with the .aanim clips of the model under it. Imported glTF models get one on their root automatically. Scripts on the object (or a child) switch clips with ctx.play_animation = \"Name\" or, over some seconds, ctx.play_animation(\"Name\", 0.2), and stop with ctx.stop_animation = true.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            if session.project().animators.components.contains_key(&id) {
                return Ok(Value::Null);
            }
            let (clips, avatar) = default_clips(session, id);
            let settings = axiom_project::AnimatorSettings {
                clips,
                avatar,
                ..Default::default()
            };
            session.set_animator(id, Some(settings))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_animator",
        "Replace an object's Animator settings: clips (list of .aanim paths under the project), clip (index played on start), play_on_start, looping, speed (-10..10; negative plays backwards), avatar (an .aavatar file or null: how the skeleton stands in rest and which bone is which part of a body; see edit_avatar), controller (an .acontroller file or null: the graph of states that says which clips play; see animator_graph), root_motion (steps and turns of the clips move the object, through its Character Controller when it has one; false by default), root_bone (the bone whose way that is, by path or name; null: the topmost that travels of the hips and what is above them). Clips animate the object's children by name path (Armature/Hips/...). Validated and undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":"object"}},"required":["id","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SetAnimator {
                id: u32,
                settings: axiom_project::AnimatorSettings,
            }
            let SetAnimator { id, settings } = parse(input)?;
            session_mut(services)?.set_animator(id, Some(settings))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_animator",
        "Remove an object's Animator (undoable); its model stays in its rest pose.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            session_mut(services)?.set_animator(id, None)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "preview_animator",
        "Play clip `clip` (index into the Animator's clips) of an object's Animator in the Scene view in Edit mode, or stop the preview with clip null (nothing is saved).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"clip":{"type":["integer","null"]}},"required":["id","clip"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Preview {
                id: u32,
                clip: Option<usize>,
            }
            let Preview { id, clip } = parse(input)?;
            session_mut(services)?.set_animator_preview(clip.map(|clip| (id, clip)))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "restart_particles",
        "Start the Scene view's particle preview over (edit mode only; nothing is saved).",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"null"}),
        |services, _input| {
            session_mut(services)?.restart_particles();
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_audio",
        "Add an Audio Source to an object, optionally with a clip (wav, ogg, mp3 or flac relative to the asset root). Scripts play it with ctx.play_sound = true and stop it with ctx.stop_sound = true.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"clip":{"type":["string","null"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct AddAudio {
                id: u32,
                #[serde(default)]
                clip: Option<String>,
            }
            let AddAudio { id, clip } = parse(input)?;
            let session = session_mut(services)?;
            session.add_repeatable(&[id], Repeatable::Audio, |session, id| {
                session.set_audio(
                    id,
                    Some(axiom_project::AudioSourceSettings {
                        clip: clip.clone(),
                        ..Default::default()
                    }),
                )
            })?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_audio",
        "Replace an object's Audio Source settings {clip, volume 0..1, pitch 0.1..3, loop, play_on_start, spatial, range 0.1..1000, group (sounds, music, voice or another name: its volume is that of ProjectSettings sound_volumes or what the player chose)}; validated and undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":"object"}},"required":["id","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SetAudio {
                id: u32,
                settings: axiom_project::AudioSourceSettings,
            }
            let SetAudio { id, settings } = parse(input)?;
            session_mut(services)?.set_audio(id, Some(settings))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_audio_effects",
        "Replace an object's Audio Listener, Reverb Zone and audio filters with `effects` (the audio_effects shape; {} removes them); validated, one listener per scene, undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"effects":{"type":"object"}},"required":["id","effects"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SetEffects {
                id: u32,
                effects: axiom_project::AudioEffectSettings,
            }
            let SetEffects { id, effects } = parse(input)?;
            session_mut(services)?.set_audio_effects(id, effects)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_audio_component",
        "Add an audio component with default settings to the given objects (default: the selection): kind is listener, reverb_zone, chorus, distortion, echo, high_pass, low_pass or reverb. One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Add {
                kind: String,
                #[serde(default)]
                ids: Option<Vec<u32>>,
            }
            let Add { kind, ids } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            session.set_audio_component(&ids, &kind, true)?;
            Ok(Value::Null)
        },
    )?;
    for kind in axiom_project::EffectKind::ALL {
        context.read_command(
            kind.name(),
            "Effect section context: {id, kind, settings (the component's settings, or null when the object has none), selection (selected ids with this component), images (the project files the section picks: PNG/JPEG images for projectors, billboards, sprite shapes, terrains and tilemaps; .avi/.gif clips for video_player; .uxml documents for ui_document), playing}. sprite_renderer adds image_size ([w, h] pixels or null); skybox, flare_layer and streaming_controller add is_camera and clear (the camera's clear flags); lod_group adds objects (the object and its descendants) and light_anchor objects (all) and is_light; tilemap and tilemap_renderer add grid ({id, name} of the parent Grid or null), brush (paint, erase or null: the Scene view's tile brush on this object) and has_renderer; video_player adds clip_info ({width, height, frames, duration} or {error}) and has_mesh; playable_director adds objects [{id, name}], clips {object id: [animation clip names]} and sources (objects with an Audio Source). See set_effect for the settings of each kind.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                effect(session(services)?, id, kind)
            },
        )?;
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct EffectInput {
        kind: String,
        #[serde(default)]
        id: Option<u32>,
        #[serde(default)]
        ids: Option<Vec<u32>>,
        #[serde(default)]
        settings: Option<Value>,
    }
    fn effect_kind(name: &str) -> Result<axiom_project::EffectKind> {
        axiom_project::EffectKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown effect {name}: use {}",
                axiom_project::EffectKind::ALL
                    .iter()
                    .map(|kind| kind.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
    }
    context.command(
        "set_effect",
        "Replace an effect component's settings (undoable). kind: halo {color, size, brightness}; lens_flare {color, brightness, directional}; line_renderer {points [[x,y,z]…] 2..256, world_space, looped, width [start,end], color_start, color_end, brightness, blend alpha|additive, soft_edges}; trail_renderer {time, min_vertex_distance, width, color_start, color_end, brightness, blend, soft_edges, emitting}; projector {orthographic, fov, size, aspect, near, far, color, brightness, blend multiply|additive|alpha, shape disc|square|texture, texture (project image path), falloff}; visual_effect {capacity ≤131072, rate, burst, looping, play_on_start, shape point|sphere|cone|box, radius, angle, box_size, lifetime [min,max], speed [min,max], gravity [x,y,z], drag, turbulence, frequency, swirl, color_start, color_end, brightness, size [start,end], world_space, blend}; tilemap {palette [{image, columns, rows, index, color}] ≤256, tiles [[x, y, palette index]] ≤65536, color, anchor [x, y] 0..1, brush (palette index painted)}; tilemap_renderer {mode chunk|individual, order_in_layer, mask_interaction none|visible_inside_mask|visible_outside_mask}; video_player {clip (.avi Motion JPEG or .gif), play_on_awake, looping, playback_speed 0..10, render_mode material_override|camera_far_plane|camera_near_plane|api_only, aspect stretch|fit_inside|fit_outside, alpha}; playable_director {play_on_awake, wrap hold|loop|none, initial_time, tracks [{kind activation|animation|audio|signal, name, target (object id or null), muted, clips [{start, duration, name}]}] ≤32 with ≤64 clips each}; ui_document {source (.uxml), sort_order, scale_mode constant_pixel_size|scale_with_screen_size, reference_resolution [w, h], scale}; flare_layer {}; lod_group {size, levels [{height 0..1 (falling), renderers [ids]}] 1..8}; light_anchor {target (id or null), yaw, pitch -90..90, roll, distance}; light_probe_group {probes [[x,y,z]] ≤4096}; light_probe_proxy_volume {bounding_box automatic_local|automatic_world|custom, size, origin, resolution [x,y,z] 1..32, refresh automatic|every_frame|via_scripting, quality normal|low}; occlusion_area {size, center, view_volume}; occlusion_portal {open}; reflection_probe {mode baked|custom|realtime, importance, intensity, box_projection, blend_distance, size, offset, resolution (power of two 16..2048), hdr, shadow_distance, near, far, custom (image)}; skybox {mode gradient|panorama, top, horizon, bottom, image, tint, exposure 0..8, rotation}; sorting_group {order_in_layer, sort_at_root}; sprite_renderer {image, color, flip [x, y], draw_mode simple|tiled, size [w, h] (0: the image's pixels over pixels_per_unit), pixels_per_unit, pivot [x, y] 0..1, order_in_layer, mask_interaction}; streaming_controller {mip_bias -3..3, preload}; decal_projector {image, color, size [w, h, depth], pivot [x, y, z], tiling, offset, opacity, draw_distance}; canvas_renderer {cull_transparent_mesh}; text_mesh {text (lines split by \\n), size (height of a line in metres), color, alignment upper_left|upper_center|upper_right|middle_left|middle_center|middle_right|lower_left|lower_center|lower_right (the point of the text at the object), line_spacing, order_in_layer}. Omitted fields take their defaults; colours are 0..1.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_effect(id, effect_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_effect",
        "Add an effect component with default settings to the given objects (default: the selection): kind is halo, lens_flare, line_renderer, trail_renderer, projector, visual_effect, billboard_renderer, sprite_shape_renderer, sprite_mask, particle_system_force_field, wind_zone, grid, volume, terrain (generates its mesh; beside another mesh it is on a hidden node; one on an object), tilemap (adds its Tilemap Renderer too), tilemap_renderer (adds the Tilemap it draws), video_player, playable_director, ui_document, flare_layer, lod_group, light_anchor (moves its light around the target), light_probe_group, light_probe_proxy_volume, occlusion_area, occlusion_portal, reflection_probe, skybox, sorting_group, sprite_renderer, streaming_controller, decal_projector, canvas_renderer or text_mesh (a text in the world, without a Canvas). One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            let kind = effect_kind(&kind)?;
            // An object has one Terrain.
            let repeatable = Repeatable::effect(kind).filter(|_| kind != axiom_project::EffectKind::Terrain);
            match repeatable {
                Some(repeatable) => session
                    .add_repeatable(&ids, repeatable, |session, id| session.add_effect(&[id], kind))?,
                None => session.add_effect(&ids, kind)?,
            }
            Ok(Value::Null)
        },
    )?;
    for (name, doc) in [
        ("add_camera", "Give objects (default: the selection) a Camera (Add Component › Rendering › Camera); the first becomes the main camera if there is none. One undo step."),
        ("add_light", "Give objects (default: the selection) a point Light (Add Component › Rendering › Light); edit it with edit_light. One undo step."),
    ] {
        context.command(
            name,
            doc,
            json!({"type":"object","properties":{"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"additionalProperties":false}),
            json!({"type":"null"}),
            move |services, input| {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Ids {
                    #[serde(default)]
                    ids: Option<Vec<u32>>,
                }
                let Ids { ids } = parse(input)?;
                let session = session_mut(services)?;
                let ids = ids.unwrap_or_else(|| session.selection().to_vec());
                if name == "add_camera" {
                    session.add_camera(&ids)?;
                } else {
                    session.add_repeatable(&ids, Repeatable::Light, |session, id| {
                        session.add_light(&[id])
                    })?;
                }
                Ok(Value::Null)
            },
        )?;
    }
    for (name, doc) in [
        ("remove_camera", "Remove an object's Camera (undoable)."),
        ("remove_light", "Remove an object's Light (undoable)."),
    ] {
        context.command(
            name,
            doc,
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"null"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                let session = session_mut(services)?;
                if name == "remove_camera" {
                    session.remove_camera(id)?;
                } else {
                    session.remove_light(id)?;
                }
                Ok(Value::Null)
            },
        )?;
    }
    context.command(
        "remove_effect",
        "Remove an effect component (see add_effect) from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_effect(id, effect_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "tilemap_brush",
        "Turn the Scene view's tile brush on for the Tilemap on id (mode paint: clicks and drags paint its brush tile; erase: they clear cells) or off (mode off). Not undoable itself; each stroke undoes as one step.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"mode":{"enum":["paint","erase","off"]}},"required":["id","mode"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            struct Brush {
                id: u32,
                mode: String,
            }
            let Brush { id, mode } = parse(input)?;
            let brush = match mode.as_str() {
                "paint" => Some(crate::shell::TileBrush { id, erase: false }),
                "erase" => Some(crate::shell::TileBrush { id, erase: true }),
                "off" => None,
                other => return Err(Error(format!("unknown brush mode {other}"))),
            };
            session_mut(services)?.set_tile_brush(brush)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "paint_tiles",
        "Paint the Tilemap's brush tile into cells [[x, y]…] (≤4096) of the Tilemap on id, or erase them (erase true). One undo step.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"cells":{"type":"array","maxItems":4096,"items":{"type":"array","items":{"type":"integer"},"minItems":2,"maxItems":2}},"erase":{"type":"boolean"}},"required":["id","cells"],"additionalProperties":false}),
        json!({"type":"boolean"}),
        |services, input| {
            #[derive(Deserialize)]
            struct Paint {
                id: u32,
                cells: Vec<[i32; 2]>,
                #[serde(default)]
                erase: bool,
            }
            let Paint { id, cells, erase } = parse(input)?;
            Ok(json!(session_mut(services)?.paint_tiles(id, &cells, erase)?))
        },
    )?;
    context.command(
        "create_ui_document",
        "Write a starter UI Toolkit document (UI/Document.uxml with its .uss: a panel with a title, a score label, a health bar, a Start button and a Sound toggle) and set it as the source of the UI Document on id (undoable). Returns the new .uxml path.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"string"}),
        |services, input| {
            let Id { id } = parse(input)?;
            Ok(json!(session_mut(services)?.create_ui_document(id)?))
        },
    )?;
    for kind in axiom_project::EventComponentKind::ALL {
        context.read_command(
            kind.name(),
            "Event component section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], actions (input action names), functions {object id: [script functions taking (ctx, event)]} (Event Trigger only), has_camera, event_system {id, name, module} or null, playing}. See set_event_component for the settings.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                event_component(session(services)?, id, kind)
            },
        )?;
    }
    for kind in axiom_project::UiComponentKind::ALL {
        context.read_command(
            kind.name(),
            "Layout and UI section context: {id, kind, settings (or null without the component), selection, canvas {id, render_mode, is_self} or null (the canvas the object is under), screen (reference size used), rect {size (canvas units), screen [x, y, w, h] pixels} laid out for that screen, driven_by (the parent's layout group) or null, playing}; the UI tab's graphics and controls (image … input_field) also get objects [{id, name}], images (project .png/.jpg) and functions {object id: [two-parameter script functions]}.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                ui_component(session(services)?, id, kind)
            },
        )?;
    }
    fn ui_kind(name: &str) -> Result<axiom_project::UiComponentKind> {
        axiom_project::UiComponentKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown UI component {name}: use rect_transform, canvas, canvas_scaler, canvas_group, horizontal_layout_group, vertical_layout_group, grid_layout_group, layout_element, content_size_fitter, aspect_ratio_fitter, image, raw_image, text, mask, rect_mask_2d, outline, shadow, position_as_uv1, selectable, button, toggle, toggle_group, slider, scrollbar, scroll_rect, dropdown or input_field"
            ))
        })
    }
    context.command(
        "set_ui_component",
        "Replace a layout component's settings (undoable). Objects under a Canvas are UI objects laid out by their Rect Transform (default: 100×100 at the parent's centre). kind: rect_transform {anchor_min, anchor_max ([x, y] 0..1), pivot, anchored_position, size_delta, rotation (degrees), scale}; canvas {render_mode screen_space_overlay|screen_space_camera|world_space, sort_order, pixel_perfect}; canvas_scaler {mode constant_pixel_size|scale_with_screen_size|constant_physical_size, scale_factor, reference_resolution, screen_match match_width_or_height|expand|shrink, match_width_or_height, physical_unit, fallback_dpi}; canvas_group {alpha, interactable, blocks_raycasts, ignore_parent_groups}; horizontal_layout_group / vertical_layout_group {padding [left, right, top, bottom], spacing, child_alignment upper_left…lower_right, reverse_arrangement, control_child_size [w, h], use_child_scale [w, h], child_force_expand [w, h]}; grid_layout_group {padding, cell_size, spacing [x, y], start_corner upper_left|upper_right|lower_left|lower_right, start_axis horizontal|vertical, child_alignment, constraint flexible|fixed_column_count|fixed_row_count, constraint_count}; layout_element {ignore_layout, min_width, min_height, preferred_width, preferred_height, flexible_width, flexible_height (null: unset)}; content_size_fitter {horizontal, vertical: unconstrained|min_size|preferred_size}; aspect_ratio_fitter {mode none|width_controls_height|height_controls_width|fit_in_parent|envelope_parent, ratio}. The UI tab (drawn on the canvas; one graphic — image, raw_image or text — and one control per object): image {sprite (image path), color [r,g,b,a], raycast_target, image_type simple|sliced|tiled|filled, border [left, right, top, bottom] pixels, pixels_per_unit, fill_method horizontal|vertical|radial360, fill_reverse, fill_origin top|right|bottom|left (radial360), fill_amount 0..1, preserve_aspect}; raw_image {texture, color, raycast_target, uv_rect [x, y, w, h]}; text {text, font (a .ttf or .otf file of the project, empty: the built-in one), font_size, color, alignment upper_left…lower_right, line_spacing, horizontal_overflow wrap|overflow, vertical_overflow truncate|overflow, best_fit, min_size, max_size, raycast_target, rich_text (tags <b>, <i>, <color=#rrggbb>, <size=30>)}; mask {show_mask_graphic}; rect_mask_2d {padding [left, bottom, right, top], softness [x, y]}; outline / shadow {effect_color, effect_distance [x, y], use_graphic_alpha}; position_as_uv1 {}; selectable {interactable, transition none|color_tint, target_graphic (object id or null: this one), colors {normal, highlighted, pressed, selected, disabled, multiplier}}; the controls below hold those under selectable: button {selectable, on_click [{target (object id or null: this one), function}]}; toggle {selectable, is_on, graphic (check mark object), group (Toggle Group object), on_value_changed}; toggle_group {allow_switch_off}; slider {selectable, fill_rect, handle_rect, direction left_to_right|right_to_left|bottom_to_top|top_to_bottom, min_value, max_value, whole_numbers, value, on_value_changed}; scrollbar {selectable, handle_rect, direction, value, size, number_of_steps, on_value_changed}; scroll_rect {content, horizontal, vertical, movement_type unrestricted|elastic|clamped, elasticity, inertia, deceleration_rate, scroll_sensitivity, viewport, horizontal_scrollbar, vertical_scrollbar, on_value_changed}; dropdown {selectable, caption_text (Text object), options [text], value, on_value_changed}; input_field {selectable, text_component (Text object), placeholder (Text object), text, character_limit, content_type standard|integer_number|decimal_number|alphanumeric|password|pin, multi_line, on_value_changed, on_end_edit}. Handlers get (ctx, value): the Button's id, the Toggle's bool, the number, or the text.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_ui_component(id, ui_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_ui_component",
        "Add a layout or UI component (see set_ui_component) with default settings to the given objects (default: the selection). A Canvas Scaler adds the Canvas too; an object has one layout group, one graphic and one control; a control's target graphic is the object's own. One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            let kind = ui_kind(&kind)?;
            match Repeatable::ui(kind) {
                Some(repeatable) => session.add_repeatable(&ids, repeatable, |session, id| {
                    session.add_ui_component(&[id], kind)
                })?,
                None => session.add_ui_component(&ids, kind)?,
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_ui_component",
        "Remove a layout component from an object (undoable). The Canvas stays while its Canvas Scaler is there.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_ui_component(id, ui_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "animation",
        "Animation (legacy) section context: {id, kind, settings (AnimatorSettings or null), clips [{path, name, duration} or {path, error}], available (clip files), has_animator, playing, selection}.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            animation(session(services)?, id)
        },
    )?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct AnimationInput {
        id: u32,
        settings: Option<axiom_project::AnimatorSettings>,
    }
    context.command(
        "set_animation",
        "Add or replace (settings {clips: [.aanim paths], clip (default index), play_on_start, looping, speed, wrap default|once|loop|ping_pong|clamp_forever}) or remove (null) an object's legacy Animation. An object has an Animator or an Animation, not both. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"settings":{"type":["object","null"]}},"required":["id","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AnimationInput { id, settings } = parse(input)?;
            session_mut(services)?.set_animation(id, settings)?;
            Ok(Value::Null)
        },
    )?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct AddAnimation {
        #[serde(default)]
        ids: Option<Vec<u32>>,
    }
    animation_window_commands(context)?;
    controller_commands(context)?;
    context.command(
        "add_animation",
        "Add a legacy Animation (no clips yet) to the given objects (default: the selection). One undo step.",
        json!({"type":"object","properties":{"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AddAnimation { ids } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            session.add_animation(&ids)?;
            Ok(Value::Null)
        },
    )?;
    for kind in axiom_project::PhysicsKind::ALL {
        context.read_command(
            kind.name(),
            "Physics section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], has_rigidbody, has_mesh, vehicle (Rigidbody above a wheel), articulated_parent, playing}.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                physics(session(services)?, id, kind)
            },
        )?;
    }
    fn physics_kind(name: &str) -> Result<axiom_project::PhysicsKind> {
        axiom_project::PhysicsKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown physics component {name}: use fixed_joint, hinge_joint, spring_joint, character_joint, configurable_joint, articulation_body, constant_force, character_controller, wheel_collider or cloth"
            ))
        })
    }
    context.command(
        "set_physics",
        "Replace a physics component's settings (undoable). Joints: connected_body, anchor, axis, secondary_axis (object space), auto_connect, connected_anchor, break_force, break_torque, enable_collision; hinge use_limits/min/max, use_spring/spring/damper/target_angle, use_motor/motor_speed/motor_force (degrees); spring min_distance/max_distance/spring/damper; character low_twist/high_twist/swing1/swing2/limit_spring/limit_damper; configurable motion/angular_motion [locked|limited|free ×3], linear_limit, drives. Articulation: immovable, mass, use_gravity, damping, joint_type fixed|prismatic|revolute|spherical, anchor, axis, motion, low/high, swing, stiffness/damping/force_limit/target/target_velocity. Constant Force: force, relative_force, torque, relative_torque. Character Controller: slope_limit, step_offset, skin_width, min_move_distance, center, radius, height. Wheel: mass, radius, damping_rate, suspension_distance, force_point, center, spring, damper, target_position, forward/sideways friction, motor, steer. Cloth: stretching_stiffness, bending_stiffness, use_gravity, damping, external/random_acceleration, friction, solver_frequency, pin, collide, wind.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_physics(id, physics_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_physics",
        "Add a physics component with default settings to the given objects (default: the selection); joints and Constant Forces add a Rigidbody when missing. One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            let kind = physics_kind(&kind)?;
            match Repeatable::physics(kind) {
                Some(repeatable) => session.add_repeatable(&ids, repeatable, |session, id| {
                    session.add_physics(&[id], kind)
                })?,
                None => session.add_physics(&ids, kind)?,
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_physics",
        "Remove a physics component from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_physics(id, physics_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    for kind in axiom_project::ConstraintKind::ALL {
        context.read_command(
            kind.name(),
            "Constraint section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], playing}.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                constraint(session(services)?, id, kind)
            },
        )?;
    }
    fn constraint_kind(name: &str) -> Result<axiom_project::ConstraintKind> {
        axiom_project::ConstraintKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown constraint {name}: use aim_constraint, look_at_constraint, parent_constraint, position_constraint, rotation_constraint or scale_constraint"
            ))
        })
    }
    context.command(
        "set_constraint",
        "Replace a constraint's settings (undoable): {active, weight 0..1, sources [{object, weight, translation_offset, rotation_offset (Parent only)}], offset (position, rotation in degrees, or scale), axes [x, y, z] constrained (Parent: translation), rotation_axes (Parent), aim_vector, up_vector, world_up scene|object_up|object_rotation_up|vector|none, world_up_vector, world_up_object (Aim), roll, use_up_object, world_up_object (Look At)}. Constraints apply in Play and in the Scene view.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_constraint(id, constraint_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_constraint",
        "Add a constraint with default settings (no sources yet) to the given objects (default: the selection). One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            let kind = constraint_kind(&kind)?;
            session.add_repeatable(&ids, Repeatable::constraint(kind), |session, id| {
                session.add_constraint(&[id], kind)
            })?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_constraint",
        "Remove a constraint from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_constraint(id, constraint_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ActivateInput {
        id: u32,
        kind: String,
        #[serde(default)]
        zero: bool,
    }
    context.command(
        "activate_constraint",
        "Unity's Activate: set the constraint's offsets so its object keeps its current pose, and switch it on; with zero: true (Unity's Zero) clear the offsets so the object snaps to its sources. Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"zero":{"type":"boolean"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let ActivateInput { id, kind, zero } = parse(input)?;
            session_mut(services)?.activate_constraint(id, constraint_kind(&kind)?, zero)?;
            Ok(Value::Null)
        },
    )?;
    for kind in ["mesh_filter", "mesh_renderer", "skinned_mesh_renderer"] {
        context.read_command(
            kind,
            "Mesh section context: {id, kind, settings (or null without the component), selection, mesh (the object's asset), playing}; mesh_filter adds meshes [{path, label}] (built-in primitives and the project's model meshes), mesh_renderer adds material, materials and has_mesh, skinned_mesh_renderer adds bones, root_bone, material and materials.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                mesh_component(session(services)?, id, kind)
            },
        )?;
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct MeshInput {
        id: u32,
        mesh: Option<String>,
    }
    context.command(
        "set_mesh",
        "Set the mesh of an object's Mesh Filter (undoable): a built-in primitive path (__axiom_builtin__/cube.json …) or a model mesh manifest from project_session.mesh_filter's meshes; null empties it. Skinned meshes are refused (place the model instead).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"mesh":{"type":["string","null"]}},"required":["id","mesh"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let MeshInput { id, mesh } = parse(input)?;
            session_mut(services)?.set_mesh(id, mesh.as_deref())?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_mesh_component",
        "Replace a renderer's settings (undoable). kind mesh_renderer: {enabled, cast_shadows off|on|shadows_only, receive_shadows, in_front (drawn over the world, with the objects under it)}; skinned_mesh_renderer: the same plus quality auto|one_bone|two_bones|four_bones and update_when_offscreen.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"enum":["mesh_renderer","skinned_mesh_renderer"]},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_mesh_renderer(id, kind == "skinned_mesh_renderer", settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_mesh_component",
        "Add a Mesh Filter (no mesh yet), a Mesh Renderer (back on a mesh whose renderer was removed) or a Skinned Mesh Renderer (only on a rigged model's mesh) to the given objects (default: the selection). One undo step.",
        json!({"type":"object","properties":{"kind":{"enum":["mesh_filter","mesh_renderer","skinned_mesh_renderer"]},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            session.add_mesh_component(&ids, &kind)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_mesh_component",
        "Remove a Mesh Filter (the object loses its mesh), Mesh Renderer or Skinned Mesh Renderer (the mesh is no longer drawn). Undoable.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"enum":["mesh_filter","mesh_renderer","skinned_mesh_renderer"]}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_mesh_component(id, &kind)?;
            Ok(Value::Null)
        },
    )?;
    for kind in axiom_project::NavComponentKind::ALL {
        context.read_command(
            kind.name(),
            "Navigation section context: {id, kind, settings (or null without the component), selection, objects [{id, name}], baked {walkable (floor cells), cell (metres)} or null, playing}; agents add on_navmesh, links start_connected and end_connected (null without floors or ends).",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                nav_component(session(services)?, id, kind)
            },
        )?;
    }
    fn nav_kind(name: &str) -> Result<axiom_project::NavComponentKind> {
        axiom_project::NavComponentKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown navigation component {name}: use nav_mesh_agent, nav_mesh_obstacle or off_mesh_link"
            ))
        })
    }
    context.command(
        "set_nav_component",
        "Replace a navigation component's settings (undoable). nav_mesh_agent {speed, angular_speed (°/s), acceleration, stopping_distance, auto_braking, radius, height, base_offset, obstacle_avoidance, avoidance_priority 0..99, auto_traverse_off_mesh_link, max_slope (°), step_height, target (object id to follow) or null}; nav_mesh_obstacle {shape box|capsule, center, size, radius, height, carve, move_threshold, time_to_stationary, carve_only_stationary}; off_mesh_link {start, end (object ids or null), cost_override (negative: its length), bidirectional, activated, auto_update_positions}. Floors are baked when the game starts from static colliders and mesh boxes, for the largest agent.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_nav_component(id, nav_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_nav_component",
        "Add a navigation component (see set_nav_component) with default settings to the given objects (default: the selection); an agent's base offset lifts its mesh onto the floor. One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            let kind = nav_kind(&kind)?;
            match Repeatable::navigation(kind) {
                Some(repeatable) => session.add_repeatable(&ids, repeatable, |session, id| {
                    session.add_nav_component(&[id], kind)
                })?,
                None => session.add_nav_component(&ids, kind)?,
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_nav_component",
        "Remove a navigation component from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_nav_component(id, nav_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    for kind in axiom_project::PlayerComponentKind::ALL {
        context.read_command(
            kind.name(),
            "Player Input / Player Input Manager section context: {id, kind, settings (or null without the component), selection, actions (input action names), gamepad_bindings (an action binds a gamepad control), players [{id, name}] (Player Input objects in player order), manager {id, name} or null, playing}.",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            move |services, input| {
                let Id { id } = parse(input)?;
                player_component(session(services)?, id, kind)
            },
        )?;
    }
    fn player_kind(name: &str) -> Result<axiom_project::PlayerComponentKind> {
        axiom_project::PlayerComponentKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown input component {name}: use player_input or player_input_manager"
            ))
        })
    }
    context.command(
        "set_player_component",
        "Replace a Player Input or Player Input Manager's settings (undoable). player_input {scheme any|keyboard_mouse|gamepad, behavior send_messages|broadcast_messages|none}; player_input_manager {join_behavior button_pressed|join_action|manually, join_action (input action name), max_players 1..4, joining_enabled, leave_on_disconnect}. Devices: 0 keyboard and mouse, 1–4 gamepads (bind PadSouth, PadLeftX… in Player Input settings). Scripts of a player read its device in ctx.input / ctx.pressed / ctx.released and get ctx.player, ctx.joined, ctx.device; send messages call fn on_<action>(ctx, value); the manager's script gets fn on_player_joined(ctx, player) / on_player_left and may set ctx.join_player = device.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_player_component(id, player_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_player_component",
        "Add a Player Input (up to four per scene) or the Player Input Manager (one) with default settings to the given objects (default: the selection). One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":4}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            session.add_player_component(&ids, player_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_player_component",
        "Remove a Player Input or the Player Input Manager from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_player_component(id, player_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    fn event_kind(name: &str) -> Result<axiom_project::EventComponentKind> {
        axiom_project::EventComponentKind::parse(name).ok_or_else(|| {
            Error(format!(
                "unknown event component {name}: use event_system, standalone_input_module, physics_raycaster, graphic_raycaster or event_trigger"
            ))
        })
    }
    context.command(
        "set_event_component",
        "Replace an event component's settings (undoable). kind: event_system {first_selected (object id or null), send_navigation_events, drag_threshold (pixels)}; standalone_input_module {horizontal, vertical, submit, cancel (input action names; vertical negative is up), actions_per_second, repeat_delay}; physics_raycaster {event_mask (collision layers), max_distance} (needs a Camera on the object); graphic_raycaster {ignore_reversed, blocking none|three_d, blocking_mask} (hits the visible objects of its hierarchy); event_trigger {entries: [{event, target (object id or null: itself), action call|play_sound|stop_sound|play_particles|stop_particles|play_animation|destroy|select, argument (function or clip name)}]}. Events: pointer_enter, pointer_exit, pointer_down, pointer_up, pointer_click, initialize_potential_drag, begin_drag, drag, end_drag, drop, scroll, update_selected, select, deselect, move, submit, cancel. Scripts receive them as fn on_<event>(ctx, event).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"},"settings":{"type":"object"}},"required":["id","kind","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, settings, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            let settings = settings.ok_or_else(|| Error("settings are required".into()))?;
            session_mut(services)?.set_event_component(id, event_kind(&kind)?, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_event_component",
        "Add an event component with default settings to the given objects (default: the selection): kind is event_system, standalone_input_module (adds the Event System too), physics_raycaster (on a camera), graphic_raycaster or event_trigger. One undo step.",
        json!({"type":"object","properties":{"kind":{"type":"string"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"required":["kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, ids, .. } = parse(input)?;
            let session = session_mut(services)?;
            let ids = ids.unwrap_or_else(|| session.selection().to_vec());
            session.add_event_component(&ids, event_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_event_component",
        "Remove an event component (see add_event_component) from an object (undoable). The Event System stays while its Standalone Input Module is there.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EffectInput { kind, id, .. } = parse(input)?;
            let id = id.ok_or_else(|| Error("id is required".into()))?;
            session_mut(services)?.remove_event_component(id, event_kind(&kind)?)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_audio_component",
        "Remove an audio component (see add_audio_component) from an object (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"kind":{"type":"string"}},"required":["id","kind"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Remove {
                id: u32,
                kind: String,
            }
            let Remove { id, kind } = parse(input)?;
            session_mut(services)?.set_audio_component(&[id], &kind, false)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_audio",
        "Remove an object's Audio Source (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            if session.audio().previewing() == Some(id) {
                session.audio_mut().stop_preview();
            }
            session.set_audio(id, None)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "preview_clip",
        "Play a sound file of the asset root once in the editor (the asset inspector); null stops it.",
        json!({"type":"object","properties":{"path":{"type":["string","null"]}},"required":["path"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Preview {
                path: Option<String>,
            }
            let Preview { path } = parse(input)?;
            let session = session_mut(services)?;
            let Some(path) = path else {
                session.audio_mut().stop_preview();
                return Ok(Value::Null);
            };
            axiom_project::Project::audio_asset_path(session.root(), &path)?;
            let source = axiom_audio::Source {
                position: None,
                gain: 1.0,
                range: 1.0,
                looping: false,
                pitch: 1.0,
                effects: Default::default(),
            };
            let root = session.root().to_path_buf();
            session.audio_mut().preview(FILE_PREVIEW, root, path, source);
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "asset",
        "Asset inspector context of a resource: {path, kind, size, uses, material (a .amat definition), resources (textures and shaders for materials), image: {width, height}, audio: {seconds, sample_rate, previewing}, model: {vertices, triangles}, data_asset: {script, fields, values, set} or {error} for .adata files, script_fields (how many public fields a script declares), error}.",
        json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Path_ {
                path: String,
            }
            let Path_ { path } = parse(input)?;
            crate::authoring::assets::context(session(services)?, &path)
        },
    )?;
    context.command(
        "create_data_asset",
        "Create a data asset (Unity's ScriptableObject) Data/<Script>.adata from a data script declaring fn fields(); returns its path and selects it. Scripts take it in a data(\"Script\") field.",
        json!({"type":"object","properties":{"script":{"type":"string"}},"required":["script"],"additionalProperties":false}),
        json!({"type":"string"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Create {
                script: String,
            }
            let Create { script } = parse(input)?;
            Ok(json!(crate::authoring::data::create(session_mut(services)?, &script)?))
        },
    )?;
    context.command(
        "set_data_field",
        "Set a field of a data asset (.adata), checked against its script's field; value null returns it to the default.",
        json!({"type":"object","properties":{"path":{"type":"string"},"name":{"type":"string"},"value":{}},"required":["path","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SetField {
                path: String,
                name: String,
                #[serde(default)]
                value: Option<Value>,
            }
            let SetField { path, name, value } = parse(input)?;
            let value = value.filter(|value| !value.is_null());
            crate::authoring::data::set_field(session_mut(services)?, &path, &name, value)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "import_model",
        "Import a .gltf/.glb/.fbx/.obj model of the asset root: meshes, textures, materials, skins and animation clips (anim-N.aanim) go to a folder beside it, and <name>.aprefab holds the model (drag it into the scene). Animation-only files (Mixamo \"without skin\") give clips to add to an Animator. Returns {prefab, folder, nodes, meshes, triangles, warnings}.",
        json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Import {
                path: String,
            }
            let Import { path } = parse(input)?;
            crate::authoring::models::import(session_mut(services)?, &path)
        },
    )?;
    context.command(
        "set_import_settings",
        "Keep import settings for a model, in <file>.aimport beside it: settings {scale (times its size, 0.0001 to 10000), normals file|computed (smooth, with edges over 60 degrees), mesh_collider (on every object with a mesh without bones), animations, clips animator|repeat|once (whether the clips repeat; animator: as the Animator is set, or as it was chosen for a clip), materials}; the ones left out are the usual. They are used by the next import: call reimport_model for a model that was imported already. project_session.asset shows them as import {settings, pending}.",
        json!({"type":"object","properties":{"path":{"type":"string"},"settings":{"type":"object"}},"required":["path","settings"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Import {
                path: String,
                settings: axiom_assets::import_options::ImportOptions,
            }
            let Import { path, settings } = parse(input)?;
            crate::authoring::models::set_settings(session(services)?, &path, settings)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "reimport_model",
        "Import a .gltf/.glb/.fbx/.obj model again, replacing its generated folder and prefab (the previous ones come back if the import fails). Use after re-exporting a model or after an engine update that imports more (bones, animations). Returns what import_model returns.",
        json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Import {
                path: String,
            }
            let Import { path } = parse(input)?;
            crate::authoring::models::reimport(session_mut(services)?, &path)
        },
    )?;
    context.command(
        "edit_avatar",
        "Change the avatar of a model (path: the .fbx/.gltf/.glb or its avatar.aavatar): kind humanoid (clips of other humanoids are carried over to its bones), generic (clips play as they are, with every shift of every bone) or none; part (hips, neck, head, L./R. shoulder, upper_arm, lower_arm, hand, upper_leg, lower_leg, foot, toes, thumb1..3, index1..3, middle1..3, ring1..3, little1..3; e.g. L.foot) with bone (a path of its skeleton, null: none); detect true finds the parts anew by the names of the bones, and makes the file for a model imported before. Written to the file at once (not undoable). The import makes it; Animators name it in their settings (avatar). Returns {path, kind, parts: [{part, bone, required}], missing: [parts a humanoid needs], bones: [paths]}.",
        json!({"type":"object","properties":{"path":{"type":"string"},"kind":{"enum":["humanoid","generic","none",null]},"part":{"type":["string","null"]},"bone":{"type":["string","null"]},"detect":{"type":"boolean"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let edit: crate::authoring::models::AvatarEdit = parse(input)?;
            crate::authoring::models::edit_avatar(session_mut(services)?, &edit)
        },
    )?;
    context.command(
        "create_material",
        "Create a material file (.amat, default settings) in a folder of the asset root; assign it to object id when given. Returns {path}.",
        json!({"type":"object","properties":{"folder":{"type":"string"},"name":{"type":"string"},"id":{"type":["integer","null"]}},"required":["folder","name"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Create {
                folder: String,
                name: String,
                #[serde(default)]
                id: Option<u32>,
            }
            let Create { folder, name, id } = parse(input)?;
            let session = session_mut(services)?;
            if let Some(id) = id {
                if !session
                    .project()
                    .scene
                    .nodes
                    .iter()
                    .any(|node| node.id == id && node.asset.is_some())
                {
                    return Err(Error("material assignment requires a mesh object".into()));
                }
            }
            let path = session.create_material_file(&folder, &name)?;
            if let Some(id) = id {
                session.assign_material(id, Some(path.clone()))?;
            }
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "export_material",
        "Save a named scene material as Materials/<name>.amat; its objects use the file from then on. Returns {path}.",
        json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Export {
                name: String,
            }
            let Export { name } = parse(input)?;
            let path = session_mut(services)?.export_material(&name)?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "preview_audio",
        "Play an object's Audio Source clip once in the editor (2D, with its volume, pitch and loop); null id stops the preview.",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Preview {
                id: Option<u32>,
            }
            let Preview { id } = parse(input)?;
            let session = session_mut(services)?;
            let Some(id) = id else {
                session.audio_mut().stop_preview();
                return Ok(Value::Null);
            };
            let settings = session
                .project()
                .audio
                .components
                .get(&id)
                .cloned()
                .ok_or_else(|| Error("the object has no audio source".into()))?;
            let clip = settings
                .clip
                .clone()
                .ok_or_else(|| Error("choose a clip first".into()))?;
            // The preview plays through the object's filters too.
            let effects = session
                .project()
                .audio_effects
                .components
                .get(&id)
                .map(axiom_project::AudioEffectSettings::effects)
                .unwrap_or_default();
            let source = axiom_audio::Source {
                position: None,
                gain: settings.volume,
                range: settings.range,
                looping: settings.looping,
                pitch: settings.pitch,
                effects,
            };
            let root = session.root().to_path_buf();
            session.audio_mut().preview(id, root, clip, source);
            Ok(Value::Null)
        },
    )?;
    context.read_command(
        "prefab",
        "Prefab section context: {id, instance: {root, path, is_root, exists, modified, count, overrides: [{token, kind: field|added|removed|material, object, name, path, before, now}]} or null} for the object or the instance it belongs to.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            Ok(crate::authoring::prefabs::info(session(services)?, id))
        },
    )?;
    context.command(
        "create_prefab",
        "Save an object with its children and components as a .aprefab file (folder relative to the asset root, default Prefabs) and make the object an instance of it. Returns {path}.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"folder":{"type":"string"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object","properties":{"path":{"type":"string"}}}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Create {
                id: u32,
                #[serde(default)]
                folder: Option<String>,
            }
            let Create { id, folder } = parse(input)?;
            let path =
                crate::authoring::prefabs::create(session_mut(services)?, id, folder.as_deref())?;
            Ok(json!({ "path": path }))
        },
    )?;
    context.command(
        "instantiate_prefab",
        "Place an instance of a .aprefab file, or of a .gltf/.glb/.fbx/.obj model (imported first when needed): optional parent object and a ground point [x, y, z] (the root keeps its authored height above it). Returns {id} of the new root (selected).",
        json!({"type":"object","properties":{"path":{"type":"string"},"parent":{"type":["integer","null"]},"at":{"type":"array","items":{"type":"number"}}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object","properties":{"id":{"type":"integer"}}}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Instantiate {
                path: String,
                #[serde(default)]
                parent: Option<u32>,
                #[serde(default)]
                at: Option<[f32; 3]>,
            }
            let Instantiate { path, parent, at } = parse(input)?;
            let session = session_mut(services)?;
            let path = if crate::authoring::models::is_model(&path) {
                crate::authoring::models::prefab_for(session, &path)?
            } else {
                path
            };
            let id = crate::authoring::prefabs::instantiate(session, &path, parent, at)?;
            Ok(json!({ "id": id }))
        },
    )?;
    for (name, description) in [
        ("apply_prefab", "Write the prefab instance containing the object to its file and update every other instance (they keep their own name, parent and position)."),
        ("revert_prefab", "Replace the prefab instance containing the object with the file's content (keeps its name, parent and position)."),
        ("unpack_prefab", "Turn the prefab instance containing the object into ordinary objects."),
    ] {
        context.command(
            name,
            description,
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
            json!({}),
            move |services, input| {
                let Id { id } = parse(input)?;
                let session = session_mut(services)?;
                match name {
                    "apply_prefab" => crate::authoring::prefabs::apply(session, id)
                        .map(|path| json!({ "path": path })),
                    "revert_prefab" => {
                        crate::authoring::prefabs::revert(session, id).map(|()| Value::Null)
                    }
                    _ => crate::authoring::prefabs::unpack(session, id).map(|()| Value::Null),
                }
            },
        )?;
    }
    context.command(
        "open_prefab",
        "Open a .aprefab file for editing (Prefab Mode): the Hierarchy and the Scene tab show only its objects, all other commands work on them, save writes the file and updates the instances of the scene, undo has a history of its own. The scene is put aside with its changes, history and running game. An open prefab with unsaved changes is an error on the control channel; elsewhere the window asks the user first and the reply is {opened: false, waiting}. A scene that is being opened comes first. Returns {opened, prefab: {path, name, root, dirty, auto_save, changed_outside, playing}}.",
        json!({"type":"object","properties":{"path":{"type":"string","description":".aprefab file"}},"required":["path"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let FilePath { path } = parse(input)?;
            let session = session_mut(services)?;
            if session.hears_control() {
                // The window opens a scene that is on its way first.
                session.ask_window(crate::shell::WindowRequest::OpenPrefab(path))?;
                return Ok(Value::Null);
            } else if session.request_prefab(PrefabRequest::Open(path))? {
                return Ok(json!({"opened": false, "waiting": "the open prefab has unsaved changes: the editor's window asks the user about them"}));
            }
            Ok(json!({"opened": true, "prefab": session.prefab_state()}))
        },
    )?;
    context.command(
        "close_prefab",
        "Go back from Prefab Mode to the scene as it was. save: true writes the changes first, false loses them; without it unsaved changes are an error on the control channel, elsewhere the window asks the user ({closed: false, waiting}). Returns {closed}.",
        json!({"type":"object","properties":{"save":{"type":"boolean"}},"additionalProperties":false}),
        json!({"type":"object","properties":{"closed":{"type":"boolean"}}}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Close {
                #[serde(default)]
                save: Option<bool>,
            }
            let Close { save } = parse(input)?;
            let session = session_mut(services)?;
            let open = session.prefab_state();
            let open = open.ok_or_else(|| Error("no prefab is open".into()))?;
            match save {
                Some(save) => session.close_prefab(save)?,
                None if open.dirty && session.hears_control() => {
                    return Err(Error(format!(
                        "the prefab {} has unsaved changes: pass save: true or save: false",
                        open.path
                    )));
                }
                None => {
                    if session.request_prefab(PrefabRequest::Close)? {
                        return Ok(json!({"closed": false, "waiting": "the prefab has unsaved changes: the editor's window asks the user about them"}));
                    }
                }
            }
            Ok(json!({"closed": true}))
        },
    )?;
    context.command(
        "prefab_mode",
        "The prefab open for editing: {prefab: {path, name, root, dirty, auto_save, changed_outside, playing} or null}. auto_save: write every change to the file at once. keep: when another program changed the file (changed_outside), mine goes on with what is open, file takes what is in the file.",
        json!({"type":"object","properties":{"auto_save":{"type":"boolean"},"keep":{"enum":["mine","file"]}},"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Mode {
                #[serde(default)]
                auto_save: Option<bool>,
                #[serde(default)]
                keep: Option<Keep>,
            }
            let Mode { auto_save, keep } = parse(input)?;
            let session = session_mut(services)?;
            if let Some(on) = auto_save {
                session.set_prefab_auto_save(on)?;
            }
            if let Some(keep) = keep {
                session.settle_prefab_file(keep)?;
            }
            Ok(json!({"prefab": session.prefab_state()}))
        },
    )?;
    for (name, description) in [
        ("apply_override", "Give one thing a prefab instance has of its own to its file and to the other instances. token: from overrides of the prefab command."),
        ("revert_override", "Make one thing a prefab instance has of its own as in its file again. token: from overrides of the prefab command."),
    ] {
        context.command(
            name,
            description,
            json!({"type":"object","properties":{"id":{"type":"integer"},"token":{"type":"string"}},"required":["id","token"],"additionalProperties":false}),
            json!({"type":"null"}),
            move |services, input| {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct One {
                    id: u32,
                    token: String,
                }
                let One { id, token } = parse(input)?;
                let session = session_mut(services)?;
                if name == "apply_override" {
                    crate::authoring::prefabs::apply_override(session, id, &token)?;
                } else {
                    crate::authoring::prefabs::revert_override(session, id, &token)?;
                }
                Ok(Value::Null)
            },
        )?;
    }
    context.read_command(
        "material",
        "Material section context: assigned material, its definition, all material names and usable resources.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let Id { id } = parse(input)?;
            material(session(services)?, id)
        },
    )?;
    context.command(
        "create_script",
        "Create Scripts/<name>.rhai from the default template and add it to the object as another script component.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let CreateScript { id, name } = parse(input)?;
            crate::authoring::scripts::create(session_mut(services)?, id, &name)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "attach_script",
        "Add an existing .rhai script to the object as another script component.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"path":{"type":"string"}},"required":["id","path"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AttachScript { id, path } = parse(input)?;
            crate::authoring::scripts::attach(session_mut(services)?, id, path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_script_favorite",
        "Star a script (relative .rhai path) or remove its star: starred scripts come first in Add Component › Scripts. A preference of this user, not project data.",
        json!({"type":"object","properties":{"path":{"type":"string"},"favorite":{"type":"boolean"}},"required":["path","favorite"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let ScriptFavorite { path, favorite } = parse(input)?;
            session_mut(services)?.set_script_favorite(&path, favorite)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_script_sort",
        "Sort Add Component › Scripts by folder or by usage (the most used in the scene first). A preference of this user, not project data.",
        json!({"type":"object","properties":{"sort":{"enum":["folder","usage"]}},"required":["sort"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let ScriptSort { sort } = parse(input)?;
            session_mut(services)?.set_script_sort(sort)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "write_script",
        "Validate and save a script. original must equal the current file, so other edits are never overwritten.",
        json!({"type":"object","properties":{"path":{"type":"string"},"original":{"type":"string"},"source":{"type":"string"}},"required":["path","original","source"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let WriteScript {
                path,
                original,
                source,
            } = parse(input)?;
            crate::authoring::scripts::write_source(session_mut(services)?, &path, &original, &source)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_collider",
        "Add a Box, Sphere, Capsule, Mesh or Terrain Collider fitted to the object's mesh, to id, ids or (default) the selection. A Mesh Collider needs a mesh, a Terrain Collider a Terrain.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64},"shape":{"enum":["box","sphere","capsule","mesh","terrain"]}},"required":["shape"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AddCollider { id, ids, shape } = parse(input)?;
            let session = session_mut(services)?;
            let ids = match (id, ids) {
                (Some(id), _) => vec![id],
                (None, Some(ids)) => ids,
                (None, None) => session.selection().to_vec(),
            };
            if ids.is_empty() {
                return Err(Error("select objects for the collider".into()));
            }
            crate::authoring::colliders::add_all(session, &ids, shape)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_rigidbody",
        "Make objects (id, ids or the selection) dynamic Rigidbodies; objects without a collider get a box fitted to the mesh.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"ids":{"type":"array","items":{"type":"integer"},"maxItems":64}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Targets {
                #[serde(default)]
                id: Option<u32>,
                #[serde(default)]
                ids: Option<Vec<u32>>,
            }
            let Targets { id, ids } = parse(input)?;
            let session = session_mut(services)?;
            let ids = match (id, ids) {
                (Some(id), _) => vec![id],
                (None, Some(ids)) => ids,
                (None, None) => session.selection().to_vec(),
            };
            if ids.is_empty() {
                return Err(Error("select objects for the Rigidbody".into()));
            }
            for id in ids {
                crate::authoring::colliders::add_rigidbody(session, id)?;
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "remove_rigidbody",
        "Remove an object's Rigidbody; its collider, trigger flag and physic material stay.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            crate::authoring::colliders::remove_rigidbody(session_mut(services)?, id)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "fit_collider",
        "Resize an object's collider to its mesh bounds.",
        json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            let mut spec = session
                .project()
                .collider(id)
                .cloned()
                .ok_or_else(|| Error(format!("object {id} has no collider")))?;
            crate::authoring::colliders::fit(session, &mut spec)?;
            session.set_collider(id, spec)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "add_script",
        "Add a script component (an existing .rhai file) after the object's other scripts; the same script may be added several times. The source is validated.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"path":{"type":"string"}},"required":["id","path"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AttachScript { id, path } = parse(input)?;
            crate::authoring::scripts::attach(session_mut(services)?, id, path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "edit_script_component",
        "Change the script component in slot (see script): remove it, move it to another slot, turn it on or off, replace its script, or set a public field (value null: the script's default; object fields take an object id).",
        json!({"type":"object","properties":{
            "id":{"type":"integer"},"slot":{"type":"integer","minimum":0},
            "remove":{"type":"boolean"},"move_to":{"type":"integer","minimum":0},
            "enabled":{"type":"boolean"},"path":{"type":"string"},
            "field":{"type":"string"},"value":{}
        },"required":["id","slot"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Edit {
                id: u32,
                slot: usize,
                #[serde(default)]
                remove: bool,
                move_to: Option<usize>,
                enabled: Option<bool>,
                path: Option<String>,
                field: Option<String>,
                #[serde(default)]
                value: Option<Value>,
            }
            let edit: Edit = parse(input)?;
            let session = session_mut(services)?;
            let (id, slot) = (edit.id, edit.slot);
            if edit.remove {
                session.remove_script(id, slot)?;
            } else if let Some(to) = edit.move_to {
                session.move_script(id, slot, to)?;
            } else if let Some(enabled) = edit.enabled {
                session.set_script_enabled(id, slot, enabled)?;
            } else if let Some(path) = edit.path {
                session.set_script_path(id, slot, path)?;
            } else if let Some(field) = edit.field {
                let value = edit.value.filter(|value| !value.is_null());
                session.set_script_field(id, slot, &field, value)?;
            } else {
                return Err(Error("say what to change: remove, move_to, enabled, path or field".into()));
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_script",
        "Set the object's first script (path relative to the asset root; its other scripts stay) or remove all its scripts with null. The source is validated. To add another script use add_script.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"path":{"type":["string","null"]}},"required":["id","path"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let SetScript { id, path } = parse(input)?;
            session_mut(services)?.set_script(id, path)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "new_material",
        "Create a material with default settings and assign it to the object.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let NewMaterial { id, name } = parse(input)?;
            session_mut(services)?.new_material(id, name)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "assign_material",
        "Assign an existing material by name, or clear the assignment with null.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":["string","null"]}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let AssignMaterial { id, name } = parse(input)?;
            session_mut(services)?.assign_material(id, name)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "edit_material",
        "Replace a material definition by name (the full definition from project_session.object).",
        json!({"type":"object","properties":{"name":{"type":"string"},"material":{"type":"object"}},"required":["name","material"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let EditMaterial { name, material } = parse(input)?;
            session_mut(services)?.edit_material(&name, material)?;
            Ok(Value::Null)
        },
    )
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    register_components(context)?;
    register_files(context)?;
    register_history(context)?;
    register_console(context)?;
    let empty = json!({"type":"object","additionalProperties":false});
    context.read_command(
        "nodes",
        "Scene objects in document order with parent, name, camera flag and asset, plus the selection and the generation/revision guards.",
        empty.clone(),
        json!({"type":"object","properties":{"generation":{"type":"integer"},"revision":{"type":"integer"},"selected":{"type":["integer","null"]},"selection":{"type":"array","items":{"type":"integer"}},"scene":{"type":"string"},"dirty":{"type":"boolean"},"nodes":{"type":"array"}}}),
        |services, _| Ok(nodes(session(services)?)),
    )?;
    context.read_command(
        "scene",
        "The open scene without its objects: name (its file without extensions), dirty (unsaved changes) and the count of its objects.",
        empty,
        json!({"type":"object","properties":{"generation":{"type":"integer"},"scene":{"type":"string"},"dirty":{"type":"boolean"},"count":{"type":"integer"}}}),
        |services, _| {
            let session = session(services)?;
            Ok(json!({
                "generation": session.document_generation(),
                "scene": scene_name(session),
                "dirty": session.is_dirty(),
                "prefab": session.prefab_state(),
                "count": session.project().objects().count(),
            }))
        },
    )?;
    context.command(
        "select",
        "Select an object by id, or clear the selection with null. mode: replace (default), toggle (Ctrl+click) or add (Shift+click).",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]},"mode":{"enum":["replace","toggle","add"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Select { id, mode } = parse(input)?;
            let session = session_mut(services)?;
            match (id, mode) {
                (Some(id), Some(mode)) => session.select_with(&[id], mode)?,
                (id, _) => session.select(id)?,
            }
            Ok(Value::Null)
        },
    )?;
    context.command(
        "select_many",
        "Select several objects (the last is the primary). mode: replace (default), toggle or add.",
        json!({"type":"object","properties":{"ids":{"type":"array","items":{"type":"integer"}},"mode":{"enum":["replace","toggle","add"]}},"required":["ids"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let SelectMany { ids, mode } = parse(input)?;
            session_mut(services)?
                .select_with(&ids, mode.unwrap_or(crate::shell::SelectMode::Replace))?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "select_all",
        "Select every object of the scene; returns how many.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"integer"}),
        |services, _| {
            let session = session_mut(services)?;
            let ids: Vec<u32> = session.project().objects().map(|node| node.id).collect();
            session.select_with(&ids, crate::shell::SelectMode::Replace)?;
            Ok(json!(ids.len()))
        },
    )?;
    context.read_command(
        "selection",
        "Selected object ids in selection order; primary is the last.",
        json!({"type":"object","additionalProperties":false}),
        json!({"type":"object","properties":{"ids":{"type":"array"},"primary":{"type":["integer","null"]}}}),
        |services, _| {
            let session = session(services)?;
            Ok(json!({"ids": session.selection(), "primary": session.selected()}))
        },
    )?;
    context.read_command(
        "copy_objects",
        "Copy objects (default: the selection) with children and components into a clip (JSON) for paste_objects.",
        json!({"type":"object","properties":{"ids":{"type":"array","items":{"type":"integer"}}},"additionalProperties":false}),
        json!({"type":"object"}),
        |services, input| {
            let MaybeIds { ids } = parse(if input.is_null() { json!({}) } else { input })?;
            let clip = session(services)?.copy_objects(ids.as_deref())?;
            serde_json::to_value(clip).map_err(|error| Error(error.to_string()))
        },
    )?;
    context.command(
        "paste_objects",
        "Paste a clip from copy_objects. parent: an object id or null (scene root) keeps world positions; omitted pastes next to the originals. Returns the new ids, which become the selection.",
        json!({"type":"object","properties":{"clip":{"type":"object"},"parent":{"type":["integer","null"]}},"required":["clip"],"additionalProperties":false}),
        json!({"type":"object","properties":{"ids":{"type":"array"}}}),
        |services, input| {
            let Paste { clip, parent } = parse(input)?;
            let target = match parent {
                None => axiom_project::PasteTarget::Beside,
                Some(parent) => axiom_project::PasteTarget::Under(parent),
            };
            let ids = session_mut(services)?.paste_objects(&clip, target)?;
            Ok(json!({ "ids": ids }))
        },
    )?;
    context.command(
        "duplicate",
        "Duplicate objects (default: the selection) next to the originals; the copies become the selection. Returns their ids.",
        json!({"type":"object","properties":{"ids":{"type":"array","items":{"type":"integer"}}},"additionalProperties":false}),
        json!({"type":"object","properties":{"ids":{"type":"array"}}}),
        |services, input| {
            let MaybeIds { ids } = parse(if input.is_null() { json!({}) } else { input })?;
            let ids = session_mut(services)?.duplicate(ids.as_deref())?;
            Ok(json!({ "ids": ids }))
        },
    )?;
    context.command(
        "rename",
        "Rename an object; its transform is unchanged.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Rename { id, name } = parse(input)?;
            let session = session_mut(services)?;
            let transform = session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.transform)
                .ok_or_else(|| Error(format!("no object {id}")))?;
            session.edit_node(id, name, transform)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_active",
        "Switch an object on or off at the start (undoable). An object that is off waits outside the game with its children until a script switches it on (other.active = true).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"active":{"type":"boolean"}},"required":["id","active"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                id: u32,
                active: bool,
            }
            let Input { id, active } = parse(input)?;
            session_mut(services)?.set_active(id, active)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "set_tag",
        "Give an object a tag scripts find it by (ctx.find_tag), or take it away with an empty one (undoable).",
        json!({"type":"object","properties":{"id":{"type":"integer"},"tag":{"type":"string","maxLength":64}},"required":["id","tag"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                id: u32,
                tag: String,
            }
            let Input { id, tag } = parse(input)?;
            session_mut(services)?.set_tag(id, &tag)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "reparent",
        "Move an object under parent (null: scene root), keeping its world transform. Pass generation and revision from project_session.nodes to reject stale edits.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"parent":{"type":["integer","null"]},"generation":{"type":"integer"},"revision":{"type":"integer"}},"required":["id","parent"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Reparent {
                id,
                parent,
                generation,
                revision,
            } = parse(input)?;
            let session = session_mut(services)?;
            let generation = generation.unwrap_or(session.document_generation());
            let revision = revision.unwrap_or(session.revision());
            session.reparent_object(id, parent, generation, revision)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "request_add",
        "Open the editor's object catalog to add an object, optionally under a parent.",
        json!({"type":"object","properties":{"parent":{"type":["integer","null"]}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Parent { parent } = parse(if input.is_null() { json!({}) } else { input })?;
            session_mut(services)?.request_add_object(parent);
            Ok(Value::Null)
        },
    )?;
    context.command(
        "request_delete",
        "Ask the editor to delete objects ({id} or {ids}; default: the selection); the person confirms gameplay changes in the usual dialog.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"ids":{"type":"array","items":{"type":"integer"}}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let DeleteObjects { id, ids } =
                parse(if input.is_null() { json!({}) } else { input })?;
            let session = session_mut(services)?;
            let ids = match (id, ids) {
                (Some(id), None) => vec![id],
                (None, Some(ids)) => ids,
                (None, None) => session.selection().to_vec(),
                (Some(_), Some(_)) => return Err(Error("pass id or ids, not both".into())),
            };
            if ids.is_empty() {
                return Err(Error("nothing to delete".into()));
            }
            if let Some(id) = ids
                .iter()
                .find(|id| !session.project().scene.nodes.iter().any(|node| node.id == **id))
            {
                return Err(Error(format!("no object {id}")));
            }
            session.request_delete_many(ids);
            Ok(Value::Null)
        },
    )
}

#[cfg(test)]
mod event_handler_tests {
    #[test]
    fn script_functions_are_read_again_only_after_a_change() {
        let name = format!("axiom-handlers-{}.rhai", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, "fn open(ctx, value) { ctx }").unwrap();
        let first = super::handlers_in(&file);
        assert_eq!(*first, ["open"]);
        assert!(std::sync::Arc::ptr_eq(&first, &super::handlers_in(&file)));
        std::fs::write(
            &file,
            "fn open(ctx, value) { ctx }\nfn shut(ctx, on) { ctx }",
        )
        .unwrap();
        assert_eq!(*super::handlers_in(&file), ["open", "shut"]);
        std::fs::remove_file(&file).unwrap();
        assert!(super::handlers_in(&file).is_empty());
    }

    #[test]
    fn script_event_functions_are_found() {
        let source = "fn update(ctx) { ctx }\nfn on_pointer_click(ctx, event) { ctx }\nfn open( ctx , e ) { ctx }\nfn three(a, b, c) {}";
        assert_eq!(super::event_handlers(source), ["on_pointer_click", "open"]);
    }
}
