//! Objects that join a game while it runs. Whoever knows the project (a
//! [`Supplier`]) builds them as a game of their own, on any thread and with
//! the code that builds every game; here that game is taken into the
//! running one. They come out of the game, as an instance of a [`Pool`]:
//! prefabs, copies of objects and whole scenes are then spawned, destroyed
//! and used again in one and the same way.
use crate::jobs::Job;
use crate::stage::{Spawner, Stage};
use crate::{
    animators::SceneAnimators, events::EventRuntime, media::MediaRuntime, navigation::NavPieces,
    navigation::NavRuntime, physics_runtime::PhysicsRuntime, stage::Look, Game,
};
use axiom_core::{Error, Result};
use axiom_physics::joint3d::{self, Joint3d, JOINT_COMPONENT};
use axiom_physics::shapes::{MeshShape, MESH_COMPONENT};
use axiom_physics::{Body3d, BODY_COMPONENT};
use glam::{Mat4, Quat, Vec3};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// The pool of copies of objects that are not like that any more.
pub(crate) const RETIRED: &str = "#retired";

/// Most objects a running game holds, in it and waiting.
pub const MAX_LIVE_OBJECTS: usize = axiom_scene::MAX_NODES;
/// Ids kept free for one build.
pub const IDS_PER_BUILD: u32 = 65_536;

/// The parts a component of an object belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Collider, Rigidbody and everything that acts on them.
    Body,
    /// Light and camera.
    Look,
    Sound,
    Animator,
    Navigation,
    Constraint,
    /// Effects, videos, timelines and documents.
    Media,
    Event,
    Player,
    Ui,
    Script,
    /// Only hosts have it.
    Shown,
}

/// A component to add, change or remove.
pub struct Change<'a> {
    pub node: u32,
    /// As Add Component names it, or the path of a script.
    pub name: &'a str,
    /// The settings to change; None removes it.
    pub settings: Option<serde_json::Map<String, serde_json::Value>>,
    /// Keep the settings of what goes: it is switched off, not removed.
    pub keep: bool,
    /// The model a script gave the object instead of its own: a file, or
    /// the name of a simple shape.
    pub model: Option<&'a str>,
    /// The object has neither a parent nor children.
    pub alone: bool,
    /// Whether the object may have these components of limited kinds.
    pub may_have: &'a dyn Fn(&[crate::limits::Limited]) -> Result<()>,
    /// Parent and place in the world of an object now.
    pub place: &'a dyn Fn(u32) -> Option<(Option<u32>, Mat4)>,
}

/// The object as it is with the change.
pub struct Changed {
    pub kind: Kind,
    /// A game of the object and what it is tied to; None when only hosts
    /// have the component.
    pub game: Option<Game>,
    /// Instead of that: its only physics is this collider or Rigidbody, and
    /// hosts ask for the content themselves.
    pub body: Option<crate::BodySpec>,
    pub content: Option<Content>,
    /// The components of limited kinds the object has then.
    pub limited: Vec<crate::limits::Limited>,
    /// It is a Mesh Collider without a mesh.
    pub bare: bool,
}

/// What is to be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// A prefab file.
    Prefab(String),
    /// All of a scene file, under one new object.
    Scene(String),
    /// A copy of an object of the game with everything under it.
    Object(u32),
    /// Objects with nothing on them.
    Empty,
}

impl Wanted {
    /// A prefab as scripts name it, with or without the extension.
    pub fn prefab(path: &str) -> Self {
        let path = path.trim();
        Self::Prefab(if path.ends_with(".aprefab") {
            path.to_owned()
        } else {
            format!("{path}.aprefab")
        })
    }

    /// The pool its instances are in.
    pub fn pool(&self) -> String {
        match self {
            Self::Prefab(path) | Self::Scene(path) => path.clone(),
            Self::Object(node) => format!("#object/{node}"),
            Self::Empty => "#empty".into(),
        }
    }
}

/// How far a build is, 0 to 1000.
#[derive(Clone, Debug, Default)]
pub struct Progress(Arc<AtomicU32>);

impl Progress {
    pub fn set(&self, part: f32) {
        let part = (part.clamp(0.0, 1.0) * 1000.0) as u32;
        self.0.store(part, Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        self.0.load(Ordering::Relaxed) as f32 / 1000.0
    }
}

/// What hosts need of new objects: the project they were built from.
pub type Content = Arc<dyn Any + Send + Sync>;
/// What a host made of it off the frame.
pub type Ready = Box<dyn Any + Send>;
/// Reads what a host needs to show new objects, on the thread that builds
/// them.
pub type Preparer = Arc<dyn Fn(&Game, &Content) -> Result<Ready> + Send + Sync>;

/// Objects ready to join.
pub struct Part {
    /// A game of nothing but the instances, all in one pool.
    pub game: Game,
    pub content: Content,
    /// Filled by the game with the host's [`Preparer`].
    pub ready: Option<Ready>,
}

/// Builds objects from the files of the project.
pub trait Supplier: Send + Sync {
    /// `count` instances of `wanted` with ids from `first` on.
    fn build(&self, wanted: &Wanted, count: usize, first: u32, progress: &Progress)
        -> Result<Part>;

