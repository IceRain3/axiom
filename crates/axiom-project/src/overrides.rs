//! What an instance of a prefab has of its own: fields changed on it, objects
//! added to it and taken from it. Everything else follows the file: when that
//! changes, an instance is made anew from it and gets its own things back.
use crate::clipboard::{ClipObject, ObjectClip, PasteTarget};
use crate::{is_material_file, Prefab, Project};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How an instance in a scene belongs to its prefab. Kept in the scene file,
/// so that a scene opened after its prefab changed knows what is its own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrefabLink {
    /// The objects of the instance by those of the file.
    pub keys: BTreeMap<u32, u32>,
    /// Paths of fields the instance has of its own, by object of the file.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub changes: BTreeMap<u32, BTreeSet<String>>,
    /// Objects of the file the instance has no more.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub removed: BTreeSet<u32>,
    /// Materials of the scene that are not as the file has them.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub materials: BTreeSet<String>,
    /// The file it was last made from ([`Prefab::stamp`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stamp: String,
}

/// One thing an instance has of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Override {
    /// Names it to [`Project::stage_apply_override`] and
    /// [`Project::stage_revert_override`].
    pub token: String,
    pub kind: OverrideKind,
    /// The object in the scene; None when the instance has it no more.
    pub object: Option<u32>,
    pub name: String,
    /// The field, from the component on.
    pub path: Vec<String>,
    /// As the file has it and as the instance does.
    pub before: Value,
    pub now: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideKind {
    Field,
    Added,
    Removed,
    Material,
}

// ---------------------------------------------------------- fields

/// An object as values. Scripts go by their files, so that one more does not
/// change what the others are called.
fn open(object: &ClipObject, root: bool) -> Result<Value> {
    let mut value = serde_json::to_value(object).map_err(|error| Error(error.to_string()))?;
    let Some(map) = value.as_object_mut() else {
        return Err(Error("an object is no map".into()));
    };
    for key in ["key", "source_parent", "world"] {
        map.remove(key);
    }
    if root {
        // Its place in the scene is always its own.
        for key in ["name", "parent", "prefab"] {
            map.remove(key);
        }
        if let Some(Value::Object(transform)) = map.get_mut("transform") {
            transform.remove("translation");
            transform.remove("rotation");
        }
        if let Some(Value::Object(ui)) = map.get_mut("ui") {
            ui.remove("rect_transforms");
        }
    }
    let scripts = map.remove("scripts");
    let mut by_file = Map::new();
    for (order, mut script) in scripts
        .and_then(|scripts| scripts.as_array().cloned())
        .into_iter()
        .flatten()
        .enumerate()
    {
        let path = script["path"].as_str().unwrap_or_default().to_owned();
        let mut number = 0;
        while by_file.contains_key(&format!("{path}#{number}")) {
            number += 1;
        }
        script["order"] = order.into();
        if script.get("fields").is_none() {
            script["fields"] = Value::Object(Map::new());
        }
        by_file.insert(format!("{path}#{number}"), script);
    }
    map.insert("scripts".into(), Value::Object(by_file));
    Ok(value)
}

/// The object again, with what [`open`] left out taken from `like`.
fn close(mut value: Value, like: &ClipObject) -> Result<ClipObject> {
    let wrong = |error: serde_json::Error| Error(format!("a field of {}: {error}", like.name));
    let whole = serde_json::to_value(like).map_err(wrong)?;
    if let Some(Value::Object(scripts)) = value.get_mut("scripts").map(Value::take) {
        let mut list: Vec<Value> = scripts.into_iter().map(|(_, script)| script).collect();
        list.sort_by_key(|script| script["order"].as_u64().unwrap_or(u64::MAX));
        for script in &mut list {
            if let Some(script) = script.as_object_mut() {
                script.remove("order");
            }
        }
        value["scripts"] = Value::Array(list);
    }
    fn fill(to: &mut Value, from: &Value, names: &[&str]) {
        for name in names {
            if let (Some(to), Some(own)) = (to.as_object_mut(), from.get(name)) {
                to.entry(*name).or_insert_with(|| own.clone());
            }
        }
    }
    fill(
        &mut value,
        &whole,
        &["key", "parent", "source_parent", "name", "prefab"],
    );
    fill(
        &mut value["transform"],
        &whole["transform"],
        &["translation", "rotation"],
    );
    if value["ui"].is_null() {
        if let Some(rect) = whole["ui"].get("rect_transforms") {
            value["ui"] = serde_json::json!({ "rect_transforms": rect });
        } else if let Some(map) = value.as_object_mut() {
            map.remove("ui");
        }
    } else {
        fill(&mut value["ui"], &whole["ui"], &["rect_transforms"]);
    }
    serde_json::from_value(value).map_err(wrong)
}

/// Lists of names go through as one value, maps field by field.
fn differ(before: &Value, now: &Value, at: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    if before == now {
        return;
    }
    let (Value::Object(old), Value::Object(new)) = (before, now) else {
        out.push(at.clone());
        return;
    };
    // Object references are one value: {"id": 5}.
    if crate::object_ref(before).is_some() || crate::object_ref(now).is_some() {
        out.push(at.clone());
        return;
    }
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for name in names {
        // Where a script stands among others is nothing to tell of.
        if name == "order" && at.first().is_some_and(|first| first == "scripts") {
            continue;
        }
        let nothing = Value::Null;
        let (old, new) = (old.get(name), new.get(name));
        let (old, new) = (old.unwrap_or(&nothing), new.unwrap_or(&nothing));
        at.push(name.clone());
        differ(old, new, at, out);
        at.pop();
    }
}

