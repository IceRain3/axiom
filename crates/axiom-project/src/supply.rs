//! Builds objects for a game that runs ([`axiom_game::growth`]): the
//! instances are pasted into an empty project, and that is started like any
//! other, on whatever thread asks.
use crate::clipboard::{ObjectClip, PasteTarget};
use crate::components::Name;
use crate::{Prefab, Project};
use axiom_assets::cache::SharedFiles;
use axiom_core::{Error, Result};
use axiom_game::growth::{
    Change, Changed, Content, Kind, Part, Progress, Supplier, Wanted, IDS_PER_BUILD,
};
use axiom_game::{ColliderShape, Game, Pool};
use axiom_scene::{Document, Node, Scene, Transform};
use glam::Mat4;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// The project of a running game, with everything that joined it.
pub(crate) struct Parts {
    root: PathBuf,
    project: Mutex<Project>,
    /// What objects were like before scripts changed their components.
    first: Mutex<BTreeMap<u32, Project>>,
    /// Settings of the components that are switched off.
    asleep: Mutex<BTreeMap<u32, Vec<(Name, serde_json::Value)>>>,
    /// The models of what was built last of each kind, for the next time.
    held: Mutex<BTreeMap<String, Vec<Arc<axiom_assets::Asset>>>>,
    /// A project with nothing in it, to begin parts with.
    empty: OnceLock<Project>,
    /// Prefabs that were read, while their files stay as they were.
    prefabs: SharedFiles<Prefab>,
    /// The last ones of them, to have them again.
    read: Mutex<BTreeMap<String, Arc<Prefab>>>,
}

impl Parts {
    pub fn new(root: &Path, project: &Project) -> Self {
        Self {
            root: root.to_owned(),
            project: Mutex::new(project.clone()),
            first: Default::default(),
            asleep: Default::default(),
            held: Default::default(),
            empty: OnceLock::new(),
            prefabs: Default::default(),
            read: Default::default(),
        }
    }

    /// Keep the models of what is built by that name: more of it needs them.
    fn hold(&self, name: String, models: Vec<Arc<axiom_assets::Asset>>) {
        let held = self.held.lock();
        let mut held = held.unwrap_or_else(PoisonError::into_inner);
        held.insert(name, models);
    }

    /// Whether something of that name was built before.
    fn holds(&self, name: &str) -> bool {
        let held = self.held.lock();
        let held = held.unwrap_or_else(PoisonError::into_inner);
        held.contains_key(name)
    }

    /// Keep the models the game starts with.
    pub fn hold_first(&self) -> Result<()> {
        let models = self.project().held_assets(&self.root)?;
        for model in &models {
            // The card gets the pixels from the files.
            model.pictures().for_each(|picture| picture.release());
        }
        self.hold(String::new(), models);
        Ok(())
    }

    fn project(&self) -> MutexGuard<'_, Project> {
        self.project.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first(&self) -> MutexGuard<'_, BTreeMap<u32, Project>> {
        self.first.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asleep(&self) -> MutexGuard<'_, BTreeMap<u32, Vec<(Name, serde_json::Value)>>> {
        self.asleep.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn empty(&self) -> Result<Project> {
        if let Some(empty) = self.empty.get() {
            return Ok(empty.clone());
        }
        let nodes = Vec::new();
        let scene = Scene::new(Document { version: 1, nodes })?;
        let empty = Project::from_scene(&self.root, &scene, None, None)?;
        Ok(self.empty.get_or_init(|| empty).clone())
    }