    /// Change a component of an object; later copies have the change too.
    fn change(&self, change: &Change<'_>) -> Result<Changed>;

    /// The settings of a component, None when the object has none; one that
    /// is switched off has them too.
    fn component(&self, node: u32, name: &str) -> Result<Option<serde_json::Value>>;

    /// Whether a component there is works.
    fn enabled(&self, node: u32, name: &str) -> Result<bool>;

    /// What hosts need of objects as they are now.
    fn content(&self, _nodes: &BTreeSet<u32>) -> Option<Content> {
        None
    }

    /// An object has the components it was built with again. Returns what
    /// hosts need of it, None when nothing was changed.
    fn restore(&self, node: u32) -> Option<Content>;

    /// An animation clip of the project.
    fn clip(&self, path: &str) -> Result<Arc<axiom_animation::model::ModelClip>> {
        Err(Error(format!("{path} cannot be read here")))
    }

    /// The game let go of objects for good.
    fn forget(&self, nodes: &BTreeSet<u32>);
}

/// A build that runs.
pub(crate) struct Growing {
    pub wanted: Wanted,
    pub count: usize,
    pub job: Job<Part>,
}

/// What the game itself has to take in after the scripts.
pub(crate) enum Rest {
    Part(PartRest),
    /// An object has these event components now.
    Events(u32, EventRuntime),
    /// An object has the event components of the start again.
    Restore(u32),
}

pub(crate) struct PartRest {
    events: Option<EventRuntime>,
    event_bounds: BTreeMap<String, (Vec3, Vec3)>,
    spawn_assets: BTreeSet<String>,
    body_entities: BTreeSet<u32>,
}

/// News for whoever draws and sounds the game.
pub enum Growth {
    /// Objects joined.
    Joined(Content, Option<Ready>),
    /// The collider or Rigidbody of an object is another one: nothing that is
    /// drawn or heard. [`crate::Game::content_of`] has all of it.
    Body(u32),
    /// An object has other components now, `sound` among them.
    Changed {
        node: u32,
        content: Content,
        ready: Option<Ready>,
        sound: bool,
    },
    /// Objects are gone for good.
    Left(Arc<BTreeSet<u32>>),
}

/// What became of the objects of a copy.
#[derive(Default)]
pub(crate) struct Copied {
    /// Nodes of the original and of the copy.
    pub pairs: Vec<(u32, u32)>,
    /// Objects of the copy the original has no more.
    pub gone: Vec<usize>,
    /// Further children of the original, and whose they are in the copy.
    pub more: Vec<(usize, usize)>,
}

/// How an object holds its body.
#[derive(Clone, Copy)]
pub(crate) struct Hold {
    offset: Vec3,
    rotation: Quat,
    frozen: bool,
    rotates: bool,
    mass: f32,
}

/// Components of one kind taken off an object.
pub(crate) enum Pieces {
    Body {
        physics: PhysicsRuntime,
        body: Option<Box<Body3d>>,
        /// The triangles of a Mesh Collider.
        mesh: Option<MeshShape>,
        hold: Hold,
        driven: bool,
    },
    Look(Option<Look>),
    Animator(SceneAnimators),
    Navigation(NavPieces),
    Constraint(crate::constraints::ConstraintComponents),
    Media(MediaRuntime),
    Player(crate::players::PlayerComponents),
    Ui(Box<crate::ui::UiComponents>),
    None,
}

impl Stage {
    /// Take the components of a kind off an object. Joints stay in the
    /// world, out of the game.
    fn pull(&mut self, index: usize, kind: Kind) -> Result<Pieces> {
        let (node, entity) = (self.objects[index].node, self.objects[index].entity);
        let mine = |id: u32| id == node;
        let one = |id: u32| (id == node).then_some(id);
        self.release();
        Ok(match kind {
            Kind::Body => {
                let own = self.physics.get_or_insert_with(Default::default);
                let physics = own.split(&mine, &HashSet::from([entity]));
                for joint in physics.joint_entities() {
                    if self.world.contains(joint) {
                        self.world.park(joint)?;
                    }
                }
                let body = self.body(index).copied().map(Box::new);
                if body.is_some() {
                    self.world.remove_component(entity, BODY_COMPONENT)?;
                }
                let meshes = self.world.components();
                let meshes = meshes.column::<MeshShape>(MESH_COMPONENT);
                let mesh = meshes.ok().and_then(|meshes| meshes.get(entity)).cloned();
                if mesh.is_some() {
                    self.world.remove_component(entity, MESH_COMPONENT)?;
                }
                let object = &self.objects[index];
                Pieces::Body {
                    physics,
                    body,
                    mesh,
                    hold: Hold {
                        offset: object.body_offset,
                        rotation: object.body_rotation,
                        frozen: object.frozen,
                        rotates: object.rotates,
                        mass: object.mass,
                    },
                    driven: self.self_driven.remove(&entity),
                }
            }
            Kind::Look | Kind::Sound => Pieces::Look(self.looks.remove(&node)),
            Kind::Animator => Pieces::Animator(self.animators.split(mine)),
            Kind::Navigation => Pieces::Navigation(
                self.navigation
                    .as_mut()
                    .map(|own| own.split(mine))
                    .unwrap_or_default(),
            ),
            Kind::Constraint => {
                let own = self.constraints.get_or_insert_with(Default::default);
                let mut out = own.rekey(one);
                if let Some(more) = own.more.remove(&node) {
                    out.more.insert(node, more);
                }
                own.retain(|id| id != node);
                Pieces::Constraint(out)
            }
            Kind::Media => Pieces::Media(
                self.media
                    .as_mut()
                    .map(|own| own.split(mine))
                    .unwrap_or_default(),
            ),
            Kind::Player => {
                let out = self.players.components().rekey(one);
                self.players.retain(|id| id != node);
                Pieces::Player(out)
            }
            Kind::Ui => {
                let own = self.ui.get_or_insert_with(Default::default);
                let out = own.rekey(one);
                own.retain(|id| id != node);
                Pieces::Ui(Box::new(out))
            }
            Kind::Event | Kind::Script | Kind::Shown => Pieces::None,
        })
    }

