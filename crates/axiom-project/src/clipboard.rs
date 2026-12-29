//! Copy, paste and duplicate of objects with their components. A clip is a
//! portable JSON value (tools keep it, e.g. an editor clipboard plugin) so
//! objects can be pasted into another scene of the same asset root.
use super::{CameraSettings, Project};
use axiom_assets::surfaces::SurfaceMaterial;
use axiom_core::{Error, Result};
use axiom_game::{BodyPhysics, BodySpec, ColliderShape, CollisionFilter};
use axiom_scene::{Node, Scene, Transform};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Version 1 had the angles of old scenes ([`axiom_scene::angles_of_old`]),
/// and up to 2 the sizes of texts were those of whole lines.
pub const CLIP_VERSION: u32 = 3;
const MAX_CLIP_OBJECTS: usize = axiom_scene::MAX_NODES;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "AsWritten")]
pub struct ObjectClip {
    pub version: u32,
    /// Parents before their children.
    pub objects: Vec<ClipObject>,
    /// Definitions of the named materials the objects use.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, SurfaceMaterial>,
}

/// Objects as they are in their file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "ObjectClip")]
struct AsWritten {
    version: u32,
    objects: Vec<ClipObject>,
    #[serde(default)]
    materials: BTreeMap<String, SurfaceMaterial>,
}