    /// The short way for what games make the most of: a simple collider or a
    /// Rigidbody on an object by itself. None: it has to go the long way.
    fn plain_body(
        &self,
        whole: &mut Project,
        change: &Change<'_>,
        name: &Name,
    ) -> Result<Option<axiom_game::BodySpec>> {
        let node = change.node;
        let simple = |shape: ColliderShape| {
            use ColliderShape::{Box, Capsule, None, Sphere};
            matches!(shape, Box | Sphere | Capsule | None)
        };
        let fits = match name {
            Name::Collider(shape) => simple(*shape),
            Name::Rigidbody => true,
            _ => false,
        };
        let asleep = |all: &Vec<(Name, serde_json::Value)>| !all.is_empty();
        let mut kinds = axiom_game::physics::PhysicsKind::ALL.iter();
        if !fits
            || !change.alone
            || change.keep
            || change.settings.is_none()
            || self.asleep().get(&node).is_some_and(asleep)
            || kinds.any(|kind| whole.physics.has(node, *kind))
            || whole.collider(node).is_some_and(|spec| !simple(spec.shape))
        {
            return Ok(None);
        }
        // New objects are at the end.
        let mut nodes = whole.scene.nodes.iter().rev();
        let Some(own) = nodes.find(|own| own.id == node) else {
            return Ok(None);
        };
        let mut object = self.empty()?;
        let mut own = own.clone();
        own.parent = None;
        if let Some((_, world)) = (change.place)(node) {
            // As large as scripts have made it.
            own.transform.scale = world.to_scale_rotation_translation().0.to_array();
        }
        object.scene.nodes.push(own);
        object.put_body(whole.collider(node).cloned(), node);
        let seen = change.model.is_some() || whole.is_seen(node);
        if !seen {
            object.empty_nodes.insert(node);
        }
        object.set_component(node, name, change.settings.as_ref(), seen)?;
        let Some(spec) = object.collider(node).cloned() else {
            return Ok(None);
        };
        if let Entry::Vacant(first) = self.first().entry(node) {
            let mut before = self.empty()?;
            before.take(whole, &BTreeSet::from([node]));
            first.insert(before);
        }
        whole.put_body(Some(spec.clone()), node);
        Ok(Some(spec))
    }

    /// A prefab, read once: a wave of instances takes several builds.
    fn prefab(&self, path: &str) -> Result<Arc<Prefab>> {
        let file = Prefab::file(&self.root, path)?;
        let load = || {
            let prefab = Prefab::load(&self.root, path)?;
            // Another copy when one of its materials is edited.
            let files = prefab.material_files().map(|name| self.root.join(name));
            let files = files.collect();
            Ok((prefab, files))
        };
        let prefab = self.prefabs.get(&file, load)?;
        let read = self.read.lock();
        let mut read = read.unwrap_or_else(PoisonError::into_inner);
        if read.len() >= 64 {
            read.clear();
        }
        read.insert(path.to_owned(), prefab.clone());
        Ok(prefab)
    }

    fn clip(&self, wanted: &Wanted) -> Result<ObjectClip> {
        match wanted {
            Wanted::Prefab(path) => Ok(self.prefab(path)?.clip.clone()),
            Wanted::Empty => {
                let mut one = self.empty()?;
                one.scene.nodes.push(Node {
                    id: 1,
                    name: "Object".into(),
                    parent: None,
                    transform: Transform::default(),
                    asset: None,
                });
                one.empty_nodes.insert(1);
                one.export_objects(&[1])
            }
            Wanted::Object(node) => {
                let mut clip = self.project().export_objects(&[*node])?;
                for object in &mut clip.objects {
                    // One that waits in a pool or was switched off at the
                    // start is copied as it is in the game.
                    object.source_parent = None;
                }
                if let Some(root) = clip.objects.first_mut() {
                    root.inactive = false;
                }
                Ok(clip)
            }
            Wanted::Scene(path) => {
                let scene = Project::load_named_scene(&self.root, path)?;
                scene.under_one(path)?.export_objects(&[scene.high_id + 1])
            }
        }
    }
}

impl Supplier for Parts {
    fn build(
        &self,
        wanted: &Wanted,
        count: usize,
        first: u32,
        progress: &Progress,
    ) -> Result<Part> {
        let read;
        let made;
        let clip = match wanted {
            Wanted::Prefab(path) => {
                read = self.prefab(path)?;
                &read.clip
            }
            _ => {
                made = self.clip(wanted)?;
                &made
            }
        };
        progress.set(0.2);
        let most = (IDS_PER_BUILD as usize / clip.objects.len().max(1))
            .min(axiom_scene::MAX_NODES / clip.objects.len().max(1));
        let mut project = self.empty()?;
        project.high_id = first;
        let mut roots = Vec::new();
        for _ in 0..count.clamp(1, most.max(1)) {
            let pasted = project.paste_objects(clip, PasteTarget::Under(None))?;
            roots.extend(pasted.first());
        }
        project.settle_extras();
        if let Some(fit) = project.for_game() {
            project = fit;
        }
        project.pools.push(Pool {
            path: wanted.pool(),
            roots,
        });
        let held = project.held_assets(&self.root)?;
        // More of what was built before is as valid as that was.
        let known = matches!(wanted, Wanted::Prefab(_)) && self.holds(&wanted.pool());
        if !known {
            // Those who draw it would find out, but not every game is drawn.
            let materials = project.surfaces.materials.values();
            for own in materials.flat_map(|material| material.dependencies()) {
                axiom_assets::resolve_file(&self.root, Path::new(own))
                    .map_err(|error| Error(format!("{own}: {}", error.0)))?;
            }
        }
        progress.set(0.4);
        let game = project.configured_valid(&self.root, known, |scene, rules, setup_scene| {
            progress.set(0.7);
            Game::with_setup(scene, rules, |setup| {
                setup.as_part();
                setup_scene(setup)
            })
        })?;
        progress.set(0.9);
        // Not before all went well: another build may be under way.
        self.hold(wanted.pool(), held);
        // Copies may be made of these too.
        self.project().join(&project);
        Ok(Part {
            game,
            content: Arc::new(project),
            ready: None,
        })
    }