fn look<'a>(value: &'a Value, path: &[String]) -> &'a Value {
    static NOTHING: Value = Value::Null;
    let step = |value: &'a Value, name: &String| value.get(name).unwrap_or(&NOTHING);
    path.iter().fold(value, step)
}

/// Give `to` the field `from` has at `path`. Where the way there is gone, as
/// with a component the file has no more, nothing is given.
fn give(to: &mut Value, from: &Value, path: &[String]) {
    let Some((last, way)) = path.split_last() else {
        return;
    };
    let mut place = to;
    for name in way {
        let Some(next) = place.get_mut(name).filter(|next| next.is_object()) else {
            return;
        };
        place = next;
    }
    let value = look(from, path);
    if let Some(place) = place.as_object_mut() {
        match value {
            Value::Null => {
                place.remove(last);
            }
            value => {
                place.insert(last.clone(), value.clone());
            }
        }
    }
}

fn written(path: &[String]) -> String {
    let part = |name: &String| name.replace('~', "~0").replace('/', "~1");
    path.iter().map(|name| format!("/{}", part(name))).collect()
}

fn read(path: &str) -> Vec<String> {
    let parts = path.split('/').skip(1);
    let part = |name: &str| name.replace("~1", "/").replace("~0", "~");
    parts.map(part).collect()
}

// ---------------------------------------------------------- objects

/// Pairs of objects that are at the same place of two trees: the roots, then
/// children of the same name in their order.
fn pairs(one: &[ClipObject], other: &[ClipObject]) -> BTreeMap<u32, u32> {
    fn children(of: &[ClipObject]) -> BTreeMap<u32, Vec<&ClipObject>> {
        let mut out: BTreeMap<u32, Vec<&ClipObject>> = BTreeMap::new();
        for object in of {
            if let Some(parent) = object.parent {
                out.entry(parent).or_default().push(object);
            }
        }
        out
    }
    let mut out = BTreeMap::new();
    let (Some(first), Some(second)) = (one.first(), other.first()) else {
        return out;
    };
    let (ones, others) = (children(one), children(other));
    let mut open = vec![(first.key, second.key)];
    while let Some((a, b)) = open.pop() {
        out.insert(a, b);
        let mut free: Vec<&ClipObject> = others.get(&b).cloned().unwrap_or_default();
        for child in ones.get(&a).into_iter().flatten() {
            let same = |own: &&ClipObject| own.name == child.name && own.extra == child.extra;
            if let Some(at) = free.iter().position(same) {
                open.push((child.key, free.remove(at).key));
            }
        }
    }
    out
}

fn scratch() -> Result<Project> {
    let nothing = axiom_scene::Scene::new(Default::default())?;
    Project::from_scene(Path::new("."), &nothing, None, None)
}

/// A clip whose objects have other numbers, in all that names them.
fn renumbered(clip: &ObjectClip, numbers: &BTreeMap<u32, u32>) -> Result<ObjectClip> {
    let mut project = scratch()?;
    let (roots, _) = project.paste_as(clip, PasteTarget::Under(None), numbers)?;
    let mut out = project.export_objects(&roots)?;
    // A lone object cannot leave its place: what is copied from under a
    // parent keeps its own transform.
    for (object, own) in out.objects.iter_mut().zip(&clip.objects) {
        if object.parent.is_none() {
            object.transform = own.transform;
            object.world = None;
        }
    }
    out.materials.extend(
        clip.materials
            .iter()
            .map(|(name, material)| (name.clone(), material.clone())),
    );
    Ok(out)
}