impl From<AsWritten> for ObjectClip {
    fn from(own: AsWritten) -> Self {
        let mut objects = own.objects;
        for object in &mut objects {
            object.transform = object.transform.of_version(own.version);
            object.world = object.world.map(|world| world.of_version(own.version));
            if own.version < 3 {
                let texts = object.ui.iter_mut().flat_map(|ui| ui.texts.values_mut());
                texts.for_each(|text| text.line_sized = true);
            }
        }
        let known = (1..=CLIP_VERSION).contains(&own.version);
        Self {
            version: if known { CLIP_VERSION } else { own.version },
            objects,
            materials: own.materials,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipObject {
    /// Id in the source scene; links children to parents inside the clip.
    pub key: u32,
    /// Parent key inside the clip; `None` for a copied root.
    #[serde(default)]
    pub parent: Option<u32>,
    /// Source parent of a copied root (duplicates go next to the original).
    #[serde(default)]
    pub source_parent: Option<u32>,
    pub name: String,
    /// Local transform; a copied root also keeps its world transform.
    pub transform: Transform,
    #[serde(default)]
    pub world: Option<Transform>,
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default)]
    pub empty: bool,
    #[serde(default)]
    pub camera: Option<CameraSettings>,
    #[serde(default)]
    pub light: Option<crate::LightSettings>,
    #[serde(default)]
    pub audio: Option<crate::AudioSourceSettings>,
    /// Audio Listener, Reverb Zone and filters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_effects: Option<crate::AudioEffectSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub particles: Option<crate::ParticleSettings>,
    /// Effect components, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<crate::EffectComponents>,
    /// Event components, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<crate::EventComponents>,
    /// Player Input components, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<crate::PlayerComponents>,
    /// Layout components, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<crate::UiComponents>,
    /// Renderer settings, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meshes: Option<crate::MeshComponents>,
    /// Navigation components, keyed by 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub navigation: Option<crate::NavComponents>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animator: Option<crate::AnimatorSettings>,
    /// A legacy Animation component.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<crate::AnimatorSettings>,
    /// Constraints, keyed by 0 (references keep their ids).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<crate::ConstraintComponents>,
    /// Joints, controllers, wheels…, keyed by 0 (references keep ids).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<crate::PhysicsComponents>,
    /// Switched off at the start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Prefab file of an instance root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    /// The object's first script in clips made before several scripts
    /// per object; read for compatibility, written as `scripts`.
    #[serde(default, skip_serializing)]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<crate::ScriptComponent>,
    #[serde(default)]
    pub collider: Option<ClipCollider>,
    /// Holds one more component of this kind for its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<crate::Repeatable>,
    #[serde(default)]
    pub material: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipCollider {
    pub half_extents: [f32; 3],
    #[serde(default)]
    pub shape: ColliderShape,
    #[serde(default)]
    pub collision: CollisionFilter,
    #[serde(default)]
    pub dynamic: bool,
    #[serde(default, skip_serializing_if = "BodyPhysics::is_default")]
    pub physics: BodyPhysics,
    #[serde(default, skip_serializing_if = "crate::ColliderExtra::is_default")]
    pub extra: crate::ColliderExtra,
}

/// Where pasted roots go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteTarget {
    /// Next to the originals (same parent, same local transform) — Duplicate.
    Beside,
    /// Under `parent` (`None`: scene root), keeping world transforms.
    Under(Option<u32>),
}

impl Project {
    /// Copy objects with their children and components. Ids under an
    /// already copied ancestor are skipped.
    pub fn export_objects(&self, ids: &[u32]) -> Result<ObjectClip> {
        let exists: BTreeSet<u32> = self.scene.nodes.iter().map(|node| node.id).collect();
        if ids.is_empty() {
            return Err(Error("nothing to copy".into()));
        }
        if let Some(id) = ids.iter().find(|id| !exists.contains(id)) {
            return Err(Error(format!("unknown object {id}")));
        }
        let parent_of: BTreeMap<u32, Option<u32>> = self
            .scene
            .nodes
            .iter()
            .map(|node| (node.id, node.parent))
            .collect();
        let chosen: BTreeSet<u32> = ids.iter().copied().collect();
        let under_chosen = |id: u32| {
            let mut current = parent_of.get(&id).copied().flatten();
            while let Some(parent) = current {
                if chosen.contains(&parent) {
                    return true;
                }
                current = parent_of.get(&parent).copied().flatten();
            }
            false
        };
        let roots: Vec<u32> = self
            .scene
            .nodes
            .iter()
            .map(|node| node.id)
            .filter(|id| chosen.contains(id) && !under_chosen(*id))
            .collect();
        let chosen_roots: BTreeSet<u32> = roots.iter().copied().collect();
        // World transforms of the roots.
        let mut scratch = Scene::new(self.scene.clone())?;
        for &root in &roots {
            scratch.reparent_preserving_world(root, None)?;
        }
        let worlds: BTreeMap<u32, Transform> = scratch
            .document()
            .nodes
            .iter()
            .filter(|node| chosen_roots.contains(&node.id))
            .map(|node| (node.id, node.transform))
            .collect();
        // Asked once for each object: looked up, not searched for.
        let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for node in &self.scene.nodes {
            if let Some(parent) = node.parent {
                children.entry(parent).or_default().push(node.id);
            }
        }
        let bodies = self.rules.iter().flat_map(|rules| &rules.bodies);
        let bodies: BTreeMap<u32, &axiom_game::BodySpec> =
            bodies.map(|body| (body.node, body)).collect();
        let mut order = Vec::new();
        let mut queue: std::collections::VecDeque<u32> = roots.iter().copied().collect();
        while let Some(id) = queue.pop_front() {
            order.push(id);
            if order.len() > MAX_CLIP_OBJECTS {
                return Err(Error("too many objects to copy".into()));
            }
            queue.extend(children.get(&id).into_iter().flatten());
        }
        let mut clip = ObjectClip {
            version: CLIP_VERSION,
            objects: Vec::with_capacity(order.len()),
            materials: BTreeMap::new(),
        };
        let nodes = self.nodes_by_id();
        for id in order {
            let node = *nodes.get(&id).expect("listed node");
            let root = chosen_roots.contains(&id);
            let material = self.surfaces.assignments.get(&id).cloned();
            if let Some(name) = &material {
                if let Some(definition) = self.surfaces.materials.get(name) {
                    clip.materials.insert(name.clone(), definition.clone());
                }
            }
            clip.objects.push(ClipObject {
                key: id,
                parent: if root { None } else { node.parent },
                source_parent: if root { node.parent } else { None },
                name: node.name.clone(),
                transform: node.transform,
                world: worlds.get(&id).copied(),
                asset: node.asset.clone(),
                empty: self.empty_nodes.contains(&id),
                camera: self.cameras.components.get(&id).copied(),
                light: self.lights.components.get(&id).copied(),
                audio: self.audio.components.get(&id).cloned(),
                audio_effects: self.audio_effects.components.get(&id).copied(),
                particles: self.particles.components.get(&id).cloned(),
                effects: Some(self.effects.rekey(|key| (key == id).then_some(0)))
                    .filter(|effects| !effects.is_empty()),
                events: Some(self.events.rekey(|key| (key == id).then_some(0)))
                    .filter(|events| !events.is_empty()),
                players: Some(self.players.rekey(|key| (key == id).then_some(0)))
                    .filter(|players| !players.is_empty()),
                ui: Some(self.ui.rekey(|key| (key == id).then_some(0))).filter(|ui| !ui.is_empty()),
                meshes: Some(self.meshes.rekey(|key| (key == id).then_some(0)))
                    .filter(|meshes| !meshes.is_empty()),
                // References keep the original ids; pasting maps them.
                navigation: Some({
                    let mut navigation = crate::NavComponents::default();
                    navigation.copy_object(&self.navigation, id, 0, &|_| None);
                    navigation
                })
                .filter(|navigation| !navigation.is_empty()),
                animator: self.animators.components.get(&id).cloned(),
                animation: self.animators.legacy.get(&id).cloned(),
                constraints: Some({
                    let mut constraints = crate::ConstraintComponents::default();
                    constraints.copy_object(&self.constraints, id, 0, &|_| None);
                    constraints
                })
                .filter(|constraints| !constraints.is_empty()),
                physics: Some({
                    let mut physics = crate::PhysicsComponents::default();
                    physics.copy_object(&self.physics, id, 0, &|other| other);
                    physics
                })
                .filter(|physics| !physics.is_empty()),
                prefab: self.prefabs.get(&id).cloned(),
                inactive: self.inactive.contains(&id),
                tag: self.tags.get(&id).cloned(),
                script: None,
                scripts: self.scripts.get(&id).cloned().unwrap_or_default(),
                collider: bodies.get(&id).map(|body| ClipCollider {
                    half_extents: body.half_extents,
                    shape: body.shape,
                    collision: body.collision,
                    dynamic: body.dynamic,
                    physics: body.physics,
                    extra: body.collider.clone(),
                }),
                extra: self.extras.get(&id).map(|extra| extra.component),
                material,
            });
        }
        Ok(clip)
    }