    fn change(&self, change: &Change<'_>) -> Result<Changed> {
        let name = Name::parse(change.name)?;
        let node = change.node;
        let mut whole = self.project();
        if let Some(body) = self.plain_body(&mut whole, change, &name)? {
            return Ok(Changed {
                kind: Kind::Body,
                game: None,
                body: Some(body),
                content: None,
                limited: Vec::new(),
                bare: false,
            });
        }
        let mut object = self.empty()?;
        object.take(&whole, &BTreeSet::from([node]));
        let before = object.clone();
        if let Some((_, world)) = (change.place)(node) {
            // As large as scripts have made it.
            let scale = world.to_scale_rotation_translation().0;
            for own in object.scene.nodes.iter_mut().filter(|own| own.id == node) {
                own.transform.scale = scale.to_array();
            }
        }
        // One that was switched off comes back with what it had.
        let mut settings = change.settings.clone();
        let mut asleep = self.asleep();
        let sleeping = asleep.entry(node).or_default();
        let slept = sleeping.iter().position(|(other, _)| *other == name);
        let slept = slept.map(|at| sleeping.remove(at).1);
        if let (Some(serde_json::Value::Object(mut kept)), Some(given)) = (slept.clone(), &settings)
        {
            kept.extend(given.clone());
            settings = Some(kept);
        }
        let removed = slept.is_some() && settings.is_none();
        if removed {
            // Removed while it was off: nothing in the game changes.
            return Ok(Changed {
                kind: Kind::Shown,
                game: None,
                body: None,
                limited: object.limited().remove(&node).unwrap_or_default(),
                content: Some(Arc::new(object)),
                bare: false,
            });
        }
        if change.keep {
            sleeping.extend(object.component(node, &name).map(|all| (name.clone(), all)));
        }
        drop(asleep);
        object.set_component(node, &name, settings.as_ref(), change.model.is_some())?;
        let limited = object.limited().remove(&node).unwrap_or_default();
        if let Err(error) = (change.may_have)(&limited) {
            // It stays switched off, with its settings.
            let slept = slept.map(|all| (name, all));
            self.asleep().entry(node).or_default().extend(slept);
            return Err(error);
        }
        let walks = object.physics.character_controllers.contains_key(&node);
        if walks && object.collider(node).is_some() {
            return Err(Error(
                "a Character Controller and a collider or Rigidbody cannot be put together while the game runs; put them on the object in the editor, or give the collider to a child".into(),
            ));
        }
        let kind = name.kind();
        let mut bare = false;
        let game = if kind == Kind::Shown {
            None
        } else {
            // Its game has what it is tied to as well, where that is now;
            // of its mesh only what the component needs.
            let mut part = object.clone();
            if let Some(model) = change.model {
                part.wear(node, model);
            }
            let needs_mesh = matches!(
                name,
                Name::Physics(axiom_game::physics::PhysicsKind::Cloth)
                    | Name::Effect(axiom_game::effects::EffectKind::Video)
            ) || kind == Kind::Body
                && part.collider(node).is_some_and(|spec| {
                    spec.shape == ColliderShape::Mesh && spec.collider.mesh.is_empty()
                });
            bare = part.has_bare_collider(node)
                && change.settings.is_some()
                && matches!(name, Name::Collider(ColliderShape::Mesh));
            if !needs_mesh {
                part.strip(node);
            }
            if kind != Kind::Script {
                part.scripts.clear();
            } else if let Name::Script(path) = &name {
                for list in part.scripts.values_mut() {
                    list.retain(|script| script.path == *path);
                }
            }
            part.tie(&whole, node, kind, change.place)?;
            Some(part.configured(&self.root, |scene, rules, setup_scene| {
                Game::with_setup(scene, rules, |setup| {
                    setup.as_part();
                    setup_scene(setup)
                })
            })?)
        };
        self.first().entry(node).or_insert(before);
        whole.take(&object, &BTreeSet::from([node]));
        Ok(Changed {
            kind,
            game,
            body: None,
            limited,
            content: Some(Arc::new(object)),
            bare,
        })
    }