    /// Give an object components; `id` tells what the entities they name
    /// are here.
    fn push(&mut self, index: usize, pieces: Pieces, id: &dyn Fn(u32) -> u32) -> Result<()> {
        let (node, entity) = (self.objects[index].node, self.objects[index].entity);
        self.release();
        match pieces {
            Pieces::Body {
                physics,
                body,
                mesh,
                hold,
                driven,
            } => {
                let own = self.physics.get_or_insert_with(Default::default);
                own.absorb(physics, id);
                if let Some(mesh) = mesh {
                    axiom_physics::shapes::initialize(&mut self.world)?;
                    self.world.insert_component(entity, MESH_COMPONENT, mesh)?;
                }
                if let Some(body) = body {
                    self.world.insert_component(entity, BODY_COMPONENT, *body)?;
                }
                let object = &mut self.objects[index];
                object.body_offset = hold.offset;
                object.body_rotation = hold.rotation;
                (object.frozen, object.rotates) = (hold.frozen, hold.rotates);
                object.mass = hold.mass;
                if driven {
                    self.self_driven.insert(entity);
                }
            }
            Pieces::Look(look) => {
                if let Some(look) = look {
                    self.looks.insert(node, look);
                }
            }
            Pieces::Animator(animators) => self.animators.absorb(animators),
            Pieces::Navigation(pieces) => {
                // The first agent of a scene without any floors comes before
                // them.
                self.navigation
                    .get_or_insert_with(|| NavRuntime::new(&Default::default(), &[]))
                    .put(pieces);
            }
            Pieces::Constraint(from) => {
                let own = self.constraints.get_or_insert_with(Default::default);
                own.copy_object(&from, node, node, &|_| None);
                own.more.extend(from.more);
            }
            Pieces::Media(media) => match &mut self.media {
                Some(own) => own.absorb(media),
                None => self.media = Some(media),
            },
            Pieces::Player(from) => self.players.absorb(&from),
            Pieces::Ui(from) => {
                self.widgets
                    .forget(|id| id == node && !from.objects().contains(&id));
                let own = self.ui.get_or_insert_with(Default::default);
                own.copy_object(&from, node, node);
            }
            Pieces::None => {}
        }
        Ok(())
    }