    /// A candidate with the clip's objects added under new ids; returns the
    /// new ids of the pasted roots. Names stay as copied (like Unity).
    pub fn stage_paste(&self, clip: &ObjectClip, target: PasteTarget) -> Result<(Self, Vec<u32>)> {
        if clip.version != CLIP_VERSION {
            return Err(Error(format!("unsupported clip version {}", clip.version)));
        }
        if clip.objects.is_empty() || clip.objects.len() > MAX_CLIP_OBJECTS {
            return Err(Error("the clip has no objects or too many".into()));
        }
        if let PasteTarget::Under(Some(parent)) = target {
            if !self.scene.nodes.iter().any(|node| node.id == parent) {
                return Err(Error("unknown paste parent".into()));
            }
        }
        let mut candidate = self.clone();
        let roots = candidate.paste_objects(clip, target)?;
        candidate.settle_extras();
        candidate.validated_scene()?;
        candidate.surfaces.validate()?;
        Ok((candidate, roots))
    }

    /// Add the clip's objects under new ids without validating the result
    /// (the caller does, after its last change).
    pub(crate) fn paste_objects(
        &mut self,
        clip: &ObjectClip,
        target: PasteTarget,
    ) -> Result<Vec<u32>> {
        Ok(self.paste_as(clip, target, &BTreeMap::new())?.0)
    }