    fn component(&self, node: u32, name: &str) -> Result<Option<serde_json::Value>> {
        let name = Name::parse(name)?;
        let slept = self.asleep().get(&node).and_then(|all| {
            let found = all.iter().find(|(other, _)| *other == name);
            found.map(|(_, settings)| settings.clone())
        });
        Ok(slept.or_else(|| self.project().component(node, &name)))
    }

    fn enabled(&self, node: u32, name: &str) -> Result<bool> {
        let name = Name::parse(name)?;
        Ok(self.project().component(node, &name).is_some())
    }

    fn content(&self, nodes: &BTreeSet<u32>) -> Option<Content> {
        let mut object = self.empty().ok()?;
        object.take(&self.project(), nodes);
        Some(Arc::new(object))
    }

    fn restore(&self, node: u32) -> Option<Content> {
        self.asleep().remove(&node);
        let first = self.first().remove(&node)?;
        self.project().take(&first, &BTreeSet::from([node]));
        Some(Arc::new(first))
    }

    fn clip(&self, path: &str) -> Result<Arc<axiom_animation::model::ModelClip>> {
        crate::load_clip(&self.root, path)
    }

    fn forget(&self, nodes: &BTreeSet<u32>) {
        self.project().part_with(nodes);
        self.first().retain(|node, _| !nodes.contains(node));
        self.asleep().retain(|node, _| !nodes.contains(node));
    }
}