    /// Give an object the components of a kind it has in `other`. What it
    /// had at the start comes back with a reset.
    pub(crate) fn graft(&mut self, index: usize, mut other: Stage, kind: Kind) -> Result<()> {
        let node = self.objects[index].node;
        let there = *other
            .index
            .get(&node)
            .ok_or_else(|| Error("the changed object is not there".into()))?;
        // Entities by the objects they are of.
        let entities: BTreeMap<u32, u32> = other
            .objects
            .iter()
            .filter_map(|object| Some((object.entity, self.entities.get(&object.node).copied()?)))
            .collect();
        axiom_physics::renumber(&mut other.world, |entity| {
            entities.get(&entity).copied().unwrap_or(entity)
        });
        // Joints are entities of their own: new ones here.
        let mut joints = BTreeMap::new();
        let mut held = Vec::new();
        if let (Kind::Body, Some(physics)) = (kind, &other.physics) {
            let column = other
                .world
                .components()
                .column::<Joint3d>(JOINT_COMPONENT)
                .ok();
            for entity in physics.joint_entities() {
                let Some(joint) = column.and_then(|column| column.get(entity)) else {
                    continue;
                };
                joint3d::initialize(&mut self.world)?;
                let owner = self.world.spawn("Joint".into(), [0.0; 2], [0.0; 2])?;
                held.push((owner, *joint));
                joints.insert(entity, owner);
            }
        }
        // One that is switched off waits outside the world.
        let entity = self.objects[index].entity;
        let waits = self.world.is_parked(entity);
        if waits {
            self.world.unpark(entity)?;
        }
        let new = other.pull(there, kind)?;
        let old = self.pull(index, kind)?;
        let new = self.kept(index, &old, new);
        self.changed.entry((node, kind)).or_insert(old);
        self.push(index, new, &|entity| {
            let known = joints.get(&entity).or_else(|| entities.get(&entity));
            known.copied().unwrap_or(entity)
        })?;
        // The object may have got its body only now.
        for (owner, joint) in held {
            joint3d::attach(&mut self.world, owner, joint)?;
        }
        if waits {
            self.world.park(entity)?;
        }
        Ok(())
    }

    /// [`Self::graft`] of a body that is tied to nothing.
    pub(crate) fn put_body(&mut self, index: usize, spec: &crate::BodySpec) -> Result<()> {
        let (body, (offset, rotation), frozen) =
            crate::stage::body_of(spec, &self.world_of(index))?;
        body.validate()?;
        let (node, entity) = (self.objects[index].node, self.objects[index].entity);
        // One that is switched off waits outside the world.
        let waits = self.world.is_parked(entity);
        if waits {
            self.world.unpark(entity)?;
        }
        let new = Pieces::Body {
            physics: PhysicsRuntime::default(),
            body: Some(Box::new(body)),
            mesh: None,
            hold: Hold {
                offset,
                rotation,
                frozen,
                rotates: spec.physics.rotate || !frozen && body.angular.is_some(),
                mass: spec.physics.mass,
            },
            driven: false,
        };
        let old = self.pull(index, Kind::Body)?;
        let new = self.kept(index, &old, new);
        self.changed.entry((node, Kind::Body)).or_insert(old);
        self.push(index, new, &|entity| entity)?;
        if waits {
            self.world.park(entity)?;
        }
        Ok(())
    }

    /// The new components with what the old ones were in the middle of.
    fn kept(&self, index: usize, old: &Pieces, mut new: Pieces) -> Pieces {
        match (old, &mut new) {
            (
                Pieces::Body {
                    body: Some(old), ..
                },
                Pieces::Body {
                    body: Some(new), ..
                },
            ) => {
                if new.inverse_mass > 0.0 || new.kinematic {
                    new.velocity = old.velocity;
                    if let (Some(new), Some(old)) = (&mut new.angular, &old.angular) {
                        new.velocity = old.velocity;
                    }
                }
            }
            (Pieces::Look(old), Pieces::Look(new)) => {
                let node = self.objects[index].node;
                let authored = self.authored_looks.get(&node);
                let mut look = old.clone().unwrap_or_default();
                let fresh = new.take().unwrap_or_default();
                // What the change is about, the rest as scripts left it.
                let same = |a: bool, b: bool| a && b;
                if !same(look.light.is_some(), fresh.light.is_some())
                    || authored.is_none_or(|look| look.light != fresh.light)
                {
                    look.light = fresh.light;
                }
                if !same(look.camera.is_some(), fresh.camera.is_some())
                    || authored.is_none_or(|look| look.camera != fresh.camera)
                {
                    look.camera = fresh.camera;
                }
                if !same(look.audio.is_some(), fresh.audio.is_some())
                    || authored.is_none_or(|look| look.audio != fresh.audio)
                {
                    look.audio = fresh.audio;
                }
                *new = Some(look);
            }
            _ => {}
        }
        new
    }