    /// The same with the ids some objects are to have, by their keys. Returns
    /// the roots and the ids of all.
    pub(crate) fn paste_as(
        &mut self,
        clip: &ObjectClip,
        target: PasteTarget,
        chosen: &BTreeMap<u32, u32>,
    ) -> Result<(Vec<u32>, BTreeMap<u32, u32>)> {
        let known: BTreeSet<u32> = self.scene.nodes.iter().map(|node| node.id).collect();
        let candidate = self;
        let mut ids: BTreeMap<u32, u32> = BTreeMap::new();
        let mut roots = Vec::new();
        // Events, UI and effects by their old ids, to map their references.
        let mut events = crate::EventComponents::default();
        let mut ui = crate::UiComponents::default();
        let mut effects = crate::EffectComponents::default();
        for object in &clip.objects {
            let id = match chosen.get(&object.key) {
                Some(id) if known.contains(id) || *id == 0 => {
                    return Err(Error(format!("the number {id} is taken")));
                }
                Some(id) => *id,
                None => candidate
                    .high_id
                    .checked_add(1)
                    .ok_or_else(|| Error("node IDs exhausted".into()))?,
            };
            if ids.insert(object.key, id).is_some() {
                return Err(Error("duplicate key in clip".into()));
            }
            candidate.high_id = candidate.high_id.max(id);
            let (parent, transform) = match object.parent {
                Some(key) => (
                    Some(
                        *ids.get(&key)
                            .ok_or_else(|| Error("clip lists a child before its parent".into()))?,
                    ),
                    object.transform,
                ),
                None => {
                    roots.push(id);
                    // Beside the original when its parent is still here;
                    // otherwise at the root with the copied world transform.
                    let beside = object.source_parent.filter(|parent| known.contains(parent));
                    match (target, beside) {
                        (PasteTarget::Beside, Some(parent)) => (Some(parent), object.transform),
                        (_, _) if object.source_parent.is_none() => (None, object.transform),
                        _ => (None, object.world.unwrap_or(object.transform)),
                    }
                }
            };
            candidate.scene.nodes.push(Node {
                id,
                name: object.name.clone(),
                parent,
                transform,
                asset: object.asset.clone(),
            });
            if object.empty {
                candidate.empty_nodes.insert(id);
            }
            if let (Some(component), Some(owner)) = (object.extra, parent) {
                candidate
                    .extras
                    .insert(id, crate::Extra { owner, component });
            }
            if let Some(path) = &object.asset {
                candidate
                    .visual
                    .materials
                    .entry(path.clone())
                    .or_insert_with(|| SurfaceMaterial::default().settings());
            }
            if let Some(camera) = object.camera {
                candidate.cameras.components.insert(id, camera);
            }
            if let Some(light) = object.light {
                candidate.lights.components.insert(id, light);
            }
            if let Some(path) = &object.prefab {
                crate::check_prefab_path(path)?;
                candidate.prefabs.insert(id, path.clone());
            }
            if let Some(audio) = &object.audio {
                audio.validate()?;
                candidate.audio.components.insert(id, audio.clone());
            }
            if let Some(mut effects) = object.audio_effects {
                effects.validate()?;
                // A scene keeps one Audio Listener: copies leave it out.
                if candidate.audio_effects.listener().is_some() {
                    effects.listener = false;
                }
                if !effects.is_empty() {
                    candidate.audio_effects.components.insert(id, effects);
                }
            }
            if let Some(own) = &object.effects {
                effects.copy_object(own, 0, object.key);
            }
            if let Some(own) = &object.ui {
                ui.copy_object(own, 0, object.key);
            }
            if object.inactive {
                candidate.inactive.insert(id);
            }
            if let Some(tag) = &object.tag {
                candidate.tags.insert(id, tag.clone());
            }
            if let Some(meshes) = &object.meshes {
                candidate.meshes.copy_object(meshes, 0, id);
            }
            if let Some(navigation) = &object.navigation {
                candidate
                    .navigation
                    .copy_object(navigation, 0, id, &|_| None);
            }
            if let Some(players) = &object.players {
                // At most four players and one manager: copies beyond
                // that leave them out.
                candidate.players.copy_object(players, 0, id);
            }
            if let Some(own) = &object.events {
                events.copy_object(own, 0, object.key);
            }
            if let Some(particles) = object.particles.clone() {
                particles.validate()?;
                candidate.particles.components.insert(id, particles);
            }
            if let Some(animator) = &object.animator {
                animator.validate()?;
                candidate.animators.components.insert(id, animator.clone());
            }
            if let Some(animation) = &object.animation {
                candidate.animators.legacy.insert(id, animation.clone());
            }
            if let Some(constraints) = &object.constraints {
                candidate
                    .constraints
                    .copy_object(constraints, 0, id, &|_| None);
            }
            if let Some(physics) = &object.physics {
                candidate
                    .physics
                    .copy_object(physics, 0, id, &|other| other);
            }
            let mut scripts = object.scripts.clone();
            if scripts.is_empty() {
                if let Some(path) = &object.script {
                    scripts.push(crate::ScriptComponent::new(path.clone()));
                }
            }
            if !scripts.is_empty() {
                candidate.scripts.insert(id, scripts);
            }
            if let Some(name) = &object.material {
                if !candidate.surfaces.materials.contains_key(name) {
                    let definition = clip
                        .materials
                        .get(name)
                        .ok_or_else(|| Error(format!("clip lacks material {name}")))?;
                    candidate
                        .surfaces
                        .materials
                        .insert(name.clone(), definition.clone());
                }
                candidate.surfaces.assignments.insert(id, name.clone());
            }
        }
        // References between the copied objects point at the copies.
        let mapped = |old: u32| Some(ids.get(&old).copied().unwrap_or(old));
        let (events, ui, effects) = (
            events.rekey(mapped),
            ui.rekey(mapped),
            effects.rekey(mapped),
        );
        for &id in ids.values() {
            // A scene keeps one Event System: a copy leaves it out.
            candidate.events.copy_object(&events, id, id);
            if !candidate.cameras.components.contains_key(&id) {
                candidate.events.physics_raycasters.remove(&id);
            }
            candidate.ui.copy_object(&ui, id, id);
            candidate.effects.copy_object(&effects, id, id);
            for script in candidate.scripts.get_mut(&id).into_iter().flatten() {
                script.remap_objects(&|old| ids.get(&old).copied());
            }
        }
        for object in &clip.objects {
            if let Some(collider) = object.collider.clone() {
                let id = ids[&object.key];
                candidate
                    .rules
                    .get_or_insert_with(|| axiom_game::Rules::physics_only(Vec::new()))
                    .bodies
                    .push(BodySpec {
                        collider: collider.extra,
                        physics: collider.physics,
                        node: id,
                        half_extents: collider.half_extents,
                        shape: collider.shape,
                        collision: collider.collision,
                        dynamic: collider.dynamic,
                    });
            }
        }
        // Navigation references to copied objects point at the copies;
        // references to objects that are not here are cleared.
        let pasted: Vec<u32> = ids.values().copied().collect();
        let remap = |reference: &mut Option<u32>| {
            if let Some(copy) = reference.and_then(|old| ids.get(&old)) {
                *reference = Some(*copy);
            }
        };
        for id in &pasted {
            if let Some(agent) = candidate.navigation.agents.get_mut(id) {
                remap(&mut agent.target);
            }
            if let Some(link) = candidate.navigation.links.get_mut(id) {
                remap(&mut link.start);
                remap(&mut link.end);
            }
        }
        for id in &pasted {
            for kind in crate::ConstraintKind::ALL {
                if let Some(settings) = candidate.constraints.settings_mut(*id, kind) {
                    for source in &mut settings.sources {
                        remap(&mut source.object);
                    }
                    remap(&mut settings.world_up_object);
                }
            }
        }
        for id in &pasted {
            for kind in crate::PhysicsKind::ALL {
                if !kind.is_joint() {
                    continue;
                }
                if let Some(mut value) = candidate.physics.get(*id, kind) {
                    if let Some(old) = value["connected_body"].as_u64() {
                        if let Some(copy) = ids.get(&(old as u32)) {
                            value["connected_body"] = serde_json::json!(copy);
                            candidate.physics.set(*id, kind, Some(value))?;
                        }
                    }
                }
            }
        }
        let known: std::collections::BTreeSet<u32> =
            candidate.scene.nodes.iter().map(|node| node.id).collect();
        candidate.physics.retain(|id| known.contains(&id));
        candidate.navigation.retain(|id| known.contains(&id));
        candidate.constraints.retain(|id| known.contains(&id));
        if let PasteTarget::Under(Some(parent)) = target {
            let mut scene = Scene::new(candidate.scene.clone())?;
            for &root in &roots {
                scene.reparent_preserving_world(root, Some(parent))?;
            }
            candidate.scene = scene.document().clone();
        }
        candidate.copy_links(clip, &ids);
        Ok((roots, ids))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::Document;

    fn node(id: u32, parent: Option<u32>, x: f32) -> Node {
        Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        }
    }