impl Prefab {
    /// A short name of what is in the file; another for every change. Copies
    /// of material files are not part of it.
    pub fn stamp(&self) -> String {
        let mut clip = self.clip.clone();
        clip.materials.retain(|name, _| !is_material_file(name));
        let text = serde_json::to_vec(&clip).unwrap_or_default();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in text {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// The same prefab with the numbers its objects had in the file before:
    /// scenes know them by these. `known` tells them of some; others are
    /// found by their names and places.
    pub fn keeping_keys(&self, before: &Prefab, known: &BTreeMap<u32, u32>) -> Result<Self> {
        let there: BTreeSet<u32> = before.clip.objects.iter().map(|own| own.key).collect();
        let mut numbers: BTreeMap<u32, u32> = if known.is_empty() {
            pairs(&self.clip.objects, &before.clip.objects)
        } else {
            known.clone()
        };
        numbers.retain(|_, key| there.contains(key));
        let mut next = there.last().copied().unwrap_or(0).max(before.high_key);
        for object in &self.clip.objects {
            numbers.entry(object.key).or_insert_with(|| {
                next += 1;
                next
            });
        }
        // What names an object that is not in the file must not come to mean
        // one that is.
        let own: BTreeSet<u32> = self.clip.objects.iter().map(|own| own.key).collect();
        let taken: BTreeSet<u32> = numbers.values().copied().collect();
        let mut clip = self.clip.clone();
        for script in clip.objects.iter_mut().flat_map(|own| &mut own.scripts) {
            script.fields.retain(|_, value| {
                let id = crate::object_ref(value);
                id.is_none_or(|id| own.contains(&id) || !taken.contains(&id))
            });
        }
        Ok(Self {
            version: self.version,
            clip: renumbered(&clip, &numbers)?,
            high_key: next,
        })
    }
}

/// An instance beside what its file says it would be.
struct Beside {
    /// Object of the file → object of the scene; those the instance lacks
    /// have numbers nobody has.
    numbers: BTreeMap<u32, u32>,
    /// The file and the instance, by the numbers of the scene.
    file: ObjectClip,
    own: ObjectClip,
}

impl Project {
    /// The objects of an instance by those of the file.
    fn instance_keys(&self, root: u32, own: &ObjectClip, prefab: &Prefab) -> BTreeMap<u32, u32> {
        let there: BTreeSet<u32> = own.objects.iter().map(|object| object.key).collect();
        match self
            .prefab_links
            .get(&root)
            .filter(|link| !link.keys.is_empty())
        {
            Some(link) => {
                let kept = link.keys.iter().filter(|(_, id)| there.contains(id));
                let mut keys: BTreeMap<u32, u32> = kept.map(|(key, id)| (*key, *id)).collect();
                if let Some(first) = prefab.clip.objects.first() {
                    keys.insert(first.key, root);
                }
                keys
            }
            None => pairs(&prefab.clip.objects, &own.objects),
        }
    }

    fn beside(&self, root: u32, prefab: &Prefab) -> Result<Beside> {
        let own = self.export_objects(&[root])?;
        let mut numbers = self.instance_keys(root, &own, prefab);
        let mut next = self.high_id;
        for object in &prefab.clip.objects {
            if let std::collections::btree_map::Entry::Vacant(free) = numbers.entry(object.key) {
                next = next
                    .checked_add(1)
                    .ok_or_else(|| Error("node IDs exhausted".into()))?;
                free.insert(next);
            }
        }
        let file = renumbered(&prefab.clip, &numbers)?;
        Ok(Beside { numbers, file, own })
    }

    /// What an instance has of its own.
    pub fn prefab_overrides(&self, root: u32, prefab: &Prefab) -> Result<Vec<Override>> {
        let Beside { numbers, file, own } = self.beside(root, prefab)?;
        let keys: BTreeMap<u32, u32> = numbers.iter().map(|(key, id)| (*id, *key)).collect();
        let there: BTreeMap<u32, &ClipObject> = own
            .objects
            .iter()
            .map(|object| (object.key, object))
            .collect();
        let mut out = Vec::new();
        let mut gone = BTreeSet::new();
        for object in &file.objects {
            let key = keys.get(&object.key).copied().unwrap_or_default();
            let Some(mine) = there.get(&object.key) else {
                // Children go with it.
                let told = object.parent.is_some_and(|parent| gone.contains(&parent));
                gone.insert(object.key);
                if !told {
                    out.push(Override {
                        token: format!("-{key}"),
                        kind: OverrideKind::Removed,
                        object: None,
                        name: object.name.clone(),
                        path: Vec::new(),
                        before: Value::Null,
                        now: Value::Null,
                    });
                }
                continue;
            };
            let is_root = object.key == root;
            let (before, now) = (open(object, is_root)?, open(mine, is_root)?);
            let mut paths = Vec::new();
            differ(&before, &now, &mut Vec::new(), &mut paths);
            out.extend(paths.into_iter().map(|path| Override {
                token: format!("{key}:{}", written(&path)),
                kind: OverrideKind::Field,
                object: Some(object.key),
                name: mine.name.clone(),
                before: look(&before, &path).clone(),
                now: look(&now, &path).clone(),
                path,
            }));
        }
        let of_file: BTreeSet<u32> = numbers.values().copied().collect();
        for object in &own.objects {
            let below = object
                .parent
                .is_some_and(|parent| !of_file.contains(&parent));
            if !of_file.contains(&object.key) && !below {
                out.push(Override {
                    token: format!("+{}", object.key),
                    kind: OverrideKind::Added,
                    object: Some(object.key),
                    name: object.name.clone(),
                    path: Vec::new(),
                    before: Value::Null,
                    now: Value::Null,
                });
            }
        }
        for (name, material) in &prefab.clip.materials {
            let mine = own.materials.get(name);
            if !is_material_file(name) && mine.is_some_and(|mine| mine != material) {
                out.push(Override {
                    token: format!("={name}"),
                    kind: OverrideKind::Material,
                    object: None,
                    name: name.clone(),
                    path: Vec::new(),
                    before: Value::Null,
                    now: Value::Null,
                });
            }
        }
        Ok(out)
    }

    /// Whether an instance differs from its prefab (besides its own name
    /// and root placement).
    pub fn prefab_modified(&self, root: u32, prefab: &Prefab) -> Result<bool> {
        Ok(!self.prefab_overrides(root, prefab)?.is_empty())
    }

    /// How an instance belongs to its prefab now.
    fn link_now(&self, root: u32, prefab: &Prefab) -> Result<PrefabLink> {
        let mut link = PrefabLink {
            stamp: prefab.stamp(),
            ..Default::default()
        };
        let own = self.export_objects(&[root])?;
        link.keys = self.instance_keys(root, &own, prefab);
        let of_file: BTreeSet<u32> = prefab.clip.objects.iter().map(|own| own.key).collect();
        link.keys.retain(|key, _| of_file.contains(key));
        link.removed = of_file
            .into_iter()
            .filter(|key| !link.keys.contains_key(key))
            .collect();
        for own in self.prefab_overrides(root, prefab)? {
            if let Some((key, path)) = own.token.split_once(':') {
                if let (OverrideKind::Field, Ok(key)) = (own.kind, key.parse()) {
                    link.changes.entry(key).or_default().insert(path.to_owned());
                }
            }
            if own.kind == OverrideKind::Material {
                link.materials.insert(own.name);
            }
        }
        Ok(link)
    }

    /// Instances that belong to the scene, not to another instance's file.
    pub fn own_instances(&self) -> Vec<(u32, String)> {
        let parents: BTreeMap<u32, Option<u32>> = self
            .scene
            .nodes
            .iter()
            .map(|node| (node.id, node.parent))
            .collect();
        let inner = |root: u32| {
            let above = |id: &u32| parents.get(id).copied().flatten();
            let mut line = std::iter::successors(above(&root), above).take(parents.len());
            line.any(|outer| {
                let link = self.prefab_links.get(&outer);
                self.prefabs.contains_key(&outer)
                    && link.is_none_or(|link| link.keys.values().any(|id| *id == root))
            })
        };
        let own = self.prefabs.iter();
        let own = own.filter(|(root, _)| parents.contains_key(root) && !inner(**root));
        own.map(|(root, path)| (*root, path.clone())).collect()
    }

    /// Write down how the instances belong to their prefabs, before the scene
    /// is saved. `prefab` gives a file as the instances were made from it.
    pub fn record_prefab_links(&mut self, prefab: &mut dyn FnMut(&str) -> Option<Prefab>) {
        for (root, path) in self.own_instances() {
            let Some(prefab) = prefab(&path) else {
                // Its file is gone for now: what was known stays.
                continue;
            };
            if let Ok(link) = self.link_now(root, &prefab) {
                self.prefab_links.insert(root, link);
            }
        }
        let prefabs = &self.prefabs;
        self.prefab_links
            .retain(|root, _| prefabs.contains_key(root));
    }

    /// Instances whose files changed since the scene was saved are made from
    /// them again. Returns what could not be done.
    pub fn follow_prefabs(&self, root: &Path) -> (Self, Vec<String>) {
        let mut out = self.clone();
        let mut told = Vec::new();
        let mut files: BTreeMap<String, Option<(Prefab, String)>> = BTreeMap::new();
        for (instance, path) in self.own_instances() {
            let Some(link) = self.prefab_links.get(&instance) else {
                continue;
            };
            let file = files.entry(path.clone()).or_insert_with(|| {
                let prefab = Prefab::load(root, &path).ok()?;
                let stamp = prefab.stamp();
                Some((prefab, stamp))
            });
            let Some((prefab, stamp)) = file else {
                continue;
            };
            if link.stamp == *stamp {
                continue;
            }
            match out.stage_remake(instance, link, prefab) {
                Ok(next) => out = next,
                Err(error) => told.push(format!("{path}: {error}")),
            }
        }
        (out, told)
    }

    /// An instance made anew from `prefab`, with what `link` says is its own.
    /// Objects keep their numbers, so nothing that names them is lost.
    fn stage_remake(&self, root: u32, link: &PrefabLink, prefab: &Prefab) -> Result<Self> {
        let path = self
            .prefabs
            .get(&root)
            .cloned()
            .ok_or_else(|| Error("the object is not a prefab instance".into()))?;
        let mut known = self.clone();
        known.prefab_links.insert(root, link.clone());
        let Beside { numbers, file, own } = known.beside(root, prefab)?;
        let mine: BTreeMap<u32, &ClipObject> = own
            .objects
            .iter()
            .map(|object| (object.key, object))
            .collect();
        let keys: BTreeMap<u32, u32> = numbers.iter().map(|(key, id)| (*id, *key)).collect();
        let mut objects: Vec<ClipObject> = Vec::new();
        for object in &file.objects {
            let key = keys.get(&object.key).copied().unwrap_or_default();
            if link.removed.contains(&key) {
                continue;
            }
            let Some(before) = mine.get(&object.key) else {
                objects.push(object.clone());
                continue;
            };
            let is_root = object.key == root;
            let mut value = open(object, is_root)?;
            let now = open(before, is_root)?;
            for path in link.changes.get(&key).into_iter().flatten() {
                give(&mut value, &now, &read(path));
            }
            // The root's own place comes from the scene.
            objects.push(close(value, if is_root { before } else { object })?);
        }
        let of_link: BTreeSet<u32> = link.keys.values().copied().collect();
        let added = own.objects.iter();
        let added = added.filter(|object| !of_link.contains(&object.key) && object.key != root);
        objects.extend(added.cloned());
        let mut materials = file.materials;
        for (name, material) in own.materials {
            if link.materials.contains(&name) || !materials.contains_key(&name) {
                materials.insert(name, material);
            }
        }
        let clip = ObjectClip {
            version: file.version,
            objects: in_order(root, objects),
            materials,
        };
        let mut out = self.stage_exchange(root, &clip)?;
        out.prefabs.insert(root, path);
        let next = out.link_now(root, prefab);
        // Objects the file has new are known by their numbers there.
        let there: BTreeSet<u32> = clip.objects.iter().map(|object| object.key).collect();
        let mut link = next.unwrap_or_default();
        link.keys = numbers
            .into_iter()
            .filter(|(_, id)| there.contains(id))
            .collect();
        out.prefab_links.insert(root, link);
        let link = out.link_now(root, prefab)?;
        out.prefab_links.insert(root, link);
        out.validated_scene()?;
        Ok(out)
    }

    /// Put `clip`, whose objects have the numbers they are to have here, in
    /// place of an object and all below it.
    fn stage_exchange(&self, root: u32, clip: &ObjectClip) -> Result<Self> {
        let index = self.scene.nodes.iter().position(|node| node.id == root);
        let index = index.ok_or_else(|| Error("unknown prefab object".into()))?;
        let original = self.scene.nodes[index].clone();
        let old: BTreeSet<u32> = self
            .export_objects(&[root])?
            .objects
            .iter()
            .map(|object| object.key)
            .collect();
        let mut out = self.clone();
        let links = out.prefab_links.clone();
        out.part_with(&old);
        let materials = &mut out.surfaces.materials;
        for (name, material) in &clip.materials {
            // Files are read by themselves, not from copies.
            if !is_material_file(name) || !materials.contains_key(name) {
                materials.insert(name.clone(), material.clone());
            }
        }
        let numbers = clip.objects.iter().map(|object| (object.key, object.key));
        out.paste_as(clip, PasteTarget::Under(None), &numbers.collect())?;
        let nodes = &mut out.scene.nodes;
        let first = nodes.iter().position(|node| node.id == root);
        let first = first.ok_or_else(|| Error("lost prefab root".into()))?;
        nodes[first].name = original.name;
        nodes[first].parent = original.parent;
        nodes[first].transform.translation = original.transform.translation;
        nodes[first].transform.rotation = original.transform.rotation;
        let block: Vec<_> = nodes.drain(first..).collect();
        let at = nodes.len().min(
            // Those before it that are still there.
            self.scene.nodes[..index]
                .iter()
                .filter(|node| !old.contains(&node.id))
                .count(),
        );
        nodes.splice(at..at, block);
        let there: BTreeSet<u32> = out.scene.nodes.iter().map(|node| node.id).collect();
        out.prefab_links = links;
        out.prefab_links.retain(|id, _| there.contains(id));
        let main = out.cameras.main;
        if main.is_some_and(|id| !out.cameras.components.contains_key(&id)) {
            out.cameras.main = out.cameras.components.keys().next().copied();
        }
        out.settle_extras();
        Ok(out)
    }

    /// Replace an instance's content from its prefab, keeping the root's
    /// id, name, parent, place and that in the hierarchy.
    pub fn stage_revert_instance(&self, root: u32, prefab: &Prefab) -> Result<Self> {
        if !self.prefabs.contains_key(&root) {
            return Err(Error("the object is not a prefab instance".into()));
        }
        let Beside {
            numbers,
            mut file,
            own,
        } = self.beside(root, prefab)?;
        if let (Some(first), Some(mine)) = (file.objects.first_mut(), own.objects.first()) {
            *first = close(open(first, true)?, mine)?;
        }
        let path = self.prefabs[&root].clone();
        let mut out = self.stage_exchange(root, &file)?;
        out.prefabs.insert(root, path);
        out.prefab_links.insert(
            root,
            PrefabLink {
                keys: numbers,
                stamp: prefab.stamp(),
                ..Default::default()
            },
        );
        out.validated_scene()?;
        Ok(out)
    }

    /// Every instance of `path` follows its file from `before` to `now`;
    /// what an instance has of its own stays.
    pub fn stage_update_instances(
        &self,
        path: &str,
        before: &Prefab,
        now: &Prefab,
    ) -> Result<Self> {
        self.update_but(None, path, before, now)
    }

    fn update_but(
        &self,
        done: Option<u32>,
        path: &str,
        before: &Prefab,
        now: &Prefab,
    ) -> Result<Self> {
        let mut out = self.clone();
        for (root, linked) in self.own_instances() {
            if linked == path && Some(root) != done {
                let link = out.link_now(root, before)?;
                out = out.stage_remake(root, &link, now)?;
            }
        }
        Ok(out)
    }

    /// An instance as its prefab, with the numbers the file `before` has.
    /// The second value is the same scene, which knows new objects by them.
    pub fn export_instance(&self, root: u32, before: &Prefab) -> Result<(Prefab, Self)> {
        let own = self.export_objects(&[root])?;
        let keys = self.instance_keys(root, &own, before);
        let known = keys.iter().map(|(key, id)| (*id, *key)).collect();
        let whole = self.export_prefab(root)?;
        let ids: Vec<u32> = whole.clip.objects.iter().map(|object| object.key).collect();
        let prefab = whole.keeping_keys(before, &known)?;
        let mut out = self.clone();
        let numbers = prefab.clip.objects.iter().map(|object| object.key);
        out.prefab_links.insert(
            root,
            PrefabLink {
                keys: numbers.zip(ids).collect(),
                stamp: prefab.stamp(),
                ..Default::default()
            },
        );
        Ok((prefab, out))
    }

    /// The prefab with one thing of an instance taken over.
    pub fn stage_apply_override(&self, root: u32, token: &str, prefab: &Prefab) -> Result<Prefab> {
        let mut link = self.link_now(root, prefab)?;
        // Everything but this goes back to the file; what is left is it.
        let one = Token::parse(token)?;
        let known = one.of(&link);
        if !known && !matches!(one, Token::Added(_)) {
            return Err(Error("the instance has no such change any more".into()));
        }
        one.alone(&mut link);
        let mut single = self.stage_remake(root, &link, prefab)?;
        single.forget_added(root, prefab, one.added())?;
        Ok(single.export_instance(root, prefab)?.0.placed_as(prefab))
    }

    /// The scene after [`Project::stage_apply_override`] wrote `now` over
    /// `before`: the other instances follow, and this one knows an object it
    /// gave by its number in the file.
    pub fn stage_take_override(
        &self,
        root: u32,
        token: &str,
        path: &str,
        before: &Prefab,
        now: &Prefab,
    ) -> Result<Self> {
        let Token::Added(id) = Token::parse(token)? else {
            return self.stage_update_instances(path, before, now);
        };
        let mut link = self.link_now(root, before)?;
        let old: BTreeSet<u32> = before.clip.objects.iter().map(|own| own.key).collect();
        let whole = |own: &&ClipObject| !old.contains(&own.key);
        let new: Vec<ClipObject> = now.clip.objects.iter().filter(whole).cloned().collect();
        let mine = self.export_objects(&[id])?;
        link.keys.extend(pairs(&new, &mine.objects));
        // This one goes by itself: the file before does not know its keys.
        let out = self.stage_remake(root, &link, now)?;
        out.update_but(Some(root), path, before, now)
    }

    /// One thing of an instance as its file has it.
    pub fn stage_revert_override(&self, root: u32, token: &str, prefab: &Prefab) -> Result<Self> {
        let mut link = self.link_now(root, prefab)?;
        match Token::parse(token)? {
            Token::Added(id) => {
                if !self
                    .export_objects(&[root])?
                    .objects
                    .iter()
                    .any(|own| own.key == id)
                {
                    return Err(Error("the instance has no such object any more".into()));
                }
                return Ok(self.stage_delete(id)?.0);
            }
            one if !one.of(&link) => {
                return Err(Error("the instance has no such change any more".into()))
            }
            Token::Field(key, path) => {
                let paths = link.changes.entry(key).or_default();
                paths.remove(&path);
            }
            Token::Removed(key) => {
                // With all that was below it.
                let mut back = BTreeSet::from([key]);
                for object in &prefab.clip.objects {
                    if object.parent.is_some_and(|parent| back.contains(&parent)) {
                        back.insert(object.key);
                    }
                }
                link.removed.retain(|key| !back.contains(key));
            }
            Token::Material(name) => {
                link.materials.remove(&name);
            }
        }
        self.stage_remake(root, &link, prefab)
    }

    /// Take objects out of an instance that the file does not have.
    fn forget_added(&mut self, root: u32, prefab: &Prefab, but: Option<u32>) -> Result<()> {
        for own in self.prefab_overrides(root, prefab)? {
            if own.kind == OverrideKind::Added && own.object != but {
                if let Some(id) = own.object {
                    *self = self.stage_delete(id)?.0;
                }
            }
        }
        Ok(())
    }

    /// Links of pasted instances: a copy belongs to the file as the one it
    /// was copied from does.
    pub(crate) fn copy_links(&mut self, clip: &ObjectClip, numbers: &BTreeMap<u32, u32>) {
        for object in clip.objects.iter().filter(|object| object.prefab.is_some()) {
            let Some(copy) = numbers.get(&object.key).filter(|copy| **copy != object.key) else {
                continue;
            };
            let same = self.prefabs.get(&object.key) == object.prefab.as_ref();
            let Some(link) = self.prefab_links.get(&object.key).filter(|_| same) else {
                continue;
            };
            let keys = link.keys.iter();
            let keys = keys.filter_map(|(key, id)| Some((*key, *numbers.get(id)?)));
            let link = PrefabLink {
                keys: keys.collect(),
                ..link.clone()
            };
            self.prefab_links.insert(*copy, link);
        }
    }
}

impl Prefab {
    /// Where the root stands in the file stays when an instance goes there.
    pub fn placed_as(mut self, before: &Prefab) -> Self {
        if let (Some(own), Some(old)) = (self.clip.objects.first_mut(), before.clip.objects.first())
        {
            own.name = old.name.clone();
            own.transform.translation = old.transform.translation;
            own.transform.rotation = old.transform.rotation;
            let rect = old.ui.as_ref().and_then(|ui| ui.rect_transforms.get(&0));
            if let (Some(ui), Some(rect)) = (&mut own.ui, rect) {
                ui.rect_transforms.insert(0, *rect);
            }
        }
        self
    }
}

/// [`Override::token`], read.
enum Token {
    Field(u32, String),
    Added(u32),
    Removed(u32),
    Material(String),
}

impl Token {
    fn parse(token: &str) -> Result<Self> {
        let number = |text: &str| text.parse::<u32>().ok();
        let read = match token.split_at_checked(1) {
            Some(("+", id)) => number(id).map(Self::Added),
            Some(("-", key)) => number(key).map(Self::Removed),
            Some(("=", name)) => Some(Self::Material(name.to_owned())),
            _ => token
                .split_once(':')
                .and_then(|(key, path)| Some(Self::Field(number(key)?, path.to_owned()))),
        };
        read.ok_or_else(|| Error(format!("no change of an instance is called {token}")))
    }

    fn of(&self, link: &PrefabLink) -> bool {
        match self {
            Self::Field(key, path) => link.changes.get(key).is_some_and(|own| own.contains(path)),
            Self::Added(_) => false,
            Self::Removed(key) => link.removed.contains(key),
            Self::Material(name) => link.materials.contains(name),
        }
    }

    fn added(&self) -> Option<u32> {
        match self {
            Self::Added(id) => Some(*id),
            _ => None,
        }
    }

    /// Leave nothing but this in a link.
    fn alone(&self, link: &mut PrefabLink) {
        let changes = std::mem::take(&mut link.changes);
        let removed = std::mem::take(&mut link.removed);
        link.materials.clear();
        match self {
            Self::Field(key, path) => {
                link.changes.insert(*key, BTreeSet::from([path.clone()]));
            }
            Self::Removed(key) => {
                link.removed = removed;
                link.removed
                    .retain(|own| own == key || !link.keys.contains_key(own));
            }
            Self::Material(name) => {
                link.materials.insert(name.clone());
            }
            Self::Added(_) => drop(changes),
        }
    }
}

/// Parents before their children; what lost its parent goes under the root.
fn in_order(root: u32, objects: Vec<ClipObject>) -> Vec<ClipObject> {
    let there: BTreeSet<u32> = objects.iter().map(|object| object.key).collect();
    let mut rest: Vec<ClipObject> = objects;
    for object in &mut rest {
        if object.key == root {
            object.parent = None;
        } else if object.parent.is_none_or(|parent| !there.contains(&parent)) {
            object.parent = Some(root);
        }
        object.source_parent = None;
    }
    let mut placed = BTreeSet::new();
    let mut out: Vec<ClipObject> = Vec::with_capacity(rest.len());
    while !rest.is_empty() {
        let ready = |object: &ClipObject| {
            object.key == root || object.parent.is_some_and(|parent| placed.contains(&parent))
        };
        let (mut now, later): (Vec<_>, Vec<_>) = rest.into_iter().partition(ready);
        rest = later;
        if now.is_empty() {
            // Under each other in a ring: the first goes to the root.
            rest[0].parent = Some(root);
            continue;
        }
        placed.extend(now.iter().map(|object| object.key));
        out.append(&mut now);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LightKind, LightSettings, ScriptComponent};
    use axiom_scene::{Document, Node, Scene, Transform};
    use serde_json::json;

    fn node(id: u32, name: &str, parent: Option<u32>) -> Node {
        Node {
            id,
            name: name.into(),
            parent,
            transform: Transform::default(),
            asset: None,
        }
    }

    /// A soldier with a gun and a lamp on it, twice in a scene, and somebody
    /// else who names his gun.
    fn scene() -> (Project, Prefab, u32, u32) {
        let nodes = vec![
            node(1, "Soldier", None),
            node(2, "Gun", Some(1)),
            node(3, "Lamp", Some(2)),
            node(4, "Hat", Some(1)),
            node(9, "Other", None),
        ];
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut project = Project::from_scene(Path::new("."), &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3, 4, 9]);
        let lamp = LightSettings::new(LightKind::Point);
        project.lights.components.insert(3, lamp);
        let mut mind = ScriptComponent::new("Mind.rhai");
        mind.fields.insert("speed".into(), json!(2.0));
        mind.fields.insert("gun".into(), json!({ "id": 2 }));
        project.scripts.insert(1, vec![mind]);
        let prefab = project.export_prefab(1).unwrap();
        let linked = project.stage_link_prefab(1, "S.aprefab").unwrap();
        let (mut project, copy) = linked
            .stage_instantiate(&prefab, "S.aprefab", None, Some([5.0, 0.0, 0.0]))
            .unwrap();
        let gun = child(&project, copy, "Gun");
        let mut other = ScriptComponent::new("Other.rhai");
        other.fields.insert("gun".into(), json!({ "id": gun }));
        project.scripts.insert(9, vec![other]);
        (project, prefab, copy, gun)
    }

    fn child(project: &Project, parent: u32, name: &str) -> u32 {
        let mut nodes = project.scene.nodes.iter();
        let found = nodes.find(|node| node.parent == Some(parent) && node.name == name);
        found.unwrap_or_else(|| panic!("no {name}")).id
    }

    fn of(project: &mut Project, id: u32) -> &mut Node {
        let mut nodes = project.scene.nodes.iter_mut();
        nodes.find(|node| node.id == id).unwrap()
    }

    fn tokens(project: &Project, root: u32, prefab: &Prefab) -> Vec<String> {
        let own = project.prefab_overrides(root, prefab).unwrap();
        own.into_iter().map(|own| own.token).collect()
    }

    /// The prefab with its lamp brighter, the gun elsewhere, the hat gone and
    /// a badge.
    fn changed(prefab: &Prefab) -> Prefab {
        let mut out = prefab.clone();
        let objects = &mut out.clip.objects;
        objects.retain(|own| own.name != "Hat");
        for own in objects.iter_mut() {
            if own.name == "Lamp" {
                own.light.as_mut().unwrap().intensity = 50.0;
                own.light.as_mut().unwrap().range = 33.0;
            }
            if own.name == "Gun" {
                own.transform.translation = [0.0, 1.0, 0.0];
            }
            if own.name == "Soldier" {
                own.scripts[0].fields.insert("speed".into(), json!(4.0));
                own.scripts[0].fields.insert("lives".into(), json!(3));
            }
        }
        let mut badge = objects.last().unwrap().clone();
        (badge.key, badge.parent, badge.name) = (77, Some(1), "Badge".into());
        badge.light = None;
        objects.push(badge);
        out
    }

    #[test]
    fn instances_follow_the_file_and_keep_what_is_their_own() {
        let (mut project, prefab, copy, gun) = scene();
        assert!(tokens(&project, 1, &prefab).is_empty());
        assert!(tokens(&project, copy, &prefab).is_empty());
        // Its own: name and place, a renamed child, one number, an object.
        of(&mut project, copy).name = "Ivan".into();
        of(&mut project, copy).transform.rotation = [0.0, 1.0, 0.0];
        of(&mut project, gun).name = "Rifle".into();
        let lamp = child(&project, gun, "Lamp");
        project.lights.components.get_mut(&lamp).unwrap().range = 5.0;
        project.scripts.get_mut(&copy).unwrap()[0]
            .fields
            .insert("speed".into(), json!(9.0));
        project.scene.nodes.push(node(100, "Flag", Some(gun)));
        project.empty_nodes.insert(100);
        project.high_id = 100;
        assert_eq!(
            tokens(&project, copy, &prefab),
            [
                "1:/scripts/Mind.rhai#0/fields/speed",
                "2:/name",
                "3:/light/range",
                "+100"
            ]
        );
        let next = changed(&prefab);
        let after = project
            .stage_update_instances("S.aprefab", &prefab, &next)
            .unwrap();
        let light = |id: u32| after.lights.components[&id];
        assert_eq!((light(lamp).intensity, light(lamp).range), (50.0, 5.0));
        assert_eq!((light(3).intensity, light(3).range), (50.0, 33.0));
        let node = |id: u32| after.scene.nodes.iter().find(|own| own.id == id).unwrap();
        assert_eq!(node(copy).name, "Ivan");
        assert_eq!(node(copy).transform.translation, [5.0, 0.0, 0.0]);
        assert_eq!(node(copy).transform.rotation, [0.0, 1.0, 0.0]);
        assert_eq!(
            (node(gun).name.as_str(), node(gun).parent),
            ("Rifle", Some(copy))
        );
        assert_eq!(node(gun).transform.translation, [0.0, 1.0, 0.0]);
        assert_eq!(node(100).parent, Some(gun));
        child(&after, copy, "Badge");
        assert!(!after.scene.nodes.iter().any(|own| own.name == "Hat"));
        let fields = &after.scripts[&copy][0].fields;
        assert_eq!(
            (&fields["speed"], &fields["lives"]),
            (&json!(9.0), &json!(3))
        );
        assert_eq!(fields["gun"], json!({ "id": gun }));
        // Who named its gun still does.
        assert_eq!(after.scripts[&9][0].fields["gun"], json!({ "id": gun }));
        assert_eq!(tokens(&after, copy, &next), tokens(&project, copy, &prefab));
        assert!(tokens(&after, 1, &next).is_empty());
        assert_eq!(
            after.scene.nodes.iter().position(|own| own.id == 9),
            Some(4)
        );
    }

    /// The scene was saved, its prefab changed while it was closed.
    #[test]
    fn a_scene_that_was_closed_follows_when_it_is_opened() {
        let root = std::env::temp_dir().join(format!("axiom-follow-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (mut project, prefab, copy, gun) = scene();
        prefab.save(&root, "S.aprefab").unwrap();
        let hat = child(&project, copy, "Hat");
        project = project
            .stage_delete(child(&project, gun, "Lamp"))
            .unwrap()
            .0;
        project.tags.insert(hat, "warm".into());
        project.record_prefab_links(&mut |path| Prefab::load(&root, path).ok());
        let text = serde_json::to_vec(&project).unwrap();
        let read = Project::from_json(&text).unwrap();
        assert_eq!(read.prefab_links, project.prefab_links);
        let (same, told) = read.follow_prefabs(&root);
        assert!(told.is_empty() && same.scene.nodes == read.scene.nodes);
        let mut next = changed(&prefab);
        next.clip.objects.push(prefab.clip.objects[2].clone());
        assert_eq!(prefab.clip.objects[2].name, "Hat");
        next.save(&root, "S.aprefab").unwrap();
        let (after, told) = read.follow_prefabs(&root);
        assert!(told.is_empty(), "{told:?}");
        // The lamp it had thrown away stays away.
        assert!(!after.scene.nodes.iter().any(|own| own.parent == Some(gun)));
        assert_eq!(after.tags[&hat], "warm");
        child(&after, copy, "Badge");
        assert_eq!(after.lights.components[&3].intensity, 50.0);
        assert_eq!(after.follow_prefabs(&root).0.scene.nodes, after.scene.nodes);
        // A scene of before links has nothing taken from it or changed.
        let mut old = read.clone();
        old.prefab_links.clear();
        assert_eq!(old.follow_prefabs(&root).0.scene.nodes, old.scene.nodes);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_change_is_taken_over_or_taken_back() {
        let (mut project, prefab, copy, gun) = scene();
        let lamp = child(&project, gun, "Lamp");
        let own = project.lights.components.get_mut(&lamp).unwrap();
        (own.range, own.intensity) = (5.0, 6.0);
        project = project
            .stage_delete(child(&project, copy, "Hat"))
            .unwrap()
            .0;
        project.scene.nodes.push(node(100, "Flag", Some(gun)));
        project.scene.nodes.push(node(101, "Cloth", Some(100)));
        project.empty_nodes.extend([100, 101]);
        project.high_id = 101;
        let all = tokens(&project, copy, &prefab);
        assert_eq!(all, ["-4", "3:/light/intensity", "3:/light/range", "+100"]);
        // Every one alone in the file: then the rest is left.
        for token in &all {
            let file = project.stage_apply_override(copy, token, &prefab).unwrap();
            let after = project
                .stage_take_override(copy, token, "S.aprefab", &prefab, &file)
                .unwrap();
            let left: Vec<String> = all.iter().filter(|own| *own != token).cloned().collect();
            let now = tokens(&after, copy, &file);
            assert_eq!(now, left, "{token}");
            // The other instance has it as well, and nothing more.
            assert!(tokens(&after, 1, &file).is_empty(), "{token}");
            let back = project.stage_revert_override(copy, token, &prefab).unwrap();
            assert_eq!(tokens(&back, copy, &prefab), left, "{token}");
        }
        assert!(project
            .stage_revert_override(copy, "3:/light/color", &prefab)
            .is_err());
        assert!(project
            .stage_apply_override(copy, "nonsense", &prefab)
            .is_err());
        // All at once.
        let (file, known) = project.export_instance(copy, &prefab).unwrap();
        assert!(tokens(&known, copy, &file).is_empty());
        let names = |of: &Prefab| {
            of.clip
                .objects
                .iter()
                .map(|own| own.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&file)[..3], [1, 2, 3]);
        let after = known.stage_update_instances("S.aprefab", &prefab, &file);
        let after = after.unwrap();
        assert!(tokens(&after, 1, &file).is_empty());
        child(&after, 2, "Flag");
    }

    #[test]
    fn copies_of_instances_know_where_they_come_from() {
        let (mut project, prefab, copy, gun) = scene();
        of(&mut project, gun).name = "Rifle".into();
        let clip = project.export_objects(&[copy]).unwrap();
        let (after, roots) = project.stage_paste(&clip, PasteTarget::Beside).unwrap();
        assert_eq!(tokens(&after, roots[0], &prefab), ["2:/name"]);
    }
}