    /// Give a copy what scripts changed on the element of the original.
    /// What it names of other objects stays its own.
    fn copy_ui(&mut self, from: u32, to: u32) {
        if !self.changed.contains_key(&(from, Kind::Ui)) {
            return;
        }
        self.keep_ui(to);
        let Some(ui) = &mut self.ui else {
            return;
        };
        fn copy<T: Clone>(map: &mut BTreeMap<u32, T>, from: u32, to: u32) {
            if let Some(settings) = map.get(&from).cloned() {
                map.insert(to, settings);
            }
        }
        copy(&mut ui.rect_transforms, from, to);
        copy(&mut ui.canvas_groups, from, to);
        copy(&mut ui.images, from, to);
        copy(&mut ui.raw_images, from, to);
        copy(&mut ui.texts, from, to);
        let on = crate::ui_widgets::selectable(ui, from).map(|control| control.interactable);
        if let (Some(on), Some(control)) = (on, crate::ui_widgets::selectable_mut(ui, to)) {
            control.interactable = on;
        }
        if let Some(text) = self.widgets.texts.get(&from).cloned() {
            self.widgets.texts.insert(to, text);
        }
    }

    /// Copies that wait of an object and of those above it are not like
    /// them any more.
    pub(crate) fn retire_copies(&mut self, node: u32) {
        let mut at = self.index.get(&node).copied();
        while let Some(index) = at {
            let path = Wanted::Object(self.objects[index].node).pool();
            for pool in self.pools.iter_mut().filter(|pool| pool.path == path) {
                pool.path = RETIRED.into();
            }
            at = self.objects[index].parent;
        }
    }

    /// Whether scripts changed the components of an object.
    pub(crate) fn changes(&self, node: u32) -> bool {
        self.changed
            .range((node, Kind::Body)..=(node, Kind::Shown))
            .next()
            .is_some()
    }

    /// Objects whose components scripts changed.
    pub(crate) fn changed_nodes(&self) -> BTreeSet<u32> {
        self.changed.keys().map(|(node, _)| *node).collect()
    }

    /// The components of the start on an object again (its entity is the
    /// caller's to roll back).
    pub(crate) fn ungraft(&mut self, node: u32) -> Result<()> {
        let Some(&index) = self.index.get(&node) else {
            return Ok(());
        };
        let kinds: Vec<Kind> = self
            .changed
            .range((node, Kind::Body)..=(node, Kind::Shown))
            .map(|((_, kind), _)| *kind)
            .collect();
        for kind in kinds {
            let Some(old) = self.changed.remove(&(node, kind)) else {
                continue;
            };
            let added = self.pull(index, kind)?;
            if let Pieces::Body { physics, .. } = &added {
                for joint in physics.joint_entities() {
                    self.world.discard_parked(joint);
                }
            }
            if let Pieces::Body { physics, .. } = &old {
                for joint in physics.joint_entities() {
                    if self.world.is_parked(joint) {
                        self.world.unpark(joint)?;
                    }
                }
            }
            let mut old = old;
            if let Pieces::Body { body, mesh, .. } = &mut old {
                // They come with the entity.
                (*body, *mesh) = (None, None);
            }
            self.push(index, old, &|entity| entity)?;
        }
        Ok(())
    }

    /// Take the objects of another stage in. Returns what to add to the
    /// ids of its entities.
    fn absorb(&mut self, mut other: Stage) -> Result<u32> {
        if self.objects.len() + other.objects.len() > MAX_LIVE_OBJECTS {
            return Err(Error(format!(
                "a game holds at most {MAX_LIVE_OBJECTS} objects"
            )));
        }
        if other.index.keys().any(|node| self.index.contains_key(node)) {
            return Err(Error("the new objects have ids of others".into()));
        }
        self.release();
        self.census.join(std::mem::take(&mut other.census));
        self.family += 1;
        let by = self.world.next_place();
        let parked = other.world.unpark_all()?;
        axiom_physics::renumber(&mut other.world, |entity| entity + by);
        for entity in parked {
            other.world.park(entity)?;
        }
        self.world.adopt(other.world, self.checkpoint, by)?;
        let first = self.objects.len();
        for mut object in other.objects {
            object.entity += by;
            object.parent = object.parent.map(|at| at + first);
            object.authored.parent = object.authored.parent.map(|at| at + first);
            object.children.iter_mut().for_each(|at| *at += first);
            let at = self.objects.len();
            self.index.insert(object.node, at);
            self.by_entity.insert(object.entity, at);
            self.entities.insert(object.node, object.entity);
            self.objects.push(object);
        }
        self.animated.extend(other.animated);
        self.posed.extend(other.posed);
        self.incarnations.extend(other.incarnations);
        self.nav_sources.extend(other.nav_sources);
        self.looks.extend(other.looks);
        self.authored_looks.extend(other.authored_looks);
        self.texts.extend(other.texts);
        self.authored_texts.extend(other.authored_texts);
        self.self_driven
            .extend(other.self_driven.into_iter().map(|entity| entity + by));
        self.animators.absorb(other.animators);
        self.players.absorb(other.players.components());
        if let Some(from) = other.ui {
            let ui = self.ui.get_or_insert_with(Default::default);
            for id in from.objects() {
                ui.copy_object(&from, id, id);
            }
            self.widgets
                .restart_where(&from, |id| other.index.contains_key(&id));
        }
        if let Some(from) = other.constraints {
            let constraints = self.constraints.get_or_insert_with(Default::default);
            for id in from.objects() {
                constraints.copy_object(&from, id, id, &|_| None);
            }
            constraints.more.extend(from.more);
        }
        match (&mut self.navigation, other.navigation) {
            (Some(own), Some(from)) => own.absorb(from),
            (own @ None, from) => *own = from,
            _ => {}
        }
        if let Some(from) = other.physics {
            let own = self.physics.get_or_insert_with(Default::default);
            own.absorb(from, &|entity| entity + by);
        }
        match (&mut self.media, other.media) {
            (Some(own), Some(from)) => own.absorb(from),
            (own @ None, from) => *own = from,
            _ => {}
        }
        let mut waiting = Vec::new();
        for pool in other.pools {
            let instances = pool.instances.into_iter();
            let instances: Vec<Vec<usize>> = instances
                .map(|nodes| nodes.into_iter().map(|at| at + first).collect())
                .collect();
            let known = self.pools.iter().position(|own| own.path == pool.path);
            let own = known.unwrap_or_else(|| {
                self.pools.push(Spawner {
                    path: pool.path,
                    ..Default::default()
                });
                self.pools.len() - 1
            });
            let own = &mut self.pools[own];
            let from = own.instances.len();
            // Those that wait longer go first.
            own.free.splice(0..0, (from..from + instances.len()).rev());
            waiting.extend(instances.iter().flatten().copied());
            own.instances.extend(instances);
        }
        self.add_stock(&waiting);
        Ok(by)
    }