    fn project() -> Project {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, 10.0),
                node(2, Some(1), 1.0),
                node(3, None, 0.0),
            ],
        })
        .unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3]);
        project
            .scripts
            .insert(2, vec![crate::ScriptComponent::new("Scripts/a.rhai")]);
        project
            .cameras
            .components
            .insert(3, CameraSettings::default());
        project = project
            .stage_collider(
                1,
                Some(BodySpec {
                    collider: Default::default(),
                    physics: Default::default(),
                    node: 1,
                    half_extents: [0.5; 3],
                    shape: ColliderShape::Box,
                    collision: CollisionFilter::default(),
                    dynamic: true,
                }),
            )
            .unwrap();
        project
    }

    #[test]
    fn duplicate_copies_subtrees_with_components_beside_the_original() {
        let project = project();
        // The child is under a copied parent and is copied once.
        let clip = project.export_objects(&[1, 2]).unwrap();
        assert_eq!(clip.objects.len(), 2);
        let (candidate, roots) = project.stage_paste(&clip, PasteTarget::Beside).unwrap();
        assert_eq!(roots, [4]);
        let pasted = candidate
            .scene
            .nodes
            .iter()
            .find(|node| node.id == 5)
            .unwrap();
        assert_eq!(pasted.parent, Some(4));
        assert_eq!(
            candidate
                .scripts_of(5)
                .first()
                .map(|script| script.path.as_str()),
            Some("Scripts/a.rhai")
        );
        assert!(candidate.collider(4).unwrap().dynamic);
        assert!(candidate.empty_nodes.contains(&4));
        assert_eq!(candidate.high_id, 5);
        // Clips round-trip through JSON (a tool keeps them as data).
        let json = serde_json::to_value(&clip).unwrap();
        assert_eq!(serde_json::from_value::<ObjectClip>(json).unwrap(), clip);
    }

    #[test]
    fn paste_under_a_parent_keeps_the_world_position() {
        let project = project();
        let clip = project.export_objects(&[2]).unwrap();
        assert_eq!(clip.objects[0].world.unwrap().translation, [11.0, 0.0, 0.0]);
        let (candidate, roots) = project
            .stage_paste(&clip, PasteTarget::Under(Some(3)))
            .unwrap();
        let pasted = candidate
            .scene
            .nodes
            .iter()
            .find(|node| node.id == roots[0])
            .unwrap();
        assert_eq!(pasted.parent, Some(3));
        assert_eq!(pasted.transform.translation, [11.0, 0.0, 0.0]);
        let (root, _) = project
            .stage_paste(&clip, PasteTarget::Under(None))
            .unwrap();
        let pasted = root.scene.nodes.iter().find(|node| node.id == 4).unwrap();
        assert_eq!(
            (pasted.parent, pasted.transform.translation),
            (None, [11.0, 0.0, 0.0])
        );
        // Cameras copy their settings; the main camera is not taken over.
        let clip = project.export_objects(&[3]).unwrap();
        let (candidate, roots) = project.stage_paste(&clip, PasteTarget::Beside).unwrap();
        assert!(candidate.cameras.components.contains_key(&roots[0]));
        assert_eq!(candidate.cameras.main, project.cameras.main);
    }

    #[test]
    fn bad_input_is_rejected() {
        let project = project();
        assert!(project.export_objects(&[]).is_err());
        assert!(project.export_objects(&[99]).is_err());
        let mut clip = project.export_objects(&[1]).unwrap();
        assert!(project
            .stage_paste(&clip, PasteTarget::Under(Some(99)))
            .is_err());
        clip.objects.swap(0, 1);
        assert!(project.stage_paste(&clip, PasteTarget::Beside).is_err());
        clip.version = 9;
        assert!(project.stage_paste(&clip, PasteTarget::Beside).is_err());
    }

    /// A prefab of an old engine is where it was.
    #[test]
    fn old_prefabs_keep_their_angles() {
        let text = |version: u32| {
            serde_json::json!({"version": 1, "clip": {"version": version, "objects": [{"key": 1,
                "name": "A", "empty": true, "transform":
                {"translation": [0, 0, 0], "rotation": [0.4, 1.0, 0.2], "scale": [1, 1, 1]}}]}})
            .to_string()
        };
        let read = |version: u32| crate::Prefab::from_json(text(version).as_bytes()).unwrap();
        let turn =
            |prefab: &crate::Prefab| axiom_scene::turn(prefab.clip.objects[0].transform.rotation);
        let was = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.4, 1.0, 0.2);
        assert!(turn(&read(1)).dot(was).abs() > 0.99999);
        assert!(turn(&read(2)).dot(was).abs() < 0.999);
        let again = serde_json::to_vec(&read(1)).unwrap();
        assert_eq!(crate::Prefab::from_json(&again).unwrap(), read(1));
        assert!(
            serde_json::from_str::<crate::Prefab>(&text(9)).is_ok_and(|own| own.clip.version == 9)
        );
    }

    /// Texts of old files look as they did: a size was that of a line.
    #[cfg(feature = "desktop")]
    #[test]
    fn old_sizes_of_texts_are_changed_with_their_fonts() {
        let root = std::env::temp_dir().join(format!("axiom-sizes-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let project = |version: u32| {
            let mut project = tests_scene();
            project.ui.texts.insert(1, Default::default());
            let mut text = serde_json::to_value(&project).unwrap();
            text["version"] = version.into();
            let text = serde_json::to_vec(&text).unwrap();
            crate::Project::from_json(&text).unwrap()
        };
        let size = |project: &crate::Project| project.ui.texts[&1].font_size;
        let old = project(1);
        assert!(old.ui.texts[&1].line_sized && size(&old) == 14.0);
        // It may be written before anybody knew its fonts.
        let kept = serde_json::to_vec(&old).unwrap();
        assert!(crate::Project::from_json(&kept).unwrap().ui.texts[&1].line_sized);
        let new = old.renewed(&root);
        assert!((size(&new) - 12.489).abs() < 0.002, "{}", size(&new));
        assert_eq!(size(&project(2).renewed(&root)), 14.0);
        // And in prefabs.
        let mut value = serde_json::to_value(project(2).export_prefab(1).unwrap()).unwrap();
        for (version, wanted) in [(3, 14.0), (2, 12.489)] {
            value["clip"]["version"] = version.into();
            std::fs::write(root.join("a.aprefab"), value.to_string()).unwrap();
            let prefab = crate::Prefab::load(&root, "a.aprefab").unwrap();
            let ui = prefab.clip.objects[0].ui.as_ref().unwrap();
            let text = ui.texts.values().next().unwrap();
            assert!((text.font_size - wanted).abs() < 0.002, "{version}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(feature = "desktop")]
    fn tests_scene() -> crate::Project {
        let node = Node {
            id: 1,
            name: "A".into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = axiom_scene::Scene::new(Document {
            version: 1,
            nodes: vec![node],
        });
        let root = std::path::Path::new(".");
        let mut project = crate::Project::from_scene(root, &scene.unwrap(), None, None).unwrap();
        project.empty_nodes.insert(1);
        project.ui.canvases.insert(1, Default::default());
        project
    }
}