impl Project {
    /// The scene with everything under a new object of its file's name.
    fn under_one(&self, path: &str) -> Result<Project> {
        let mut project = self.clone();
        let id = project
            .high_id
            .checked_add(1)
            .ok_or_else(|| Error("node IDs exhausted".into()))?;
        let name = path.rsplit('/').next().unwrap_or(path);
        for node in &mut project.scene.nodes {
            node.parent = node.parent.or(Some(id));
        }
        // Parents come before their children.
        let root = Node {
            id,
            name: name.trim_end_matches(".ascene").to_owned(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        project.scene.nodes.insert(0, root);
        project.empty_nodes.insert(id);
        project.high_id = id;
        Ok(project)
    }

    /// Add the objects of another project. One that is here already keeps
    /// its place and gets the components it has there.
    pub fn join(&mut self, other: &Project) {
        let ids = other.scene.nodes.iter().map(|node| node.id).collect();
        self.take(other, &ids);
        self.pools.extend(other.pools.iter().cloned());
    }

    /// [`Project::join`] for some of the objects.
    pub(crate) fn take(&mut self, other: &Project, ids: &BTreeSet<u32>) {
        fn some<'a, T: Clone>(
            from: &'a BTreeMap<u32, T>,
            ids: &'a BTreeSet<u32>,
        ) -> impl Iterator<Item = (u32, T)> + 'a {
            ids.iter()
                .filter_map(|id| Some((*id, from.get(id)?.clone())))
        }
        // Most objects of a large game are out of the question at once.
        let first = ids.first().copied().unwrap_or(u32::MAX);
        let last = ids.last().copied().unwrap_or(0);
        let here: BTreeSet<u32> = self
            .scene
            .nodes
            .iter()
            .map(|node| node.id)
            .filter(|id| (first..=last).contains(id) && ids.contains(id))
            .collect();
        if !here.is_empty() {
            self.undress(&here);
        }
        let nodes = other.scene.nodes.iter();
        self.scene.nodes.extend(
            nodes
                .filter(|node| ids.contains(&node.id) && !here.contains(&node.id))
                .cloned(),
        );
        self.high_id = self.high_id.max(ids.last().copied().unwrap_or(0));
        let set = |from: &BTreeSet<u32>| -> Vec<u32> {
            ids.iter().filter(|id| from.contains(id)).copied().collect()
        };
        self.empty_nodes.extend(set(&other.empty_nodes));
        self.inactive.extend(set(&other.inactive));
        self.extras.extend(some(&other.extras, ids));
        self.cameras
            .components
            .extend(some(&other.cameras.components, ids));
        self.lights
            .components
            .extend(some(&other.lights.components, ids));
        self.audio
            .components
            .extend(some(&other.audio.components, ids));
        self.audio_effects
            .components
            .extend(some(&other.audio_effects.components, ids));
        self.particles
            .components
            .extend(some(&other.particles.components, ids));
        self.animators
            .components
            .extend(some(&other.animators.components, ids));
        self.animators
            .legacy
            .extend(some(&other.animators.legacy, ids));
        self.prefabs.extend(some(&other.prefabs, ids));
        self.tags.extend(some(&other.tags, ids));
        self.scripts.extend(some(&other.scripts, ids));
        for &id in ids {
            self.effects.copy_object(&other.effects, id, id);
            self.events.copy_object(&other.events, id, id);
            self.players.copy_object(&other.players, id, id);
            self.ui.copy_object(&other.ui, id, id);
            self.meshes.copy_object(&other.meshes, id, id);
            self.navigation
                .copy_object(&other.navigation, id, id, &|_| None);
            self.constraints
                .copy_object(&other.constraints, id, id, &|_| None);
            self.physics.copy_object(&other.physics, id, id, &|id| id);
        }
        for (id, name) in some(&other.surfaces.assignments, ids) {
            if let (false, Some(material)) = (
                self.surfaces.materials.contains_key(&name),
                other.surfaces.materials.get(&name),
            ) {
                self.surfaces
                    .materials
                    .insert(name.clone(), material.clone());
            }
            self.surfaces.assignments.insert(id, name);
        }
        let assets = other
            .scene
            .nodes
            .iter()
            .filter(|node| ids.contains(&node.id));
        for path in assets.filter_map(|node| node.asset.as_ref()) {
            if let Some(material) = other.visual.materials.get(path) {
                let own = &mut self.visual.materials;
                own.entry(path.clone()).or_insert(*material);
            }
        }
        let bodies = other.rules.iter().flat_map(|rules| &rules.bodies);
        let bodies: Vec<_> = bodies
            .filter(|body| ids.contains(&body.node))
            .cloned()
            .collect();
        if !bodies.is_empty() {
            self.rules
                .get_or_insert_with(|| axiom_game::Rules::physics_only(Vec::new()))
                .bodies
                .extend(bodies);
        }
    }

    /// Let the Mesh Collider of an object without a mesh of its own be that
    /// of the model it has now.
    fn wear(&mut self, id: u32, model: &str) {
        let shape = axiom_assets::builtin::Primitive::by_name(model);
        let path = shape.map_or(model, |shape| shape.path());
        for body in self.rules.iter_mut().flat_map(|rules| &mut rules.bodies) {
            let mesh = body.shape == ColliderShape::Mesh && body.collider.mesh.is_empty();
            if body.node == id && mesh {
                body.collider.mesh = path.to_owned();
            }
        }
    }

    /// An object without its mesh.
    fn strip(&mut self, id: u32) {
        for node in &mut self.scene.nodes {
            if node.id == id {
                node.asset = None;
            }
        }
        self.empty_nodes.insert(id);
        self.surfaces.assignments.remove(&id);
        self.visual.materials.clear();
    }