    /// Whether a node belongs to an instance of a pool: the pool's path,
    /// when it is the instance's root.
    pub fn instance_of(&self, index: usize) -> Option<&str> {
        self.pools
            .iter()
            .find(|pool| pool.instances.iter().any(|nodes| nodes[0] == index))
            .map(|pool| pool.path.as_str())
    }

    /// The free and all instances of a pool.
    pub fn pool_size(&self, path: &str) -> (usize, usize) {
        let pools = self.pools.iter().filter(|pool| pool.path == path);
        pools.fold((0, 0), |(free, all), pool| {
            (free + pool.free.len(), all + pool.instances.len())
        })
    }

    /// Objects in one instance of a pool.
    pub fn pool_objects(&self, path: &str) -> usize {
        let pool = self.pools.iter().find(|pool| pool.path == path);
        pool.and_then(|pool| pool.instances.first())
            .map_or(0, Vec::len)
    }

    /// Give the objects of a copy what changed on those of the original:
    /// their places, names, tags, switches, looks, texts, meshes and the
    /// state of their bodies. Returns the pairs of ids.
    pub(crate) fn copy_state(&mut self, from: usize, to: usize) -> Copied {
        // Both are built from the same objects in the same order; what the
        // scripts moved elsewhere since is left out.
        let mut pairs = vec![(from, to)];
        let mut at = 0;
        while at < pairs.len() {
            let (from, to) = pairs[at];
            let own = |stage: &Self, of: usize| -> Vec<usize> {
                let children = stage.objects.iter().enumerate();
                children
                    .filter(|(_, child)| child.authored.parent == Some(of))
                    .map(|(index, _)| index)
                    .collect()
            };
            let (sources, copies) = (own(self, from), own(self, to));
            if sources.len() == copies.len() {
                pairs.extend(sources.into_iter().zip(copies));
            }
            at += 1;
        }
        let mut ids = Vec::with_capacity(pairs.len());
        let mut copied = Copied::default();
        let mut left: HashSet<usize> = HashSet::new();
        for &(from, to) in &pairs {
            // One that is destroyed or elsewhere now is not in the copy.
            let parent = self.objects[to].parent;
            if parent.is_some_and(|parent| left.contains(&parent)) {
                left.insert(to);
                continue;
            }
            let moved = from != pairs[0].0
                && self.objects[from].parent != self.objects[from].authored.parent;
            if self.destroyed(from) || moved {
                left.insert(to);
                copied.gone.push(to);
                continue;
            }
            let (source, copy) = (self.objects[from].node, self.objects[to].node);
            let (name, tag, local) = {
                let object = &self.objects[from];
                (object.name.clone(), object.tag.clone(), object.local)
            };
            let mass = self.objects[from].mass;
            let stands = self.objects[from].parent == self.objects[from].authored.parent;
            let object = &mut self.objects[to];
            (object.name, object.tag, object.mass) = (name, tag, mass);
            if !ids.is_empty() && stands {
                object.local = local;
            }
            if let Some(look) = self.looks.get(&source).cloned() {
                self.looks.insert(copy, look);
            }
            if let Some(text) = self.texts.get(&source).cloned() {
                self.texts.insert(copy, text);
            }
            if let Some(mesh) = self.runtime_meshes.get(&source).cloned() {
                self.runtime_meshes.insert(copy, mesh);
            }
            if let Some(feed) = self.mesh_colliders.get(&source) {
                let feed = crate::mesh_collider::Feed::new(feed.mesh.clone());
                self.mesh_colliders.insert(copy, feed);
            }
            let body = self.body(from).copied();
            if let (Some(body), Some(own)) = (body, self.body(to).copied()) {
                // The copy keeps its place, turn and triangles.
                let mut next = body;
                (next.position, next.mesh, next.rest) = (own.position, own.mesh, 0);
                (next.shape, next.half_extents) = (own.shape, own.half_extents);
                next.angular = match (body.angular, own.angular) {
                    (Some(from), Some(mut own)) => {
                        own.velocity = from.velocity;
                        Some(own)
                    }
                    (_, own) => own,
                };
                // It was valid on the original.
                let _ = self.edit_body(to, |body| *body = next);
            }
            self.copy_ui(source, copy);
            ids.push((source, copy));
            // Those put under it since the start are copied on their own.
            for &child in &self.objects[from].children {
                let object = &self.objects[child];
                if object.authored.parent != Some(from) && object.extra_of.is_none() {
                    copied.more.push((child, to));
                }
            }
        }
        copied.pairs = ids;
        copied
    }

    /// Let go of the waiting instances of a pool for good. Indices of
    /// objects change: `moved` gives the new one of each that stays.
    /// Returns the ids of the objects that went.
    pub fn drop_pool(&mut self, path: &str) -> Result<(BTreeSet<u32>, Vec<Option<usize>>)> {
        let mut gone = BTreeSet::new();
        for pool in self.pools.iter_mut().filter(|pool| pool.path == path) {
            let free: HashSet<usize> = pool.free.drain(..).collect();
            let mut kept = Vec::new();
            for (at, nodes) in std::mem::take(&mut pool.instances).into_iter().enumerate() {
                if free.contains(&at) {
                    gone.extend(nodes);
                } else {
                    kept.push(nodes);
                }
            }
            pool.instances = kept;
        }
        self.pools.retain(|pool| !pool.instances.is_empty());
        self.release();
        let mut next = 0;
        let moved: Vec<Option<usize>> = (0..self.objects.len())
            .map(|at| {
                (!gone.contains(&at)).then(|| {
                    next += 1;
                    next - 1
                })
            })
            .collect();
        let mut keep = |at: usize| moved[at].is_some();
        let nodes: BTreeSet<u32> = gone.iter().map(|&at| self.objects[at].node).collect();
        let entities: HashSet<u32> = gone.iter().map(|&at| self.objects[at].entity).collect();
        for &node in &nodes {
            self.census.set(node, Vec::new());
            self.first_census.remove(&node);
        }
        fn only<T>(list: &mut Vec<T>, keep: &mut dyn FnMut(usize) -> bool) {
            let mut at = 0;
            list.retain(|_| {
                at += 1;
                keep(at - 1)
            });
        }
        only(&mut self.objects, &mut keep);
        only(&mut self.animated, &mut keep);
        only(&mut self.posed, &mut keep);
        only(&mut self.incarnations, &mut keep);
        let stays = |node: &u32| !nodes.contains(node);
        for object in &mut self.objects {
            object.parent = object.parent.and_then(|at| moved[at]);
            object.authored.parent = object.authored.parent.and_then(|at| moved[at]);
            object.children = object.children.iter().filter_map(|&at| moved[at]).collect();
        }
        for pool in &mut self.pools {
            for instance in &mut pool.instances {
                *instance = instance.iter().filter_map(|&at| moved[at]).collect();
            }
        }
        self.take_stock();
        let places = || self.objects.iter().enumerate();
        self.index = places().map(|(at, object)| (object.node, at)).collect();
        self.by_entity = places().map(|(at, object)| (object.entity, at)).collect();
        self.entities.retain(|node, _| stays(node));
        self.looks.retain(|node, _| stays(node));
        self.nav_sources.retain(|node, _| stays(node));
        self.authored_looks.retain(|node, _| stays(node));
        self.texts.retain(|node, _| stays(node));
        self.authored_texts.retain(|node, _| stays(node));
        self.runtime_meshes.retain(|node, _| stays(node));
        self.mesh_colliders.retain(|node, _| stays(node));
        self.self_driven.retain(|entity| !entities.contains(entity));
        self.animators.split(|node| nodes.contains(&node));
        self.players.retain(|node| stays(&node));
        if let Some(ui) = &mut self.ui {
            ui.retain(|node| stays(&node));
            self.widgets.forget(|node| nodes.contains(&node));
        }
        if let Some(constraints) = &mut self.constraints {
            constraints.retain(|node| stays(&node));
        }
        if let Some(navigation) = &mut self.navigation {
            navigation.split(|node| nodes.contains(&node));
        }
        if let Some(media) = &mut self.media {
            media.split(|node| nodes.contains(&node));
        }
        let mut entities = entities;
        if let Some(physics) = &mut self.physics {
            // Joints are entities of their own.
            let gone = physics.split(&|node| nodes.contains(&node), &entities);
            entities.extend(gone.joint_entities());
        }
        self.world.forget(self.checkpoint, &entities);
        Ok((nodes, moved))
    }
}

impl Game {
    /// Split a part's game into the stage, the scripts and the rest.
    pub(crate) fn taken_apart(self) -> (Stage, Option<crate::behaviors::Behaviors>, PartRest) {
        let rest = PartRest {
            events: self.events,
            event_bounds: self.event_bounds,
            spawn_assets: self.spawn_assets,
            body_entities: self.body_entities,
        };
        (self.stage, self.behaviors, rest)
    }