    /// Add what the components of `id` are tied to in the whole scene: the
    /// objects above it, those joints name, those below an Animator.
    fn tie(
        &mut self,
        whole: &Project,
        id: u32,
        kind: Kind,
        place: &dyn Fn(u32) -> Option<(Option<u32>, Mat4)>,
    ) -> Result<()> {
        let mut nodes = Vec::new();
        let mut seen = BTreeSet::new();
        let mut add = |id: u32, body: bool| {
            // Parents before their children.
            let mut line = vec![id];
            while let Some((Some(parent), _)) = line.last().and_then(|id| place(*id)) {
                if line.contains(&parent) || line.len() > 256 {
                    break;
                }
                line.push(parent);
            }
            for id in line.into_iter().rev() {
                if seen.insert(id) {
                    nodes.push((id, body));
                }
            }
        };
        add(id, true);
        for other in self.tied_to(id) {
            // One that is gone is only named, like in a scene.
            if place(other).is_some() {
                add(other, true);
            }
        }
        if kind == Kind::Animator {
            let mut below = BTreeSet::from([id]);
            for node in &whole.scene.nodes {
                if node.parent.is_some_and(|parent| below.contains(&parent)) {
                    below.insert(node.id);
                    add(node.id, false);
                }
            }
        }
        self.high_id = self.high_id.max(whole.high_id);
        let own = self.scene.nodes.pop();
        let own = own.ok_or_else(|| Error("the changed object is not there".into()))?;
        let wanted: BTreeSet<u32> = nodes.iter().map(|(node, _)| *node).collect();
        let known = whole.scene.nodes.iter();
        let known: BTreeMap<u32, &Node> = known
            .filter(|node| wanted.contains(&node.id))
            .map(|node| (node.id, node))
            .collect();
        for (node, body) in nodes {
            let Some((parent, world)) = place(node) else {
                return Err(Error(format!("object {node} is not in the game")));
            };
            let local = match parent.and_then(place) {
                Some((_, parent)) => parent.inverse() * world,
                None => world,
            };
            let (scale, rotation, translation) = local.to_scale_rotation_translation();
            let [x, y, z] = axiom_scene::angles(rotation.normalize());
            let from = known.get(&node).copied().unwrap_or(&own);
            self.scene.nodes.push(Node {
                id: node,
                name: from.name.clone(),
                parent,
                transform: Transform {
                    translation: translation.to_array(),
                    rotation: [x, y, z],
                    scale: scale.to_array(),
                },
                asset: (node == id).then(|| own.asset.clone()).flatten(),
            });
            if node == id {
                continue;
            }
            self.empty_nodes.insert(node);
            let spec = whole.collider(node).filter(|_| body);
            if let Some(spec) = spec {
                let mut spec = spec.clone();
                if matches!(spec.shape, ColliderShape::Mesh | ColliderShape::Terrain) {
                    // Its triangles do not matter to what is tied to it.
                    spec.shape = ColliderShape::Box;
                    spec.half_extents = [0.5; 3];
                }
                self.rules
                    .get_or_insert_with(|| axiom_game::Rules::physics_only(Vec::new()))
                    .bodies
                    .push(spec);
            }
            if let Some(body) = whole.physics.articulations.get(&node) {
                self.physics.articulations.insert(node, body.clone());
            }
        }
        Ok(())
    }

    /// Take objects out, with nothing asked about what named them.
    pub fn part_with(&mut self, gone: &BTreeSet<u32>) {
        self.scene.nodes.retain(|node| !gone.contains(&node.id));
        for pool in &mut self.pools {
            pool.roots.retain(|id| !gone.contains(id));
        }
        self.pools.retain(|pool| !pool.roots.is_empty());
        self.undress(gone);
    }

    /// Take the components off objects.
    fn undress(&mut self, gone: &BTreeSet<u32>) {
        /// Few objects of many are looked up one by one.
        fn out<T>(from: &mut BTreeMap<u32, T>, gone: &BTreeSet<u32>) {
            if gone.len() * 8 < from.len() {
                gone.iter().for_each(|id| drop(from.remove(id)));
            } else {
                from.retain(|id, _| !gone.contains(id));
            }
        }
        let stays = |id: &u32| !gone.contains(id);
        for id in gone {
            self.empty_nodes.remove(id);
        }
        out(&mut self.extras, gone);
        out(&mut self.cameras.components, gone);
        out(&mut self.lights.components, gone);
        out(&mut self.audio.components, gone);
        out(&mut self.audio_effects.components, gone);
        out(&mut self.particles.components, gone);
        self.effects.retain(|id| stays(&id));
        self.events.retain(|id| stays(&id));
        self.players.retain(|id| stays(&id));
        self.ui.retain(|id| stays(&id));
        self.meshes.retain(|id| stays(&id));
        self.navigation.retain(|id| stays(&id));
        self.constraints.retain(|id| stays(&id));
        self.physics.retain(|id| stays(&id));
        out(&mut self.animators.components, gone);
        out(&mut self.animators.legacy, gone);
        out(&mut self.prefabs, gone);
        out(&mut self.prefab_links, gone);
        for id in gone {
            self.inactive.remove(id);
        }
        out(&mut self.tags, gone);
        out(&mut self.scripts, gone);
        out(&mut self.surfaces.assignments, gone);
        if let Some(rules) = &mut self.rules {
            rules.bodies.retain(|body| stays(&body.node));
        }
    }
}