    /// What joined and left since the last call, in order, for hosts.
    pub fn drain_growth(&self) -> Vec<Growth> {
        self.behaviors
            .as_ref()
            .map(crate::behaviors::Behaviors::drain_growth)
            .unwrap_or_default()
    }

    /// What hosts need of objects as they are now (see [`Growth::Body`]).
    pub fn content_of(&self, nodes: &BTreeSet<u32>) -> Option<Content> {
        self.behaviors.as_ref()?.content_of(nodes)
    }

    /// Prepare new objects for the host where they are built, not on the
    /// frame they join in.
    pub fn set_preparer(&mut self, preparer: Preparer) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.set_preparer(preparer);
        }
    }

    /// How often scripts have waited for objects to be built.
    pub fn build_waits(&self) -> u32 {
        self.behaviors
            .as_ref()
            .map_or(0, crate::behaviors::Behaviors::build_waits)
    }

    /// Whether objects are built in the background now.
    pub fn is_growing(&self) -> bool {
        self.behaviors
            .as_ref()
            .is_some_and(crate::behaviors::Behaviors::is_growing)
    }

    /// The event components of an object, for another game.
    pub(crate) fn take_events(&mut self, node: u32) -> Option<EventRuntime> {
        Some(self.events.as_mut()?.split(node))
    }

    /// The event components of the start on an object again.
    pub(crate) fn restore_events(&mut self, node: u32) {
        if let (Some(own), Some(old)) = (&mut self.events, self.event_changes.remove(&node)) {
            own.split(node);
            own.absorb(old);
        }
    }

    /// Take in what the scripts' stage could not.
    pub(crate) fn finish_growth(&mut self) {
        let Some(behaviors) = &self.behaviors else {
            return;
        };
        for rest in behaviors.take_rest() {
            let rest = match rest {
                Rest::Part(rest) => rest,
                Rest::Events(node, from) => {
                    let own = self.events.get_or_insert_with(|| {
                        EventRuntime::new(Default::default(), BTreeMap::new())
                    });
                    let old = own.split(node);
                    self.event_changes.entry(node).or_insert(old);
                    own.absorb(from);
                    continue;
                }
                Rest::Restore(node) => {
                    self.restore_events(node);
                    continue;
                }
            };
            self.event_bounds.extend(rest.event_bounds);
            self.spawn_assets.extend(rest.spawn_assets);
            self.body_entities.extend(rest.body_entities);
            match (&mut self.events, rest.events) {
                (Some(own), Some(from)) => own.absorb(from),
                (own @ None, from) => *own = from,
                _ => {}
            }
        }
    }
}

impl PartRest {
    pub fn shifted(mut self, by: u32) -> Self {
        let entities = std::mem::take(&mut self.body_entities).into_iter();
        self.body_entities = entities.map(|entity| entity + by).collect();
        self
    }
}

/// Take a part into the scene scripts have now.
pub(crate) fn take_in(host: &mut crate::script_host::Host, part: Part) -> Result<()> {
    let (stage, behaviors, rest) = part.game.taken_apart();
    let by = host.stage.absorb(stage)?;
    if let Some(behaviors) = behaviors {
        behaviors.move_into(host);
    }
    host.rest.push(Rest::Part(rest.shifted(by)));
    host.growth.push(Growth::Joined(part.content, part.ready));
    Ok(())
}
