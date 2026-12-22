//! Instantiate an authoring scene into a headless, fixed-step game world.
#![forbid(unsafe_code)]

pub mod animators;
#[cfg(feature = "audio")]
pub mod audio;
pub mod behaviors;
pub mod cloth;
pub mod constraints;
#[cfg(feature = "desktop")]
pub mod desktop;
pub mod effects;
pub mod events;
pub mod media;
pub mod meshes;
pub mod native;
pub mod navigation;
pub mod particles;
pub mod physics;
pub mod physics_runtime;
pub mod players;
pub mod probe;
pub mod runtime;
pub mod script;
pub mod script_fields;
mod session;
#[cfg(feature = "render")]
pub mod skinning;
pub mod ui;
#[cfg(feature = "render")]
pub mod ui_canvas;
pub mod ui_document;
#[cfg(feature = "render")]
pub mod ui_render;
pub mod ui_widgets;
#[cfg(feature = "render")]
pub mod video_render;
use behaviors::{Behaviors, ScriptSource};
use script::{Event, Program, Script};

use axiom_animation::{Clip, RuntimePose};
use axiom_core::{Error, Result};
use axiom_physics::{
    contacts::{ContactConfig, ContactTracker},
    initialize, Body3d, BODY_COMPONENT,
};
pub use axiom_physics::{ColliderShape, CollisionFilter};
use axiom_runtime::{Component, SystemFn, SystemSpec, World};
use axiom_scene::Scene;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use native::{NativeLogic, NativeTick, RuntimeVisual, RUNTIME_VISUAL};
pub use physics::{Axis, ColliderExtra};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

pub use axiom_runtime::FIXED_DT;

/// Initialize the optional desktop renderer on the host's window.
#[cfg(feature = "desktop")]
pub fn create_renderer(
    window: std::sync::Arc<winit::window::Window>,
) -> Result<axiom_render::gpu3d::Renderer3d> {
    pollster::block_on(axiom_render::gpu3d::Renderer3d::new(window))
}

const MAX_BODIES: usize = 256;
const MAX_RULE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodySpec {
    pub node: u32,
    pub half_extents: [f32; 3],
    #[serde(default, skip_serializing_if = "ColliderShape::is_box")]
    pub shape: ColliderShape,
    #[serde(default, skip_serializing_if = "CollisionFilter::is_default")]
    pub collision: CollisionFilter,
    #[serde(default)]
    pub dynamic: bool,
    /// Mass, material and behaviour (Rigidbody and physic material).
    #[serde(default, skip_serializing_if = "BodyPhysics::is_default")]
    pub physics: BodyPhysics,
    /// Center, capsule direction and Mesh Collider settings.
    #[serde(default, skip_serializing_if = "ColliderExtra::is_default")]
    pub collider: ColliderExtra,
}

/// Rigidbody and physic-material settings of a body; defaults match the
/// engine's earlier fixed values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BodyPhysics {
    /// Kilograms, 0.01..1000 (dynamic bodies).
    pub mass: f32,
    /// Gravity multiplier, -10..10.
    pub gravity_scale: f32,
    /// Linear drag per second, 0..100.
    pub damping: f32,
    /// 0..1.
    pub friction: f32,
    /// Bounciness 0..1.
    pub bounciness: f32,
    /// Spheres and boxes roll and tumble instead of sliding upright.
    pub rotate: bool,
    /// Reports overlaps (ctx.trigger_enter) without blocking movement.
    pub trigger: bool,
    /// Moved only by scripts and animation, never by forces.
    pub kinematic: bool,
    /// Frozen position (bits 0-2) and rotation (bits 3-5) axes.
    pub locks: u8,
    /// Angular drag per second.
    pub angular_damping: f32,
    /// Continuous collision detection (spheres).
    pub continuous: bool,
}

impl Default for BodyPhysics {
    fn default() -> Self {
        Self {
            mass: 1.0,
            gravity_scale: 1.0,
            damping: 0.0,
            friction: 0.6,
            bounciness: 0.0,
            rotate: false,
            trigger: false,
            kinematic: false,
            locks: 0,
            angular_damping: 0.0,
            continuous: false,
        }
    }
}

impl BodyPhysics {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        if !(0.01..=1000.0).contains(&self.mass)
            || !(-10.0..=10.0).contains(&self.gravity_scale)
            || !(0.0..=100.0).contains(&self.damping)
            || !(0.0..=1.0).contains(&self.friction)
            || !(0.0..=1.0).contains(&self.bounciness)
            || self.locks > 63
            || !(0.0..=100.0).contains(&self.angular_damping)
        {
            return Err(Error("invalid rigidbody settings".into()));
        }
        Ok(())
    }

    /// Apply to a body created for the spec.
    pub fn apply(&self, body: &mut Body3d) {
        if body.inverse_mass > 0.0 {
            body.inverse_mass = 1.0 / self.mass;
            if self.rotate && body.angular.is_none() {
                body.angular = Some(axiom_physics::AngularMotion::default());
            }
            body.locks = self.locks;
            body.angular_damping = self.angular_damping;
            body.ccd = self.continuous && body.shape == ColliderShape::Sphere;
        }
        body.gravity_scale = self.gravity_scale;
        body.damping = self.damping;
        body.friction = self.friction;
        body.restitution = self.bounciness;
        body.trigger = self.trigger;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub version: u32,
    pub player: u32,
    pub bodies: Vec<BodySpec>,
    #[serde(default)]
    pub pickups: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Program>,
}

impl Rules {
    /// An unconstrained native gameplay scene, with no built-in player or objective.
    pub fn native(bodies: Vec<BodySpec>) -> Self {
        Self {
            version: 3,
            player: 0,
            bodies,
            pickups: Vec::new(),
            script: None,
        }
    }

    /// Portable physics-only scene: no required player, objective or native code.
    pub fn physics_only(bodies: Vec<BodySpec>) -> Self {
        Self {
            version: 4,
            ..Self::native(bodies)
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_RULE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        if bytes.len() as u64 > MAX_RULE_BYTES {
            return Err(Error("game rules exceed byte limit".into()));
        }
        serde_json::from_slice(&bytes).map_err(|error| Error(error.to_string()))
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Input {
    pub left: bool,
    pub right: bool,
    pub forward: bool,
    pub backward: bool,
}

impl Input {
    fn direction(self) -> Vec2 {
        Vec2::new(
            f32::from(u8::from(self.right)) - f32::from(u8::from(self.left)),
            f32::from(u8::from(self.backward)) - f32::from(u8::from(self.forward)),
        )
        .normalize_or_zero()
    }
}

/// Remove a destroyed object's further components with it.
fn despawn_extras(world: &mut World, objects: &[Object], owner: u32) -> Result<()> {
    for object in objects
        .iter()
        .filter(|object| object.extra_of == Some(owner))
    {
        if world.get(object.entity).is_ok() {
            world.despawn(object.entity)?;
        }
    }
    Ok(())
}

struct Object {
    node: u32,
    name: String,
    entity: u32,
    asset: Option<String>,
    matrix: Mat4,
    /// Parent object index and the authored transform relative to it:
    /// undriven children follow a moving (scripted, animated or simulated) parent.
    parent: Option<usize>,
    local: Mat4,
    pickup: bool,
    render_proxy: bool,
    /// The object's offset and rotation in its body's frame: drawn at
    /// body position − q·offset with rotation q·rotation.
    body_offset: Vec3,
    body_rotation: Quat,
    /// The object this hidden node holds a further component of.
    extra_of: Option<u32>,
}

pub struct RenderObject<'a> {
    /// Authored node ID, or zero for a runtime-spawned entity.
    pub node: u32,
    pub entity: u32,
    pub asset: Option<&'a str>,
    pub matrix: Mat4,
    pub tint: [f32; 4],
}

/// Trusted additive setup for the actual playable world, before its reset
/// checkpoint is created. Node IDs are translated to runtime entity IDs.
pub struct GameSetup<'a> {
    world: &'a mut World,
    entities: &'a BTreeMap<u32, u32>,
    scene: &'a Scene,
    animation: &'a mut Option<RuntimePose>,
    animators: &'a mut animators::SceneAnimators,
    contacts: &'a mut Option<ContactTracker>,
    native_mode: bool,
    native_logic: &'a mut Option<NativeLogic>,
    spawn_assets: &'a mut BTreeSet<String>,
    render_proxies: &'a mut BTreeSet<u32>,
    behaviors: &'a mut Option<Behaviors>,
    events: &'a mut Option<events::EventRuntime>,
    event_bounds: &'a mut BTreeMap<String, (Vec3, Vec3)>,
    players: &'a mut players::PlayerRuntime,
    ui: &'a mut Option<ui::UiComponents>,
    navigation: &'a mut Option<navigation::NavRuntime>,
    constraints: &'a mut Option<constraints::ConstraintComponents>,
    /// Mesh and Terrain colliders waiting for their triangles.
    pending_meshes: &'a mut BTreeMap<u32, BodySpec>,
    /// Bodies' frames relative to their objects (offset, rotation).
    body_frames: &'a mut BTreeMap<u32, (Vec3, Quat)>,
    /// Objects given bodies during setup.
    created_bodies: &'a mut BTreeSet<u32>,
    /// Hidden component nodes and their objects.
    extras: &'a mut BTreeMap<u32, u32>,
    physics: &'a mut Option<physics_runtime::PhysicsRuntime>,
    media: &'a mut Option<media::MediaRuntime>,
}

/// Triangles of a Mesh or Terrain collider in world space.
#[derive(Debug, Clone, Default)]
pub struct ColliderMesh {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Terrains push out along their faces.
    pub one_sided: bool,
}

impl GameSetup<'_> {
    /// Nodes that only hold a further component of another object (their
    /// parent): `node → object`. Call it before the other setters. Their
    /// colliders become parts of the object's body, contacts and hits are
    /// reported on the object, scripts do not find them, and they go when
    /// it is destroyed.
    pub fn set_extras(&mut self, extras: BTreeMap<u32, u32>) -> Result<()> {
        for (node, owner) in &extras {
            if !self.entities.contains_key(node)
                || !self.entities.contains_key(owner)
                || extras.contains_key(owner)
            {
                return Err(Error("invalid component node".into()));
            }
        }
        *self.extras = extras;
        Ok(())
    }

    /// Whether the node's collider moves with a Rigidbody.
    fn on_rigidbody(&self, node: u32) -> bool {
        self.extras
            .get(&node)
            .and_then(|owner| self.entities.get(owner))
            .is_some_and(|&entity| {
                self.world
                    .components()
                    .column::<Body3d>(BODY_COMPONENT)
                    .is_ok_and(|bodies| {
                        bodies
                            .get(entity)
                            .is_some_and(|body| body.inverse_mass > 0.0)
                    })
            })
    }

    /// Give Mesh and Terrain colliders their triangles (world space). A
    /// Mesh Collider on a Rigidbody (convex) collides as its bounds' box.
    pub fn set_collider_meshes(&mut self, meshes: BTreeMap<u32, ColliderMesh>) -> Result<()> {
        for (node, mesh) in meshes {
            let Some(spec) = self.pending_meshes.remove(&node) else {
                continue;
            };
            let entity = *self
                .entities
                .get(&node)
                .ok_or_else(|| Error("unknown mesh collider object".into()))?;
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for vertex in &mesh.vertices {
                lo = lo.min(Vec3::from_array(*vertex));
                hi = hi.max(Vec3::from_array(*vertex));
            }
            if mesh.vertices.is_empty() || !lo.is_finite() || !hi.is_finite() {
                return Err(Error(format!(
                    "object {node}: the mesh collider has no triangles"
                )));
            }
            let center = (lo + hi) * 0.5;
            let half = ((hi - lo) * 0.5)
                .max(Vec3::splat(0.005))
                .min(Vec3::splat(500.0));
            let origin = self.scene.world_matrix(node)?;
            let (_, rotation, translation) = origin.to_scale_rotation_translation();
            let mut body = if spec.dynamic && !spec.physics.kinematic {
                Body3d::dynamic(center.to_array(), half.to_array())
            } else {
                Body3d::fixed(center.to_array(), half.to_array())
            };
            body.collision = spec.collision;
            spec.physics.validate()?;
            spec.physics.apply(&mut body);
            if body.inverse_mass == 0.0 && !self.on_rigidbody(node) {
                // Static: the triangles themselves.
                axiom_physics::shapes::initialize(self.world)?;
                let relative = mesh
                    .vertices
                    .iter()
                    .map(|v| (Vec3::from_array(*v) - center).to_array())
                    .collect();
                let shape =
                    axiom_physics::shapes::TriMesh::new(relative, mesh.triangles, mesh.one_sided)?;
                self.world.insert_component(
                    entity,
                    axiom_physics::shapes::MESH_COMPONENT,
                    axiom_physics::shapes::MeshShape(std::sync::Arc::new(shape)),
                )?;
                body.shape = if spec.shape == ColliderShape::Terrain {
                    ColliderShape::Terrain
                } else {
                    ColliderShape::Mesh
                };
                body.mesh = entity;
            }
            body.validate()?;
            self.world.insert_component(entity, BODY_COMPONENT, body)?;
            self.body_frames
                .insert(node, (center - translation, rotation));
        }
        Ok(())
    }

    /// Install Video Players, Playable Directors and UI Documents;
    /// `lengths` are the video clips' durations by path.
    pub fn set_media(
        &mut self,
        components: &effects::EffectComponents,
        lengths: &BTreeMap<String, f32>,
    ) -> Result<()> {
        components.validate(|id| self.entities.contains_key(&id))?;
        let media = media::MediaRuntime::new(components, lengths);
        *self.media = (!media.is_empty()).then_some(media);
        Ok(())
    }

    /// Install joints, articulations, Constant Forces, Character
    /// Controllers, Wheel Colliders and Cloth. `cloth_meshes` are the
    /// cloth objects' meshes, `winds` the scene's Wind Zones.
    pub fn set_physics(
        &mut self,
        components: &physics::PhysicsComponents,
        cloth_meshes: &BTreeMap<u32, cloth::Mesh>,
        winds: Vec<(u32, effects::WindZoneSettings)>,
    ) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        components.validate(|id| self.entities.contains_key(&id))?;
        let document = self.scene.document();
        let parents: BTreeMap<u32, u32> = document
            .nodes
            .iter()
            .filter_map(|node| Some((node.id, node.parent?)))
            .collect();
        let worlds: BTreeMap<u32, Mat4> = self
            .scene
            .iter()
            .map(|(node, matrix)| (node.id, *matrix))
            .collect();
        let mut scene = physics_runtime::PhysicsScene {
            world: self.world,
            entities: self.entities,
            parents: &parents,
            worlds: &worlds,
        };
        let (runtime, created) =
            physics_runtime::PhysicsRuntime::new(components, &mut scene, cloth_meshes, winds)?;
        for node in created {
            self.created_bodies.insert(node);
            if let Some(settings) = components.character_controllers.get(&node) {
                let (_, rotation, _) = worlds[&node].to_scale_rotation_translation();
                self.body_frames
                    .insert(node, (Vec3::from_array(settings.center), rotation));
            }
        }
        *self.physics = Some(runtime);
        Ok(())
    }

    /// Install the scene's Aim, Look At, Parent, Position, Rotation and
    /// Scale Constraints.
    pub fn set_constraints(&mut self, components: constraints::ConstraintComponents) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        components.validate(|id| self.entities.contains_key(&id))?;
        *self.constraints = Some(components);
        Ok(())
    }

    pub fn entity_for_node(&self, node: u32) -> Option<u32> {
        self.entities.get(&node).copied()
    }

    /// Compile file-backed behavior components before entering the runtime.
    pub fn set_behaviors(&mut self, sources: &[ScriptSource]) -> Result<()> {
        if sources.is_empty() {
            return Ok(());
        }
        if !self.native_mode || self.behaviors.is_some() {
            return Err(Error(
                "scripts require an unused portable scene runtime".into(),
            ));
        }
        *self.behaviors = Some(Behaviors::new(self.scene, sources, self.extras)?);
        Ok(())
    }

    /// Install the scene's event components. `cameras` gives the field of
    /// view of each object with a Camera (Physics Raycasters cast through
    /// it), `bounds` the local mesh box of each asset path (Graphic
    /// Raycasters hit those boxes).
    pub fn set_events(
        &mut self,
        components: events::EventComponents,
        cameras: BTreeMap<u32, f32>,
        bounds: BTreeMap<String, (Vec3, Vec3)>,
    ) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        let known = |id: u32| self.entities.contains_key(&id);
        components.validate(known, |id| cameras.contains_key(&id))?;
        *self.events = Some(events::EventRuntime::new(components, cameras));
        *self.event_bounds = bounds;
        Ok(())
    }

    /// Install the scene's NavMesh Agents, Obstacles and Off Mesh Links,
    /// baking the floors of `solids` (the static scene).
    pub fn set_navigation(
        &mut self,
        components: navigation::NavComponents,
        solids: &[navigation::NavSolid],
    ) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        components.validate(|id| self.entities.contains_key(&id))?;
        *self.navigation = Some(navigation::NavRuntime::new(&components, solids));
        Ok(())
    }

    /// Install the scene's canvases and layout components.
    pub fn set_ui(&mut self, components: ui::UiComponents) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        components.validate(|id| self.entities.contains_key(&id))?;
        *self.ui = Some(components);
        Ok(())
    }

    /// Install the scene's Player Inputs and Player Input Manager.
    pub fn set_players(&mut self, components: players::PlayerComponents) -> Result<()> {
        components.validate(|id| self.entities.contains_key(&id))?;
        *self.players = players::PlayerRuntime::new(components);
        Ok(())
    }

    /// Install the host-selected native gameplay implementation before play.
    /// The stable ID/version participate in session compatibility checks.
    pub fn set_native_logic(&mut self, logic: NativeLogic) -> Result<()> {
        if !self.native_mode || self.native_logic.is_some() {
            return Err(Error(
                "native logic requires an unused native game role".into(),
            ));
        }
        logic.validate()?;
        *self.native_logic = Some(logic);
        Ok(())
    }

    /// Keep a legacy authored proxy visible without inventing a physics body.
    /// This is a trusted host opt-in, not a default for empty scene nodes.
    pub fn render_static_proxy(&mut self, node: u32) -> Result<()> {
        if !self.native_mode
            || !self
                .scene
                .document()
                .nodes
                .iter()
                .any(|candidate| candidate.id == node && candidate.asset.is_none())
        {
            return Err(Error("proxy requires a native unmeshed scene node".into()));
        }
        self.render_proxies.insert(node);
        Ok(())
    }

    /// Declare an additional native spawn asset before host resource loading.
    pub fn allow_spawn_asset(&mut self, path: &str) -> Result<()> {
        if !self.native_mode {
            return Err(Error("runtime spawn assets require native mode".into()));
        }
        native::allow_asset(self.spawn_assets, path)
    }

    /// Asset paths declared for native spawning, including authored assets.
    /// A project host can validate these before starting any lifecycle hooks.
    pub fn spawn_asset_paths(&self) -> impl Iterator<Item = &str> {
        self.spawn_assets.iter().map(String::as_str)
    }

    /// Install a transform clip before play. Physics bodies and their
    /// ancestors cannot be animated; non-body nodes use the sampled pose.
    pub fn set_animation(&mut self, clip: Clip) -> Result<()> {
        let mut pose = RuntimePose::new(clip, self.scene)?;
        let bodies = self.world.components().column::<Body3d>(BODY_COMPONENT)?;
        for (&node, &entity) in self.entities {
            if pose.affects(node) && bodies.get(entity).is_some() {
                return Err(Error("animation affects a physics body".into()));
            }
        }
        pose.play()?;
        *self.animation = Some(pose);
        Ok(())
    }

    /// Install Animator components with their loaded clips. Animated bones
    /// move with their parents; physics bodies keep their simulated pose.
    pub fn set_animators(
        &mut self,
        components: &BTreeMap<u32, animators::AnimatorSettings>,
        clips: &BTreeMap<String, axiom_animation::model::ModelClip>,
    ) -> Result<()> {
        if !self.animators.is_empty() {
            return Err(Error("Animators are already installed".into()));
        }
        *self.animators = animators::SceneAnimators::new(self.scene.document(), components, clips)?;
        Ok(())
    }

    /// Opt in to body orientation using the authored world rotation.
    /// Static boxes accept zero angular velocity; dynamic bodies rotate.
    pub fn enable_body_rotation(&mut self, node: u32, velocity: [f32; 3]) -> Result<()> {
        let id = self
            .entity_for_node(node)
            .ok_or_else(|| Error("unknown body node".into()))?;
        let (_, rotation, _) = self
            .scene
            .world_matrix(node)?
            .to_scale_rotation_translation();
        let mut body = *self
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)?
            .get(id)
            .ok_or_else(|| Error("node has no authored body".into()))?;
        body.angular = Some(axiom_physics::AngularMotion {
            orientation: rotation.to_array(),
            velocity,
        });
        self.world.insert_component(id, BODY_COMPONENT, body)
    }

    /// Add a native center-distance constraint using authored node IDs.
    /// A joint is owned by an existing node and survives reset/session load.
    pub fn add_distance_joint(
        &mut self,
        owner: u32,
        a: u32,
        b: u32,
        settings: axiom_physics::joints::DistanceSettings,
    ) -> Result<()> {
        use axiom_physics::joints::{self, DistanceJoint, DISTANCE_COMPONENT};
        let entity = |node| {
            self.entity_for_node(node)
                .ok_or_else(|| Error("unknown joint node".into()))
        };
        let owner = entity(owner)?;
        let joint = DistanceJoint {
            a: entity(a)?,
            b: entity(b)?,
            settings,
        };
        if self
            .world
            .components()
            .column::<DistanceJoint>(DISTANCE_COMPONENT)
            .is_err()
        {
            joints::initialize(self.world)?;
        }
        joints::attach(self.world, owner, joint)
    }

    /// Opt in to post-step native collider contact transitions.
    pub fn enable_contacts(&mut self, config: ContactConfig) -> Result<()> {
        *self.contacts = Some(ContactTracker::new(config)?);
        Ok(())
    }

    pub fn register_component<T: Component>(
        &mut self,
        name: &str,
        schema: serde_json::Value,
        validate: fn(&T) -> Result<()>,
    ) -> Result<()> {
        self.world.components_mut().register(name, schema, validate)
    }

    pub fn insert_component<T: Component>(
        &mut self,
        node: u32,
        name: &str,
        value: T,
    ) -> Result<()> {
        if matches!(name, BODY_COMPONENT | RUNTIME_VISUAL) {
            return Err(Error(
                "game setup cannot replace authored physics bodies".into(),
            ));
        }
        let id = self
            .entity_for_node(node)
            .ok_or_else(|| Error("unknown authored game node".into()))?;
        self.world.insert_component(id, name, value)
    }

    pub fn register_system(&mut self, name: &str, run: SystemFn) -> Result<()> {
        self.world.register_system(name, run)
    }

    pub fn register_systems(&mut self, specs: &[SystemSpec<'_>]) -> Result<()> {
        self.world.register_systems(specs)
    }
}

/// Play state is separate from the authoring scene. Reset restores a native checkpoint.
pub struct Game {
    world: World,
    objects: Vec<Object>,
    entities: BTreeMap<u32, u32>,
    player: u32,
    native_mode: bool,
    native_logic: Option<NativeLogic>,
    spawn_assets: BTreeSet<String>,
    checkpoint: u32,
    reset_epoch: u64,
    event_baseline: usize,
    session_definition: serde_json::Value,
    body_entities: BTreeSet<u32>,
    pickup_count: usize,
    script: Option<Script>,
    behaviors: Option<Behaviors>,
    animation: Option<RuntimePose>,
    animators: animators::SceneAnimators,
    /// Animated local matrix of each object (index-aligned with objects).
    animated: Vec<Option<Mat4>>,
    contacts: Option<ContactTracker>,
    /// Event System, raycasters and Event Triggers (see [`events`]).
    events: Option<events::EventRuntime>,
    /// Local mesh boxes by asset path (Graphic Raycasters).
    event_bounds: BTreeMap<String, (Vec3, Vec3)>,
    event_input_tick: Option<u64>,
    /// Sound and particle requests of Event Trigger entries.
    event_sounds: std::sync::Mutex<Vec<behaviors::SoundRequest>>,
    event_particles: std::sync::Mutex<Vec<behaviors::ParticleRequest>>,
    /// Input devices, Player Inputs and the Player Input Manager.
    players: players::PlayerRuntime,
    /// Canvases and layout components, and their layout for the screen.
    ui: Option<ui::UiComponents>,
    ui_layout: ui::UiLayout,
    /// Values and states of UI controls (Toggle, Slider, Input Field…).
    widgets: ui_widgets::WidgetRuntime,
    /// The game view's size in pixels (from the host's pointer).
    screen: [f32; 2],
    /// NavMesh Agents, Obstacles and Off Mesh Links over the baked floors.
    navigation: Option<navigation::NavRuntime>,
    /// Constraints applied to world matrices.
    constraints: Option<constraints::ConstraintComponents>,
    /// Local matrices set by physics (wheel suspension, steering, spin).
    posed: Vec<Option<Mat4>>,
    /// Joints, controllers, wheels, forces and cloth.
    physics: Option<physics_runtime::PhysicsRuntime>,
    /// Static bodies placed by the runtime (character capsules).
    self_driven: BTreeSet<u32>,
    /// Video Players, Playable Directors and UI Documents.
    media: Option<media::MediaRuntime>,
}

impl Game {
    pub fn new(scene: &Scene, rules: &Rules) -> Result<Self> {
        Self::with_setup(scene, rules, |_| Ok(()))
    }

    /// Configure native component data and systems before capturing reset state.
    pub fn with_setup(
        scene: &Scene,
        rules: &Rules,
        configure: impl FnOnce(&mut GameSetup<'_>) -> Result<()>,
    ) -> Result<Self> {
        let valid_mode = match rules.version {
            1 => rules.script.is_none() && !rules.pickups.is_empty(),
            2 => rules.script.is_some() && rules.pickups.is_empty(),
            3 => rules.script.is_none() && rules.pickups.is_empty(),
            4 => rules.player == 0 && rules.script.is_none() && rules.pickups.is_empty(),
            _ => false,
        };
        if !valid_mode
            || rules.bodies.len() > MAX_BODIES
            || rules.pickups.len() > scene.document().nodes.len()
        {
            return Err(Error("invalid game rules version or limits".into()));
        }
        let nodes: BTreeSet<_> = scene.document().nodes.iter().map(|node| node.id).collect();
        let parents: BTreeSet<_> = scene
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.parent)
            .collect();
        let mut specs = BTreeMap::new();
        for spec in &rules.bodies {
            if !nodes.contains(&spec.node) || specs.insert(spec.node, spec).is_some() {
                return Err(Error("body must reference a unique scene node".into()));
            }
        }
        let native_mode = matches!(rules.version, 3 | 4);
        if !(native_mode && rules.player == 0)
            && !specs.get(&rules.player).is_some_and(|spec| spec.dynamic)
        {
            return Err(Error("player must have a dynamic body".into()));
        }
        let mut pickups = BTreeSet::new();
        for &id in &rules.pickups {
            if !nodes.contains(&id)
                || parents.contains(&id)
                || specs.contains_key(&id)
                || !pickups.insert(id)
            {
                return Err(Error("pickup must reference a unique non-body leaf".into()));
            }
        }

        let script = rules
            .script
            .as_ref()
            .map(|program| Script::new(program.clone(), scene, rules.player))
            .transpose()?;
        let mut world = World::default();
        initialize(&mut world)?;
        let mut spawn_assets = BTreeSet::new();
        if native_mode {
            native::register_visuals(&mut world)?;
        }
        let mut objects = Vec::with_capacity(nodes.len());
        let mut entities = BTreeMap::new();
        let mut pending_meshes = BTreeMap::new();
        for (node, matrix) in scene.iter() {
            if native_mode {
                if let Some(path) = &node.asset {
                    native::allow_asset(&mut spawn_assets, path)?;
                }
            }
            let entity = world.spawn(node.name.clone(), [0.0; 2], [0.0; 2])?;
            entities.insert(node.id, entity);
            let (_, authored_rotation, _) = matrix.to_scale_rotation_translation();
            let mut frame = (Vec3::ZERO, authored_rotation);
            if let Some(spec) = specs.get(&node.id) {
                spec.collider.validate()?;
                if matches!(spec.shape, ColliderShape::Mesh | ColliderShape::Terrain) {
                    // Created with its triangles (GameSetup::set_collider_meshes).
                    pending_meshes.insert(node.id, (*spec).clone());
                } else {
                    let center = Vec3::from_array(spec.collider.center);
                    let position = (matrix.w_axis.truncate() + center).to_array();
                    let mut body = if spec.dynamic && !spec.physics.kinematic {
                        Body3d::dynamic(position, spec.half_extents)
                    } else {
                        Body3d::fixed(position, spec.half_extents)
                    };
                    body.shape = spec.shape;
                    body.collision = spec.collision;
                    spec.physics.validate()?;
                    if spec.shape == ColliderShape::Capsule {
                        let axis =
                            axiom_physics::shapes::axis_rotation(spec.collider.direction.index());
                        if axis != Quat::IDENTITY {
                            body.angular = Some(axiom_physics::AngularMotion {
                                orientation: axis.to_array(),
                                velocity: [0.0; 3],
                            });
                            if !spec.physics.rotate {
                                body.locks |= axiom_physics::lock::ALL_ROTATION;
                            }
                        }
                    }
                    spec.physics.apply(&mut body);
                    if spec.shape == ColliderShape::Capsule
                        && body.angular.is_some()
                        && !spec.physics.rotate
                    {
                        body.locks |= axiom_physics::lock::ALL_ROTATION;
                    }
                    let q0 = body.orientation();
                    frame = (q0.conjugate() * center, q0.conjugate() * authored_rotation);
                    world.insert_component(entity, BODY_COMPONENT, body)?;
                }
            }
            objects.push(Object {
                node: node.id,
                name: node.name.clone(),
                entity,
                asset: node.asset.clone(),
                matrix: *matrix,
                parent: None,
                local: Mat4::IDENTITY,
                pickup: pickups.contains(&node.id),
                render_proxy: false,
                body_offset: frame.0,
                body_rotation: frame.1,
                extra_of: None,
            });
        }
        let index: BTreeMap<u32, usize> = objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        for (child, (node, _)) in scene.iter().enumerate() {
            if let Some(parent) = node.parent.and_then(|parent| index.get(&parent).copied()) {
                let local = objects[parent].matrix.inverse() * objects[child].matrix;
                objects[child].parent = Some(parent);
                objects[child].local = local;
            }
        }
        let player = if native_mode && rules.player == 0 {
            0
        } else {
            entities[&rules.player]
        };
        let mut animation = None;
        let mut animators = animators::SceneAnimators::default();
        let mut contacts = None;
        let mut native_logic = None;
        let mut render_proxies = BTreeSet::new();
        let mut behaviors = None;
        let mut events = None;
        let mut event_bounds = BTreeMap::new();
        let mut player_runtime = players::PlayerRuntime::new(Default::default());
        let mut ui_components = None;
        let mut navigation = None;
        let mut constraint_components = None;
        let mut body_frames = BTreeMap::new();
        let mut created_bodies = BTreeSet::new();
        let mut extras = BTreeMap::new();
        let mut physics = None;
        let mut media = None;
        configure(&mut GameSetup {
            world: &mut world,
            entities: &entities,
            scene,
            animation: &mut animation,
            animators: &mut animators,
            contacts: &mut contacts,
            native_mode,
            native_logic: &mut native_logic,
            spawn_assets: &mut spawn_assets,
            render_proxies: &mut render_proxies,
            behaviors: &mut behaviors,
            events: &mut events,
            event_bounds: &mut event_bounds,
            players: &mut player_runtime,
            ui: &mut ui_components,
            navigation: &mut navigation,
            constraints: &mut constraint_components,
            pending_meshes: &mut pending_meshes,
            body_frames: &mut body_frames,
            created_bodies: &mut created_bodies,
            extras: &mut extras,
            physics: &mut physics,
            media: &mut media,
        })?;
        // Mesh colliders whose triangles were not given (rule checks without
        // assets) stay without a body.
        drop(pending_meshes);
        for (node, owner) in &extras {
            let (part, body) = (entities[node], entities[owner]);
            if world
                .components()
                .column::<Body3d>(BODY_COMPONENT)?
                .get(part)
                .is_some()
            {
                axiom_physics::parts::attach(&mut world, part, body)?;
            }
        }
        for object in &mut objects {
            object.extra_of = extras.get(&object.node).copied();
            if let Some(&(offset, rotation)) = body_frames.get(&object.node) {
                // Frames of bodies made during setup start unrotated.
                let q0 = world
                    .components()
                    .column::<Body3d>(BODY_COMPONENT)?
                    .get(object.entity)
                    .map_or(Quat::IDENTITY, Body3d::orientation);
                object.body_offset = q0.conjugate() * offset;
                object.body_rotation = q0.conjugate() * rotation;
            }
        }
        let self_driven: BTreeSet<u32> = physics
            .as_ref()
            .map(|runtime: &physics_runtime::PhysicsRuntime| runtime.controlled().collect())
            .unwrap_or_default();
        if behaviors.is_some() && native_logic.is_some() {
            return Err(Error(
                "script components and native gameplay hooks cannot be mixed".into(),
            ));
        }
        for object in &mut objects {
            object.render_proxy = render_proxies.contains(&object.node);
        }
        let mut session_definition = serde_json::json!({
            "scene": scene.document(),
            "rules": rules,
            "animation": animation.as_ref().map(RuntimePose::clip),
            "contacts": contacts.as_ref().map(ContactTracker::config),
        });
        if native_mode {
            session_definition["spawn_assets"] = serde_json::json!(spawn_assets);
            session_definition["native_logic"] = native_logic
                .map(|logic| serde_json::json!({"id":logic.id,"version":logic.version}))
                .unwrap_or(serde_json::Value::Null);
        }
        if !render_proxies.is_empty() {
            session_definition["render_proxies"] = serde_json::json!(render_proxies);
        }
        let body_entities = specs
            .keys()
            .chain(&created_bodies)
            .map(|node| entities[node])
            .collect();
        let checkpoint = world.checkpoint()?;
        let animated = vec![None; objects.len()];
        let objects_len = objects.len();
        let mut game = Self {
            world,
            objects,
            entities,
            player,
            native_mode,
            native_logic,
            spawn_assets,
            checkpoint,
            reset_epoch: 0,
            event_baseline: 0,
            session_definition,
            body_entities,
            pickup_count: pickups.len(),
            script,
            behaviors,
            animation,
            animators,
            animated,
            contacts,
            events,
            event_bounds,
            event_input_tick: None,
            event_sounds: Default::default(),
            event_particles: Default::default(),
            players: player_runtime,
            widgets: ui_components
                .as_ref()
                .map(ui_widgets::WidgetRuntime::new)
                .unwrap_or_default(),
            ui: ui_components,
            ui_layout: ui::UiLayout::default(),
            screen: [1280.0, 720.0],
            navigation,
            constraints: constraint_components,
            posed: vec![None; objects_len],
            physics,
            self_driven,
            media,
        };
        game.refresh_animated();
        Ok(game)
    }

    /// Copy the Animators' local matrices onto their objects.
    fn refresh_animated(&mut self) {
        if self.animators.is_empty() {
            return;
        }
        for (slot, object) in self.animated.iter_mut().zip(&self.objects) {
            *slot = self.animators.local(object.node);
        }
    }

    /// Playback state of the Animator on `node`.
    pub fn animator_status(&self, node: u32) -> Option<animators::AnimatorStatus> {
        self.animators.status(node)
    }

    /// Authored objects as (id, parent, name), for binding skinned meshes.
    pub fn hierarchy(&self) -> impl Iterator<Item = (u32, Option<u32>, &str)> {
        self.objects.iter().map(|object| {
            (
                object.node,
                object.parent.map(|parent| self.objects[parent].node),
                object.name.as_str(),
            )
        })
    }

    /// All authored and declared spawn assets, including currently removed objects.
    pub fn asset_paths(&self) -> impl Iterator<Item = &str> {
        self.objects
            .iter()
            .filter(move |_| !self.native_mode)
            .filter_map(|object| object.asset.as_deref())
            .chain(self.spawn_assets.iter().map(String::as_str))
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn entity_for_node(&self, node: u32) -> Option<u32> {
        self.entities.get(&node).copied()
    }

    /// Number of successful resets and session replacements of this game instance.
    pub fn reset_epoch(&self) -> u64 {
        self.reset_epoch
    }

    #[cfg(feature = "audio")]
    pub(crate) fn event_baseline(&self) -> usize {
        self.event_baseline
    }

    /// Current world-space position, including live physics and invisible
    /// scene nodes. Removed nodes return None.
    pub fn node_position(&self, node: u32) -> Option<[f32; 3]> {
        let entity = self.entity_for_node(node)?;
        self.world.get(entity).ok()?;
        if self.constraints.is_some() {
            let index = self.objects.iter().position(|object| object.node == node)?;
            return Some(self.world_matrices()[index].w_axis.truncate().to_array());
        }
        if let Some(matrix) = self
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.agent_matrix(node))
        {
            return Some(matrix.w_axis.truncate().to_array());
        }
        let bodies = self
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .ok()?;
        if let Some(body) = bodies.get(entity) {
            return Some(body.position);
        }
        if let Some(matrix) = self
            .behaviors
            .as_ref()
            .and_then(|scripts| scripts.matrix(node))
        {
            return Some(matrix.w_axis.truncate().to_array());
        }
        if let Some(matrix) = self
            .animation
            .as_ref()
            .and_then(|pose| pose.world_matrix(node))
        {
            return Some(matrix.w_axis.truncate().to_array());
        }
        self.objects
            .iter()
            .find(|object| object.node == node)
            .map(|object| object.matrix.w_axis.truncate().to_array())
    }

    pub fn contacts(&self) -> Option<&ContactTracker> {
        self.contacts.as_ref()
    }

    pub fn animation(&self) -> Option<&RuntimePose> {
        self.animation.as_ref()
    }

    pub fn has_behaviors(&self) -> bool {
        self.behaviors.is_some()
    }

    /// `print`/`debug` output of behavior scripts since the last call.
    pub fn drain_script_logs(&self) -> Vec<behaviors::ScriptLog> {
        self.behaviors
            .as_ref()
            .map(Behaviors::drain_logs)
            .unwrap_or_default()
    }

    /// `ctx.play_particles` / `stop_particles` / `emit_particles` requests
    /// of behavior scripts since the last call.
    pub fn drain_particle_requests(&self) -> Vec<behaviors::ParticleRequest> {
        let mut requests = self
            .behaviors
            .as_ref()
            .map(Behaviors::drain_particles)
            .unwrap_or_default();
        if let Ok(mut events) = self.event_particles.lock() {
            requests.append(&mut events);
        }
        requests
    }

    /// `ctx.play_sound` / `ctx.stop_sound` requests of behavior scripts
    /// since the last call.
    pub fn drain_sound_requests(&self) -> Vec<behaviors::SoundRequest> {
        let mut requests = self
            .behaviors
            .as_ref()
            .map(Behaviors::drain_sounds)
            .unwrap_or_default();
        if let Ok(mut events) = self.event_sounds.lock() {
            requests.append(&mut events);
        }
        requests
    }

    /// The pointer over the game view this frame (Event System input).
    pub fn set_pointer(&mut self, pointer: events::PointerInput) {
        if pointer.size.iter().all(|v| v.is_finite() && *v >= 1.0) {
            self.screen = pointer.size;
        }
        if let Some(events) = &mut self.events {
            events.set_pointer(pointer);
        }
    }

    /// The object under the pointer and the selected object, when the
    /// scene has an Event System.
    pub fn event_status(&self) -> Option<behaviors::EventStatus> {
        self.events.as_ref().map(|events| behaviors::EventStatus {
            hovered: events.hovered(),
            selected: events.selected(),
        })
    }

    pub fn behavior_status(&self) -> Option<String> {
        self.behaviors.as_ref()?.status()
    }

    pub fn native_mode(&self) -> bool {
        self.native_mode
    }

    pub fn player_entity(&self) -> Option<u32> {
        (self.player != 0).then_some(self.player)
    }

    /// The optional listener/player anchor. A playerless native scene uses
    /// the world origin for legacy callers and the default audio listener.
    pub fn player_position(&self) -> [f32; 3] {
        if self.player == 0 {
            return [0.0; 3];
        }
        self.world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .expect("initialized physics")
            .get(self.player)
            .expect("player body")
            .position
    }

    pub fn score(&self) -> usize {
        if let Some(script) = &self.script {
            return script.score();
        }
        self.objects
            .iter()
            .filter(|object| object.pickup && self.world.get(object.entity).is_err())
            .count()
    }

    pub fn target(&self) -> usize {
        self.script
            .as_ref()
            .map_or(self.pickup_count, Script::target)
    }

    pub fn events(&self) -> &[Event] {
        self.script.as_ref().map_or(&[], Script::events)
    }

    pub fn scripted(&self) -> bool {
        self.script.is_some()
    }

    pub fn won(&self) -> bool {
        if self.native_mode {
            return false;
        }
        self.script
            .as_ref()
            .map_or_else(|| self.score() == self.target(), Script::won)
    }

    pub fn reset(&mut self) -> Result<()> {
        let next_epoch = self
            .reset_epoch
            .checked_add(1)
            .ok_or_else(|| Error("game reset epoch exhausted".into()))?;
        if let Some(animation) = &mut self.animation {
            animation.reset()?;
        }
        self.animators.restart();
        self.refresh_animated();
        self.world.rollback(self.checkpoint)?;
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.reset();
        }
        if let Some(events) = &mut self.events {
            events.reset();
        }
        self.players.reset();
        if let Some(navigation) = &mut self.navigation {
            navigation.reset();
        }
        if let Some(physics) = &mut self.physics {
            physics.reset();
        }
        if let Some(media) = &mut self.media {
            media.reset();
        }
        if let Some(components) = &self.ui {
            self.widgets.reset(components);
        }
        self.posed.fill(None);
        self.reset_epoch = next_epoch;
        self.event_baseline = 0;
        if let Some(script) = &mut self.script {
            script.reset();
        }
        if let Some(contacts) = &mut self.contacts {
            contacts.clear();
        }
        Ok(())
    }

    /// One simulation tick. The desktop host samples input and schedules ticks.
    pub fn step(&mut self, input: Input) -> Result<()> {
        self.step_direction(input.direction())
    }

    /// Normalized analog X/Z input. Magnitudes below one retain their speed;
    /// diagonal inputs above unit length are clamped to unit length.
    pub fn step_axes(&mut self, axes: [f32; 2]) -> Result<()> {
        if axes.iter().any(|value| !(-1.0..=1.0).contains(value)) {
            return Err(Error("invalid movement axes".into()));
        }
        let direction = Vec2::from_array(axes);
        self.step_direction(if direction.length_squared() > 1.0 {
            direction.normalize()
        } else {
            direction
        })
    }

    /// Drive native gameplay with the current sampled action state. Legacy
    /// games still use their two movement actions, unchanged.
    pub fn step_sampled(&mut self, input: &axiom_input::InputState) -> Result<()> {
        if !self.native_mode {
            return self.step_axes([input.action("move_x")?.value, input.action("move_z")?.value]);
        }
        let logic = self.native_logic;
        if let Some(before) = logic.and_then(|logic| logic.before) {
            before(&mut NativeTick::new(
                &mut self.world,
                &self.entities,
                self.contacts.as_ref(),
                &self.spawn_assets,
                input,
            ))?;
        }
        let axis = |name| input.action(name).map_or(0.0, |action| action.value);
        let direction = if self.behaviors.is_some() {
            Vec2::new(axis("move_x"), axis("move_z"))
        } else {
            Vec2::ZERO
        };
        self.advance_world(direction, Some(input))?;
        if let Some(after) = logic.and_then(|logic| logic.after) {
            after(&mut NativeTick::new(
                &mut self.world,
                &self.entities,
                self.contacts.as_ref(),
                &self.spawn_assets,
                input,
            ))?;
        }
        Ok(())
    }

    fn step_direction(&mut self, direction: Vec2) -> Result<()> {
        if self.native_logic.is_some() {
            return Err(Error("native game logic requires sampled input".into()));
        }
        self.advance_world(direction, None)
    }

    fn advance_world(
        &mut self,
        direction: Vec2,
        input: Option<&axiom_input::InputState>,
    ) -> Result<()> {
        if self.won() {
            return Ok(());
        }
        if let Some(animation) = &mut self.animation {
            animation.advance(FIXED_DT as f32)?;
        }
        if !self.animators.is_empty() {
            self.animators.advance(FIXED_DT as f32);
            self.refresh_animated();
        }
        if !self.native_mode {
            let direction = direction * 5.0;
            let body = self
                .world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)?
                .get_mut(self.player)
                .ok_or_else(|| Error("missing player body".into()))?;
            body.velocity[0] = direction.x;
            body.velocity[2] = direction.y;
        }
        self.step_ui();
        let mut calls = self.step_media();
        calls.extend(self.step_events(input)?);
        if let Some(input) = input {
            calls.extend(self.step_players(input)?);
        }
        let status = self.event_status().unwrap_or_default();
        // Scripts on agents read where their agents are.
        if let (Some(navigation), Some(behaviors)) = (&self.navigation, &mut self.behaviors) {
            for object in &self.objects {
                if let Some(matrix) = navigation.agent_matrix(object.node) {
                    behaviors.sync_pose(object.node, matrix);
                }
            }
        }
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.step(
                &mut self.world,
                &self.objects,
                self.animation.as_ref(),
                direction,
                input,
                behaviors::ScriptEvents {
                    calls: &calls,
                    status,
                    players: Some(&self.players),
                    ui: self.ui.as_ref().map(|_| &self.ui_layout),
                    navigation: self.navigation.as_ref(),
                    physics: self.physics.as_ref(),
                    media: self.media.as_ref(),
                    widgets: self.ui.as_ref().map(|ui| (ui, &self.widgets)),
                },
            )?;
            if let Some(components) = &self.ui {
                for (node, text, value) in behaviors.take_widget_edits() {
                    if let Some(text) = text {
                        if components.texts.contains_key(&node) && self.widgets.texts.len() < 4096 {
                            self.widgets.texts.insert(node, text);
                        }
                    }
                    if let Some(value) = value {
                        self.widgets.set_value(components, node, &value);
                    }
                }
            }
            if let Some(media) = &mut self.media {
                for (node, request) in behaviors.take_media() {
                    media.apply(node, request);
                }
                for (node, edit) in behaviors.take_documents() {
                    media.edit_document(node, edit);
                }
            }
            for device in behaviors.take_joins() {
                self.players.request_join(device);
            }
            if let (Some(request), Some(events)) = (behaviors.take_select(), &mut self.events) {
                events.request_select(request);
            }
            let requests = behaviors.drain_animations();
            if !requests.is_empty() {
                for request in &requests {
                    self.animators.apply(request);
                }
                self.refresh_animated();
            }
        }
        self.step_navigation()?;
        self.carry_static_children()?;
        self.step_physics_before()?;
        self.world.step(1)?;
        self.step_physics_after()?;
        if let Some(script) = &mut self.script {
            script.step(&mut self.world, &self.entities, self.animation.as_ref())?;
        } else if !self.native_mode {
            let player = Vec3::from_array(self.player_position());
            for (index, object) in self.objects.iter().enumerate() {
                let matrix = self
                    .animation
                    .as_ref()
                    .and_then(|pose| pose.matrix_at(index))
                    .unwrap_or(object.matrix);
                if object.pickup
                    && self.world.get(object.entity).is_ok()
                    && player.distance_squared(matrix.w_axis.truncate()) <= 1.0
                {
                    self.world.despawn(object.entity)?;
                }
            }
        }
        if let Some(contacts) = &mut self.contacts {
            contacts.sample(&self.world)?;
        }
        Ok(())
    }

    /// Advance videos and timelines: Animation tracks pose their objects,
    /// Audio tracks queue sounds; returns signal and click calls.
    fn step_media(&mut self) -> Vec<behaviors::ScriptCall> {
        let Some(media) = &mut self.media else {
            return Vec::new();
        };
        media.step(FIXED_DT as f32);
        let mut posed = false;
        for (node, clip, time) in media.poses() {
            posed |= self.animators.drive(*node, clip, *time);
        }
        let sounds = media.take_sounds();
        if !sounds.is_empty() {
            if let Ok(mut queue) = self.event_sounds.lock() {
                queue.extend(sounds);
            }
        }
        let calls = media.take_calls();
        if posed {
            self.refresh_animated();
        }
        calls
    }

    /// Playback of the Video Player on `node`.
    pub fn video_playback(&self, node: u32) -> Option<media::Playback> {
        self.media.as_ref()?.video(node)
    }

    /// Playback of the Playable Director on `node`.
    pub fn director_playback(&self, node: u32) -> Option<media::Playback> {
        self.media.as_ref()?.director(node)
    }

    /// Script changes to the UI Document on `node`.
    pub fn ui_document(&self, node: u32) -> Option<&media::DocumentState> {
        self.media.as_ref()?.document(node)
    }

    /// A click on an element of the UI Document on `node` (the host lays
    /// documents out and hit-tests): calls `on_click(ctx, name)`.
    pub fn click_ui_document(&mut self, node: u32, element: &str, toggle: Option<bool>) {
        if let Some(media) = &mut self.media {
            media.click(node, element, toggle);
        }
    }

    /// A video or timeline request from the host or an agent.
    pub fn media_request(&mut self, node: u32, request: media::MediaRequest) {
        if let Some(media) = &mut self.media {
            media.apply(node, request);
        }
    }

    /// Objects hidden now (by Activation tracks), with their children.
    fn timeline_hidden(&self) -> BTreeSet<usize> {
        let Some(hidden) = self.media.as_ref().map(media::MediaRuntime::hidden) else {
            return BTreeSet::new();
        };
        if hidden.is_empty() {
            return BTreeSet::new();
        }
        (0..self.objects.len())
            .filter(|&index| {
                let mut current = Some(index);
                let mut steps = 0;
                while let Some(slot) = current {
                    if hidden.contains(&self.objects[slot].node) {
                        return true;
                    }
                    steps += 1;
                    if steps > 64 {
                        break;
                    }
                    current = self.objects[slot].parent;
                }
                false
            })
            .collect()
    }

    /// Script physics requests, Constant Forces, Wheel Colliders and
    /// Character Controllers, before the physics step.
    fn step_physics_before(&mut self) -> Result<()> {
        let Some(mut physics) = self.physics.take() else {
            return Ok(());
        };
        if let Some(behaviors) = &mut self.behaviors {
            for (node, request) in behaviors.take_physics() {
                physics.request(node, request);
            }
        }
        // Wheels ray-cast from their unposed (suspension top) matrices.
        let saved = std::mem::replace(&mut self.posed, vec![None; self.objects.len()]);
        let worlds = self.world_matrices();
        self.posed = saved;
        let index: BTreeMap<u32, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        let world_of = |node: u32| index.get(&node).map(|&slot| worlds[slot]);
        let objects = &self.objects;
        let entity_of = |node: u32| index.get(&node).map(|&slot| objects[slot].entity);
        let result = physics.before_step(&mut self.world, FIXED_DT as f32, &world_of, &entity_of);
        self.physics = Some(physics);
        result
    }

    /// Cloth and wheel poses, after the physics step.
    fn step_physics_after(&mut self) -> Result<()> {
        let Some(mut physics) = self.physics.take() else {
            return Ok(());
        };
        for (node, pose) in physics.wheel_poses() {
            if let Some(slot) = self.objects.iter().position(|object| object.node == node) {
                self.posed[slot] = Some(pose);
            }
        }
        let worlds = self.world_matrices();
        let index: BTreeMap<u32, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        let world_of = |node: u32| index.get(&node).map(|&slot| worlds[slot]);
        let time = self.world.tick() as f32 * FIXED_DT as f32;
        let result = physics.after_step(&self.world, FIXED_DT as f32, time, &world_of);
        self.physics = Some(physics);
        result
    }

    /// Joints, controllers, wheels, forces and cloth (None without them).
    pub fn physics(&self) -> Option<&physics_runtime::PhysicsRuntime> {
        self.physics.as_ref()
    }

    /// The deformed vertices of an object's Cloth (object space) and a
    /// stamp that changes with them.
    pub fn cloth_vertices(&self, node: u32) -> Option<(&[cloth::Vertex], u64)> {
        let cloth = self.physics.as_ref()?.cloth(node)?;
        Some((cloth.vertices(), cloth.stamp))
    }

    /// Apply scripts' destinations, then move the agents; bodies of agents
    /// follow them.
    fn step_navigation(&mut self) -> Result<()> {
        let Some(mut navigation) = self.navigation.take() else {
            return Ok(());
        };
        let worlds = self.world_matrices();
        let index: BTreeMap<u32, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        let world_of = |node: u32| index.get(&node).map(|&slot| worlds[slot]);
        if let Some(behaviors) = &mut self.behaviors {
            for (node, request) in behaviors.take_destinations() {
                let point = match request {
                    behaviors::Destination::Point(point) => Some(point),
                    behaviors::Destination::Object(target) => match world_of(target) {
                        Some(matrix) => Some(matrix.w_axis.truncate()),
                        None => continue,
                    },
                    behaviors::Destination::Stop => None,
                };
                navigation.set_destination(node, point);
            }
        }
        let alive = |node: u32| {
            index
                .get(&node)
                .is_some_and(|&slot| self.world.get(self.objects[slot].entity).is_ok())
        };
        navigation.step(FIXED_DT as f32, &world_of, &alive);
        let column = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        for object in &self.objects {
            if let (Some(matrix), Some(body)) = (
                navigation.agent_matrix(object.node),
                column.get_mut(object.entity),
            ) {
                body.position = matrix.w_axis.truncate().to_array();
                body.velocity = [0.0; 3];
            }
        }
        self.navigation = Some(navigation);
        Ok(())
    }

    /// The baked floors and agents (None without navigation components).
    pub fn navigation(&self) -> Option<&navigation::NavRuntime> {
        self.navigation.as_ref()
    }

    /// Lay out the canvases for the current screen size.
    fn step_ui(&mut self) {
        let Some(components) = &self.ui else {
            return;
        };
        let nodes: Vec<ui::UiNode> = self
            .objects
            .iter()
            .filter(|object| object.extra_of.is_none())
            .map(|object| ui::UiNode {
                node: object.node,
                parent: object.parent.map(|parent| self.objects[parent].node),
                alive: self.world.get(object.entity).is_ok(),
            })
            .collect();
        // Scroll Rects spring back and coast on the last layout.
        self.widgets
            .tick(components, &self.ui_layout, FIXED_DT as f32);
        self.ui_layout = self.widgets.layout(components, nodes, self.screen);
    }

    /// The UI controls' values and states.
    pub fn widgets(&self) -> &ui_widgets::WidgetRuntime {
        &self.widgets
    }

    /// The scene's UI components (settings), if it has any.
    pub fn ui_components(&self) -> Option<&ui::UiComponents> {
        self.ui.as_ref()
    }

    /// Text typed into the focused Input Field (characters, then
    /// `backspaces` deletions, then Enter when `submit`).
    pub fn type_text(&mut self, text: &str, backspaces: u32, submit: bool) {
        if let Some(components) = &self.ui {
            self.widgets.type_text(components, text, backspaces, submit);
        }
    }

    /// Whether an Input Field is being typed into (hosts then send keys
    /// there instead of to the game's input).
    pub fn typing(&self) -> bool {
        self.widgets.focused.is_some()
    }

    /// The UI layout of the last step (empty without canvases).
    pub fn ui_layout(&self) -> &ui::UiLayout {
        &self.ui_layout
    }

    /// One step of the players: sample devices, join and leave, and the
    /// script calls for action messages and join/leave notifications.
    fn step_players(
        &mut self,
        input: &axiom_input::InputState,
    ) -> Result<Vec<behaviors::ScriptCall>> {
        if self.players.components().is_empty() {
            return Ok(Vec::new());
        }
        let index: BTreeMap<u32, usize> = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (object.node, index))
            .collect();
        let objects = &self.objects;
        let children = |node: u32| {
            let Some(&root) = index.get(&node) else {
                return Vec::new();
            };
            objects
                .iter()
                .filter(|object| {
                    let mut current = object.parent;
                    let mut steps = 0;
                    while let Some(parent) = current {
                        if parent == root {
                            return true;
                        }
                        steps += 1;
                        if steps > 64 {
                            break;
                        }
                        current = objects[parent].parent;
                    }
                    false
                })
                .map(|object| object.node)
                .collect()
        };
        let messages = self.players.step(input.map(), input, children)?;
        Ok(messages
            .into_iter()
            .map(|message| match message {
                players::PlayerMessage::Action {
                    node,
                    function,
                    value,
                } => behaviors::ScriptCall {
                    node,
                    function,
                    argument: behaviors::CallArgument::Value(value),
                },
                players::PlayerMessage::Joined { manager, player } => behaviors::ScriptCall {
                    node: manager,
                    function: "on_player_joined".into(),
                    argument: behaviors::CallArgument::Player(player),
                },
                players::PlayerMessage::Left { manager, player } => behaviors::ScriptCall {
                    node: manager,
                    function: "on_player_left".into(),
                    argument: behaviors::CallArgument::Player(player),
                },
            })
            .collect())
    }

    /// Controls of one input device (0 keyboard and mouse, 1–4 gamepads);
    /// returns the merged values for the shared input state.
    pub fn set_device_controls(
        &mut self,
        device: usize,
        updates: &[axiom_input::ControlValue],
        map: &axiom_input::ActionMap,
    ) -> Result<Vec<axiom_input::ControlValue>> {
        self.players.set_device_controls(device, updates, map)
    }

    /// A gamepad (device 1–4) was connected or disconnected.
    pub fn set_device_connected(&mut self, device: usize, connected: bool) {
        self.players.set_connected(device, connected);
    }

    /// The players: object, number and device.
    pub fn players(&self) -> &[players::PlayerView] {
        self.players.players()
    }

    /// One step of the Event System: raycast, dispatch Event Trigger
    /// actions and return the script calls (hooks and trigger functions).
    fn step_events(
        &mut self,
        input: Option<&axiom_input::InputState>,
    ) -> Result<Vec<behaviors::ScriptCall>> {
        use events::{EventObject, TriggerAction};
        let Some(mut runtime) = self.events.take() else {
            return Ok(Vec::new());
        };
        let worlds = self.world_matrices();
        let index: BTreeMap<usize, u32> = self
            .objects
            .iter()
            .enumerate()
            .map(|(index, object)| (index, object.node))
            .collect();
        let objects: Vec<EventObject> = self
            .objects
            .iter()
            .zip(&worlds)
            .map(|(object, matrix)| EventObject {
                node: object.node,
                parent: object.parent.and_then(|parent| index.get(&parent).copied()),
                matrix: *matrix,
                bounds: object
                    .asset
                    .as_ref()
                    .and_then(|path| self.event_bounds.get(path).copied()),
                alive: self.world.get(object.entity).is_ok(),
            })
            .collect();
        let node_of: BTreeMap<u32, u32> = self
            .objects
            .iter()
            .map(|object| (object.entity, object.extra_of.unwrap_or(object.node)))
            .collect();
        let world = &self.world;
        let raycast = |origin: Vec3, direction: Vec3, distance: f32, layers: u32| {
            let hit = axiom_physics::queries::raycast(
                world,
                axiom_physics::queries::Ray {
                    origin: origin.to_array(),
                    direction: direction.to_array(),
                    distance,
                    filter: axiom_physics::queries::Filter {
                        layers,
                        ..Default::default()
                    },
                },
            )
            .ok()
            .flatten()?;
            Some((*node_of.get(&hit.id)?, hit.distance as f32))
        };
        let behaviors = self.behaviors.as_ref();
        let triggers = runtime.components().triggers.clone();
        let ui_components = self.ui.as_ref();
        let handles = |node: u32, kind: events::EventKind| {
            behaviors.is_some_and(|behaviors| behaviors.has_handler(node, kind.hook()))
                || ui_components
                    .is_some_and(|ui| ui_widgets::WidgetRuntime::handles(ui, node, kind))
                || triggers
                    .get(&node)
                    .is_some_and(|trigger| trigger.handles(kind))
        };
        // Canvases with a Graphic Raycaster: the topmost UI object under the
        // pointer that (or whose parent) handles pointer events.
        if let Some(components) = &self.ui {
            let canvases: BTreeSet<u32> = runtime
                .components()
                .graphic_raycasters
                .keys()
                .copied()
                .filter(|id| components.canvases.contains_key(id))
                .collect();
            let pointer = *runtime.pointer();
            let parents: BTreeMap<u32, Option<u32>> = self
                .objects
                .iter()
                .map(|object| {
                    (
                        object.node,
                        object.parent.map(|parent| self.objects[parent].node),
                    )
                })
                .collect();
            let pointer_kinds = [
                events::EventKind::PointerEnter,
                events::EventKind::PointerDown,
                events::EventKind::PointerClick,
                events::EventKind::BeginDrag,
                events::EventKind::Drop,
                events::EventKind::Scroll,
            ];
            let candidate = |node: u32| {
                let mut current = Some(node);
                let mut steps = 0;
                while let Some(id) = current {
                    if pointer_kinds.iter().any(|&kind| handles(id, kind)) {
                        return true;
                    }
                    steps += 1;
                    if steps > 64 {
                        break;
                    }
                    current = parents.get(&id).copied().flatten();
                }
                false
            };
            let mut hit = None;
            if pointer.inside && !canvases.is_empty() {
                hit = self
                    .ui_layout
                    .hit_screen(
                        pointer.position,
                        |canvas| canvases.contains(&canvas),
                        candidate,
                    )
                    .map(|node| (node, 0.0));
                if hit.is_none() {
                    if let Some((origin, direction)) = runtime.pointer_ray() {
                        for &canvas in &canvases {
                            let Some(world) = self
                                .objects
                                .iter()
                                .position(|object| object.node == canvas)
                                .map(|index| worlds[index])
                            else {
                                continue;
                            };
                            if let Some(found) = self
                                .ui_layout
                                .hit_world(canvas, world, origin, direction, candidate)
                            {
                                if hit.is_none_or(|(_, distance)| found.1 < distance) {
                                    hit = Some(found);
                                }
                            }
                        }
                    }
                }
            }
            runtime.set_ui_hit(hit, canvases);
        }
        // Presses count once per sampled input, however many steps run.
        let fresh = input.is_some_and(|input| self.event_input_tick != Some(input.tick()));
        self.event_input_tick = input.map(|input| input.tick());
        let actions = |name: &str| {
            let value = input?.action(name).ok()?;
            Some((value.value, value.pressed && fresh))
        };
        // An open dropdown's list takes the next press.
        let pointer = *runtime.pointer();
        let mut swallowed = false;
        if let Some(components) = &self.ui {
            if pointer.pressed[0] && self.widgets.open_dropdown.is_some() {
                swallowed =
                    self.widgets
                        .dropdown_click(components, &self.ui_layout, pointer.position);
            }
        }
        let dispatches = runtime.step(FIXED_DT as f32, &objects, raycast, handles, actions);
        let mut calls = Vec::new();
        if let Some(components) = &self.ui {
            for dispatch in &dispatches {
                let press = matches!(
                    dispatch.data.kind,
                    events::EventKind::PointerDown | events::EventKind::PointerClick
                );
                if swallowed && press {
                    continue;
                }
                self.widgets
                    .event(components, &self.ui_layout, dispatch.node, &dispatch.data);
            }
            // A press away from a focused field ends its editing.
            if pointer.pressed[0]
                && self.widgets.focused.is_some()
                && !dispatches.iter().any(|dispatch| {
                    Some(dispatch.node) == self.widgets.focused
                        && dispatch.data.kind == events::EventKind::PointerDown
                })
            {
                self.widgets.end_edit(components);
            }
            for call in self.widgets.take_calls() {
                calls.push(behaviors::ScriptCall {
                    node: call.node,
                    function: call.function,
                    argument: match call.value {
                        ui_widgets::WidgetValue::None => behaviors::CallArgument::Id(call.node),
                        ui_widgets::WidgetValue::Flag(on) => behaviors::CallArgument::Flag(on),
                        ui_widgets::WidgetValue::Number(value) => {
                            behaviors::CallArgument::Value(value)
                        }
                        ui_widgets::WidgetValue::Text(text) => behaviors::CallArgument::Text(text),
                    },
                });
            }
        }
        let mut animated = false;
        for dispatch in &dispatches {
            let kind = dispatch.data.kind;
            if behaviors.is_some_and(|behaviors| behaviors.has_handler(dispatch.node, kind.hook()))
            {
                calls.push(behaviors::ScriptCall {
                    node: dispatch.node,
                    function: kind.hook().into(),
                    argument: behaviors::CallArgument::Event(dispatch.data),
                });
            }
            let Some(trigger) = triggers.get(&dispatch.node) else {
                continue;
            };
            for entry in trigger.entries.iter().filter(|entry| entry.event == kind) {
                let target = entry.target.unwrap_or(dispatch.node);
                match entry.action {
                    TriggerAction::Call => calls.push(behaviors::ScriptCall {
                        node: target,
                        function: entry.argument.clone(),
                        argument: behaviors::CallArgument::Event(dispatch.data),
                    }),
                    TriggerAction::PlaySound | TriggerAction::StopSound => {
                        if let Ok(mut sounds) = self.event_sounds.lock() {
                            if sounds.len() < 256 {
                                sounds.push(behaviors::SoundRequest {
                                    node: target,
                                    play: entry.action == TriggerAction::PlaySound,
                                });
                            }
                        }
                    }
                    TriggerAction::PlayParticles | TriggerAction::StopParticles => {
                        if let Ok(mut particles) = self.event_particles.lock() {
                            if particles.len() < 256 {
                                particles.push(behaviors::ParticleRequest {
                                    node: target,
                                    action: if entry.action == TriggerAction::PlayParticles {
                                        behaviors::ParticleAction::Play
                                    } else {
                                        behaviors::ParticleAction::Stop
                                    },
                                });
                            }
                        }
                    }
                    TriggerAction::PlayAnimation => {
                        self.animators.apply(&animators::AnimationRequest {
                            node: target,
                            action: animators::AnimationAction::Play(entry.argument.clone()),
                        });
                        animated = true;
                    }
                    TriggerAction::Destroy => {
                        if let Some(&entity) = self.entities.get(&target) {
                            if self.world.get(entity).is_ok() {
                                self.world.despawn(entity)?;
                                despawn_extras(&mut self.world, &self.objects, target)?;
                            }
                        }
                    }
                    TriggerAction::Select => runtime.request_select(Some(target)),
                }
            }
        }
        self.events = Some(runtime);
        if animated {
            self.refresh_animated();
        }
        Ok(calls)
    }

    /// The world matrix of an object driven this frame by a script,
    /// animation or physics body; `None` when it only follows its parent.
    fn driven_matrix(&self, index: usize, body: Option<&Body3d>) -> Option<Mat4> {
        let object = &self.objects[index];
        // A NavMesh Agent places its object.
        if let Some(matrix) = self
            .navigation
            .as_ref()
            .and_then(|navigation| navigation.agent_matrix(object.node))
        {
            return Some(matrix);
        }
        let base = self
            .behaviors
            .as_ref()
            .and_then(|scripts| scripts.matrix(object.node))
            .or_else(|| {
                self.animation
                    .as_ref()
                    .filter(|pose| pose.affects(object.node))
                    .and_then(|pose| pose.matrix_at(index))
            });
        // A static body under a parent is carried by it (see
        // carry_static_children), so it follows the parent's pose.
        let Some(body) = body.filter(|body| {
            !(body.inverse_mass == 0.0
                && object.parent.is_some()
                && !self.self_driven.contains(&object.entity))
        }) else {
            return base;
        };
        let mut matrix = base.unwrap_or(object.matrix);
        let q = body.orientation();
        let position = Vec3::from_array(body.position) - q * object.body_offset;
        if body.angular.is_some() {
            let scale = Vec3::new(
                matrix.x_axis.truncate().length(),
                matrix.y_axis.truncate().length(),
                matrix.z_axis.truncate().length(),
            );
            matrix = Mat4::from_scale_rotation_translation(
                scale,
                (q * object.body_rotation).normalize(),
                position,
            );
        } else {
            matrix.w_axis = position.extend(1.0);
        }
        Some(matrix)
    }

    /// Current world matrices of all authored objects. Driven objects use
    /// their simulated pose; the others keep their authored offset from the
    /// parent, so children move with a moving parent.
    fn world_matrices(&self) -> Vec<Mat4> {
        let bodies = self
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .expect("initialized physics");
        let mut worlds: Vec<Option<Mat4>> = vec![None; self.objects.len()];
        for start in 0..self.objects.len() {
            let mut chain = Vec::new();
            let mut current = Some(start);
            while let Some(index) = current {
                if worlds[index].is_some() || chain.len() > self.objects.len() {
                    break;
                }
                chain.push(index);
                current = self.objects[index].parent;
            }
            for &index in chain.iter().rev() {
                let object = &self.objects[index];
                let matrix = self
                    .driven_matrix(index, bodies.get(object.entity))
                    .unwrap_or_else(|| {
                        let local = self.animated[index].unwrap_or(object.local);
                        let local = match self.posed[index] {
                            Some(pose) => local * pose,
                            None => local,
                        };
                        match object.parent.and_then(|parent| worlds[parent]) {
                            Some(parent) => parent * local,
                            None => match self.posed[index] {
                                Some(pose) => object.matrix * pose,
                                None => object.matrix,
                            },
                        }
                    });
                worlds[index] = Some(matrix);
            }
        }
        let mut worlds: Vec<Mat4> = worlds
            .into_iter()
            .zip(&self.objects)
            .map(|(world, object)| world.unwrap_or(object.matrix))
            .collect();
        if let Some(components) = &self.constraints {
            let ids: Vec<u32> = self.objects.iter().map(|object| object.node).collect();
            let parents: Vec<Option<usize>> =
                self.objects.iter().map(|object| object.parent).collect();
            let locals = |at: usize| self.animated[at].unwrap_or(self.objects[at].local);
            let follows = |at: usize| {
                self.driven_matrix(at, bodies.get(self.objects[at].entity))
                    .is_none()
            };
            constraints::apply(components, &ids, &parents, &locals, &follows, &mut worlds);
        }
        worlds
    }

    /// Static bodies under a moving parent are carried with it (like a
    /// kinematic child collider); dynamic bodies simulate on their own.
    fn carry_static_children(&mut self) -> Result<()> {
        if self.objects.iter().all(|object| object.parent.is_none()) {
            return Ok(());
        }
        let worlds = self.world_matrices();
        let bodies = self.world.components().column::<Body3d>(BODY_COMPONENT)?;
        let moving = |entity: u32| {
            bodies
                .get(entity)
                .is_some_and(|body| body.inverse_mass > 0.0)
        };
        let targets: Vec<(u32, Vec3)> = self
            .objects
            .iter()
            .filter(|object| !self.self_driven.contains(&object.entity))
            .filter_map(|object| {
                let parent = object.parent?;
                // Parts of a Rigidbody move with it inside the step.
                if object.extra_of.is_some() && moving(self.objects[parent].entity) {
                    return None;
                }
                let position =
                    (worlds[parent] * object.local).w_axis.truncate() + object.body_offset;
                Some((object.entity, position))
            })
            .collect();
        let bodies = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        for (entity, position) in targets {
            if let Some(body) = bodies.get_mut(entity) {
                if body.inverse_mass == 0.0 {
                    body.position = position.to_array();
                }
            }
        }
        Ok(())
    }

    /// The current world matrix of an authored node (cameras follow their
    /// parents through this).
    /// World matrices of the listed authored nodes, computed once (unknown
    /// nodes are left out).
    pub fn node_worlds(&self, nodes: impl IntoIterator<Item = u32>) -> Vec<(u32, Mat4)> {
        let worlds = self.world_matrices();
        nodes
            .into_iter()
            .filter_map(|node| {
                let index = self.objects.iter().position(|object| object.node == node)?;
                Some((node, *worlds.get(index)?))
            })
            .collect()
    }

    pub fn node_world(&self, node: u32) -> Option<Mat4> {
        let index = self.objects.iter().position(|object| object.node == node)?;
        self.world_matrices().get(index).copied()
    }

    /// Put `camera` where camera object `node` is now: it follows its
    /// object and the object's parents. Unchanged when the object is gone.
    #[cfg(feature = "render")]
    pub fn follow_camera(&self, node: u32, camera: &mut axiom_render::scene3d::Camera3d) {
        let Some(matrix) = self.node_world(node) else {
            return;
        };
        let eye = matrix.w_axis.truncate();
        let direction = -matrix.z_axis.truncate().normalize_or_zero();
        let followed = axiom_render::scene3d::Camera3d {
            eye: eye.to_array(),
            target: (eye + direction).to_array(),
            ..*camera
        };
        if direction != Vec3::ZERO && followed.view_projection(1.0).is_ok() {
            *camera = followed;
        }
    }

    /// Move an authored object while the game runs, like editing its
    /// Transform in Unity's Play mode: `local` is its new transform relative
    /// to its parent (the scene's local transform). A script's pose and a
    /// physics body follow (the body keeps its velocity); children follow
    /// their parent. Animation, NavMesh Agents and constraints that drive
    /// the object still override it, as in Unity.
    pub fn place_node(&mut self, node: u32, local: Mat4) -> Result<()> {
        if !local.is_finite() || local.w_axis.truncate().abs().max_element() > 100_000.0 {
            return Err(Error(
                "object transform must be finite and within the world".into(),
            ));
        }
        let index = self
            .objects
            .iter()
            .position(|object| object.node == node)
            .ok_or_else(|| Error(format!("object {node} is not in the game")))?;
        let worlds = self.world_matrices();
        let object = &mut self.objects[index];
        let world = match object.parent {
            Some(parent) => {
                object.local = local;
                worlds[parent] * local
            }
            None => local,
        };
        object.matrix = world;
        let (entity, offset, rotation) = (object.entity, object.body_offset, object.body_rotation);
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.sync_pose(node, world);
        }
        let column = self
            .world
            .components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?;
        if let Some(body) = column.get_mut(entity) {
            let (_, turn, position) = world.to_scale_rotation_translation();
            if let Some(angular) = &mut body.angular {
                angular.orientation = (turn * rotation.inverse()).normalize().to_array();
            }
            let q = body.orientation();
            body.position = (position + q * offset).to_array();
        }
        Ok(())
    }

    /// Resolve render transforms from live physics rather than rewriting the scene file.
    pub fn render_objects(&self) -> impl Iterator<Item = RenderObject<'_>> {
        let bodies = self
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .expect("initialized physics");
        let worlds = self.world_matrices();
        let hidden = self.timeline_hidden();
        let authored = self.objects.iter().zip(worlds).enumerate().filter_map(
            move |(index, (object, matrix))| {
                if self.world.get(object.entity).is_err()
                    || hidden.contains(&index)
                    || object.extra_of.is_some()
                {
                    return None;
                }
                let body = bodies.get(object.entity);
                if body.is_none()
                    && object.asset.is_none()
                    && !object.pickup
                    && !object.render_proxy
                {
                    return None;
                }
                // A collider-only node renders as its collider box.
                let matrix = match body {
                    Some(body)
                        if object.asset.is_none()
                            && matches!(body.shape, ColliderShape::Box | ColliderShape::Sphere) =>
                    {
                        Mat4::from_scale_rotation_translation(
                            Vec3::from_array(body.half_extents) * 2.0,
                            body.orientation(),
                            Vec3::from_array(body.position),
                        )
                    }
                    _ => matrix,
                };
                let tint = if self.native_mode {
                    [1.0; 4]
                } else if object.entity == self.player {
                    [0.08, 0.65, 0.9, 1.0]
                } else if object.pickup {
                    [1.0, 0.82, 0.18, 1.0]
                } else if body.is_some_and(|body| body.inverse_mass == 0.0) {
                    [0.15, 0.2, 0.28, 1.0]
                } else {
                    [1.0; 4]
                };
                Some(RenderObject {
                    node: object.node,
                    entity: object.entity,
                    asset: object.asset.as_deref(),
                    matrix,
                    tint,
                })
            },
        );
        let spawned = self
            .world
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)
            .ok()
            .into_iter()
            .flat_map(|column| column.iter())
            .filter_map(move |(entity, visual)| {
                let mut matrix = visual.transform.matrix().ok()?;
                if let Some(body) = bodies.get(entity) {
                    if visual.asset.is_none() {
                        matrix = Mat4::from_scale_rotation_translation(
                            Vec3::from_array(body.half_extents) * 2.0,
                            body.orientation(),
                            Vec3::from_array(body.position),
                        );
                    } else if body.angular.is_some() {
                        matrix = Mat4::from_scale_rotation_translation(
                            Vec3::from_array(visual.transform.scale),
                            body.orientation(),
                            Vec3::from_array(body.position),
                        );
                    } else {
                        let [x, y, z] = body.position;
                        matrix.w_axis = Vec4::new(x, y, z, 1.0);
                    }
                }
                Some(RenderObject {
                    node: 0,
                    entity,
                    asset: visual.asset.as_deref(),
                    matrix,
                    tint: visual.tint,
                })
            });
        authored.chain(spawned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Transform};

    fn fixture() -> (Scene, Rules) {
        let node = |id, translation| Node {
            id,
            name: format!("Node {id}"),
            parent: None,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, [0.0, 0.5, 0.0]),
                node(2, [0.0, -0.5, 0.0]),
                node(3, [2.0, 0.5, 0.0]),
            ],
        })
        .unwrap();
        let rules = Rules {
            version: 1,
            player: 1,
            bodies: vec![
                BodySpec {
                    collider: Default::default(),
                    physics: Default::default(),
                    node: 1,
                    half_extents: [0.5; 3],
                    shape: ColliderShape::Box,
                    collision: CollisionFilter::default(),
                    dynamic: true,
                },
                BodySpec {
                    collider: Default::default(),
                    physics: Default::default(),
                    node: 2,
                    half_extents: [8.0, 0.5, 8.0],
                    shape: ColliderShape::Box,
                    collision: CollisionFilter::default(),
                    dynamic: false,
                },
            ],
            pickups: vec![3],
            script: None,
        };
        (scene, rules)
    }

    #[test]
    fn movement_pickup_win_and_reset() {
        let (scene, rules) = fixture();
        let mut game = Game::new(&scene, &rules).unwrap();
        let initial = game.player_position();
        for _ in 0..60 {
            game.step(Input {
                right: true,
                ..Input::default()
            })
            .unwrap();
        }
        assert!(game.won());
        assert_eq!(game.score(), 1);
        assert!(game.player_position()[0] >= 1.0);
        assert!(game.render_objects().all(|object| object.node != 3));
        assert_eq!(scene.document().nodes.len(), 3);
        game.reset().unwrap();
        assert_eq!(game.player_position(), initial);
        assert_eq!(game.world().tick(), 0);
        assert_eq!(game.score(), 0);
        assert!(game.render_objects().any(|object| object.node == 3));
    }

    #[test]
    fn analog_movement_preserves_magnitude_and_rejects_bad_input() {
        let (scene, rules) = fixture();
        let mut full = Game::new(&scene, &rules).unwrap();
        let mut half = Game::new(&scene, &rules).unwrap();
        full.step(Input {
            right: true,
            ..Default::default()
        })
        .unwrap();
        half.step_axes([0.5, 0.0]).unwrap();
        assert!((half.player_position()[0] * 2.0 - full.player_position()[0]).abs() < 1e-6);
        let tick = half.world().tick();
        let position = half.player_position();
        assert!(half.step_axes([f32::NAN, 0.0]).is_err());
        assert!(half.step_axes([2.0, 0.0]).is_err());
        assert_eq!(half.world().tick(), tick);
        assert_eq!(half.player_position(), position);
    }

    #[test]
    fn invalid_role_bindings_are_rejected() {
        let (scene, mut rules) = fixture();
        rules.pickups.push(1);
        assert!(Game::new(&scene, &rules).is_err());
        rules.pickups = vec![3, 3];
        assert!(Game::new(&scene, &rules).is_err());
        rules.pickups = vec![3];
        rules.player = 2;
        assert!(Game::new(&scene, &rules).is_err());
    }

    #[test]
    fn children_follow_a_falling_parent_and_parents_may_have_colliders() {
        let node = |id, parent, translation| Node {
            id,
            name: format!("Node {id}"),
            parent,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: Some("cube.obj".into()),
        };
        // 1 falls with a collider and carries 2 (mesh only) and 3 (static
        // collider); 4 is the floor.
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, [0.0, 3.0, 0.0]),
                node(2, Some(1), [1.0, 0.0, 0.0]),
                node(3, Some(1), [-1.0, 0.0, 0.0]),
                node(4, None, [0.0, -0.5, 0.0]),
            ],
        })
        .unwrap();
        let body = |node, half_extents, dynamic| BodySpec {
            collider: Default::default(),
            physics: Default::default(),
            node,
            half_extents,
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic,
        };
        let rules = Rules::physics_only(vec![
            body(1, [0.5; 3], true),
            body(3, [0.25; 3], false),
            body(4, [8.0, 0.5, 8.0], false),
        ]);
        let mut game = Game::new(&scene, &rules).unwrap();
        for _ in 0..20 {
            game.step_axes([0.0, 0.0]).unwrap();
        }
        let parent = game.node_world(1).unwrap().w_axis.truncate();
        assert!(parent.y < 2.9, "the parent falls: {parent}");
        for (child, offset) in [(2, 1.0), (3, -1.0)] {
            let world = game.node_world(child).unwrap().w_axis.truncate();
            assert!((world - parent - Vec3::new(offset, 0.0, 0.0)).length() < 1e-3);
        }
        let rendered: Vec<_> = game.render_objects().map(|object| object.node).collect();
        assert_eq!(rendered, [1, 2, 3, 4]);
    }

    #[test]
    fn diagonal_input_is_normalized_and_opposites_cancel() {
        let direction = Input {
            forward: true,
            right: true,
            ..Input::default()
        }
        .direction();
        assert!((direction.length() - 1.0).abs() < 1e-6);
        assert_eq!(
            Input {
                left: true,
                right: true,
                ..Input::default()
            }
            .direction(),
            Vec2::ZERO
        );
    }

    #[test]
    fn bundled_game_instantiates() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/collect.json")).unwrap();
        let rules: Rules =
            serde_json::from_str(include_str!("../../../testdata/games/collect.json")).unwrap();
        let game = Game::new(&scene, &rules).unwrap();
        assert_eq!(game.target(), 8);
        assert!(game.render_objects().count() > 8);
    }

    #[test]
    fn rigidbody_settings_and_trigger_scripts() {
        let node = |id: u32, translation: [f32; 3]| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, [0.0, 6.0, 0.0]),
                node(2, [0.0, 3.0, 0.0]),
                node(3, [4.0, 6.0, 0.0]),
            ],
        })
        .unwrap();
        let spec = |node, dynamic, physics| BodySpec {
            collider: Default::default(),
            physics,
            node,
            half_extents: [0.5; 3],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic,
        };
        let zone = BodyPhysics {
            trigger: true,
            ..BodyPhysics::default()
        };
        let floating = BodyPhysics {
            gravity_scale: 0.0,
            ..BodyPhysics::default()
        };
        let rules = Rules::physics_only(vec![
            spec(1, true, BodyPhysics::default()),
            spec(2, false, zone),
            spec(3, true, floating),
        ]);
        let script = ScriptSource {
            node: 2,
            path: "Scripts/zone.rhai".into(),
            source: "fn on_enter(ctx, other) { ctx.state.entered = other; ctx } \
                     fn on_exit(ctx, other) { ctx.state.exited = other; ctx } \
                     fn update(ctx) { if ctx.touching.len() > 0 { ctx.state.seen = true; } ctx }"
                .into(),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        for _ in 0..120 {
            game.step(Input::default()).unwrap();
        }
        let position = |game: &Game, node: u32| {
            let object = game.objects.iter().find(|o| o.node == node).unwrap();
            game.world
                .components()
                .column::<Body3d>(BODY_COMPONENT)
                .unwrap()
                .get(object.entity)
                .unwrap()
                .position
        };
        // The box fell through the trigger zone; the floating one stayed.
        assert!(position(&game, 1)[1] < 2.0, "{:?}", position(&game, 1));
        assert_eq!(position(&game, 3)[1], 6.0);
        let state = game.behaviors.as_ref().unwrap().instances[0].state.clone();
        let int = |key: &str| state.get(key).and_then(|v| v.as_int().ok());
        assert_eq!(int("entered"), Some(1));
        assert_eq!(int("exited"), Some(1));
        assert!(state.contains_key("seen"));
        let weightless = BodyPhysics {
            mass: 0.0,
            ..BodyPhysics::default()
        };
        assert!(weightless.validate().is_err());
    }

    #[test]
    fn clicks_through_a_physics_raycaster_reach_hooks_and_triggers() {
        use events::{EventComponentKind, PointerInput};
        let node = |id: u32, translation: [f32; 3]| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, [0.0, 0.0, 10.0]),
                node(2, [0.0, 0.0, 0.0]),
                node(3, [0.0, 0.0, 0.0]),
            ],
        })
        .unwrap();
        let rules = Rules::physics_only(vec![BodySpec {
            collider: Default::default(),
            physics: BodyPhysics::default(),
            node: 2,
            half_extents: [0.5; 3],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
        }]);
        let script = ScriptSource {
            node: 2,
            path: "Scripts/button.rhai".into(),
            source: "fn on_pointer_click(ctx, event) { \
                       ctx.state.clicks = if \"clicks\" in ctx.state { ctx.state.clicks + 1 } else { 1 }; \
                       ctx.state.button = event.button; ctx } \
                     fn lit(ctx, event) { ctx.state.lit = event.kind; ctx } \
                     fn update(ctx) { ctx.state.hovered = ctx.hovered; ctx }"
                .into(), ..Default::default() };
        let mut components = events::EventComponents::default();
        components
            .set(3, EventComponentKind::EventSystem, Some(None))
            .unwrap();
        components
            .set(3, EventComponentKind::InputModule, Some(None))
            .unwrap();
        components
            .set(1, EventComponentKind::PhysicsRaycaster, Some(None))
            .unwrap();
        components
            .set(
                2,
                EventComponentKind::Trigger,
                Some(Some(serde_json::json!({"entries": [
                    {"event": "pointer_enter", "action": "call", "argument": "lit"},
                    {"event": "pointer_click", "action": "play_sound"}
                ]}))),
            )
            .unwrap();
        let cameras = BTreeMap::from([(1, 60.0)]);
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))?;
            setup.set_events(components.clone(), cameras.clone(), BTreeMap::new())
        })
        .unwrap();
        let pointer = |down: bool| PointerInput {
            position: [50.0, 50.0],
            size: [100.0, 100.0],
            inside: true,
            buttons: [down, false, false],
            ..PointerInput::default()
        };
        game.set_pointer(pointer(false));
        game.step(Input::default()).unwrap();
        game.set_pointer(pointer(true));
        game.step(Input::default()).unwrap();
        game.set_pointer(pointer(false));
        game.step(Input::default()).unwrap();
        game.step(Input::default()).unwrap();
        let state = game.behaviors.as_ref().unwrap().instances[0].state.clone();
        let int = |key: &str| state.get(key).and_then(|v| v.as_int().ok());
        assert_eq!(int("clicks"), Some(1));
        assert_eq!(int("button"), Some(0));
        assert_eq!(int("hovered"), Some(2));
        assert_eq!(
            state.get("lit").map(|value| value.to_string()),
            Some("pointer_enter".into())
        );
        assert_eq!(
            game.drain_sound_requests(),
            [behaviors::SoundRequest {
                node: 2,
                play: true
            }]
        );
        assert_eq!(game.event_status().unwrap().hovered, Some(2));
        // The pointer off the box leaves nothing hovered; a reset starts over.
        game.set_pointer(PointerInput {
            position: [2.0, 2.0],
            ..pointer(false)
        });
        game.step(Input::default()).unwrap();
        assert_eq!(game.event_status().unwrap().hovered, None);
        game.reset().unwrap();
        // A raycaster needs a camera.
        let mut lost = components.clone();
        lost.set(2, EventComponentKind::PhysicsRaycaster, Some(None))
            .unwrap();
        assert!(Game::with_setup(&scene, &rules, |setup| {
            setup.set_events(lost.clone(), cameras.clone(), BTreeMap::new())
        })
        .is_err());
    }

    #[test]
    fn players_read_their_own_devices_and_the_manager_hears_joins() {
        use axiom_input::{Action, ActionMap, Binding, ControlValue};
        use players::PlayerComponentKind;
        let node = |id: u32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1), node(2), node(3)],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let map = ActionMap {
            version: 1,
            actions: vec![
                Action {
                    name: "jump".into(),
                    bindings: vec![Binding {
                        control: 0,
                        scale: 1.0,
                    }],
                },
                Action {
                    name: "move_x".into(),
                    bindings: vec![Binding {
                        control: 1,
                        scale: 1.0,
                    }],
                },
            ],
        };
        let player = "fn on_jump(ctx, value) { ctx.state.jumps = if \"jumps\" in ctx.state { ctx.state.jumps + 1 } else { 1 }; ctx } \
                      fn update(ctx) { ctx.state.device = ctx.device; ctx.state.x = ctx.input.move_x; ctx.state.player = ctx.player; ctx }";
        let manager = "fn on_player_joined(ctx, player) { ctx.state.joined = player.device; \
                         ctx.state.joins = if \"joins\" in ctx.state { ctx.state.joins + 1 } else { 1 }; ctx } \
                       fn update(ctx) { ctx }";
        let source = |node: u32, source: &str| ScriptSource {
            node,
            path: format!("Scripts/{node}.rhai"),
            source: source.into(),
            ..Default::default()
        };
        let mut components = players::PlayerComponents::default();
        for id in [1, 2] {
            components
                .set(id, PlayerComponentKind::PlayerInput, Some(None))
                .unwrap();
        }
        components
            .set(
                3,
                PlayerComponentKind::Manager,
                Some(Some(serde_json::json!({"join_behavior": "join_action"}))),
            )
            .unwrap();
        let sources = [source(1, player), source(2, player), source(3, manager)];
        let mut runtime = crate::runtime::GameRuntime::with_setup(&scene, &rules, map, |setup| {
            setup.set_behaviors(&sources)?;
            setup.set_players(components.clone())
        })
        .unwrap();
        let tick = crate::FIXED_DT;
        runtime.advance(tick).unwrap();
        // Gamepad 1 presses jump: it joins as player 0 on object 1.
        let control = |control: u16, value: f32| [ControlValue { control, value }];
        runtime.set_device_controls(1, &control(0, 1.0)).unwrap();
        runtime.advance(tick).unwrap();
        runtime.set_device_controls(1, &control(0, 0.0)).unwrap();
        runtime.advance(tick).unwrap();
        // The keyboard joins as player 1; then each moves its own object.
        runtime.set_device_controls(0, &control(0, 1.0)).unwrap();
        runtime.advance(tick).unwrap();
        runtime.set_device_controls(1, &control(1, 0.5)).unwrap();
        runtime.set_device_controls(0, &control(1, -1.0)).unwrap();
        runtime.advance(tick).unwrap();
        let game = runtime.game();
        let state = |node: u32| {
            game.behaviors
                .as_ref()
                .unwrap()
                .instances
                .iter()
                .find(|instance| instance.node == node)
                .unwrap()
                .state
                .clone()
        };
        let text = |node: u32, key: &str| state(node).get(key).map(|value| value.to_string());
        assert_eq!(
            text(3, "joined").as_deref(),
            Some("keyboard"),
            "the last to join"
        );
        assert_eq!(text(3, "joins").as_deref(), Some("2"));
        assert_eq!(text(1, "device").as_deref(), Some("gamepad1"));
        assert_eq!(text(2, "device").as_deref(), Some("keyboard"));
        assert_eq!(text(1, "x").as_deref(), Some("0.5"));
        assert_eq!(text(2, "x").as_deref(), Some("-1.0"));
        assert_eq!(text(2, "player").as_deref(), Some("1"));
        // The keyboard's press that joined player 1 also reached its script.
        assert!(state(2).contains_key("jumps"));
        assert_eq!(game.players().len(), 2);
    }

    #[test]
    fn constraints_move_objects_and_their_children() {
        let node = |id: u32, parent: Option<u32>, x: f32| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, 0.0),
                node(2, Some(1), 1.0),
                node(3, None, 5.0),
            ],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let mut constraints = constraints::ConstraintComponents::default();
        constraints
            .set(
                1,
                constraints::ConstraintKind::Position,
                Some(Some(
                    serde_json::json!({"sources": [{"object": 3}], "offset": [0, 2, 0]}),
                )),
            )
            .unwrap();
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_constraints(constraints.clone())
        })
        .unwrap();
        game.step(Input::default()).unwrap();
        assert_eq!(game.node_position(1), Some([5.0, 2.0, 0.0]));
        assert_eq!(
            game.node_position(2),
            Some([6.0, 2.0, 0.0]),
            "the child follows"
        );
    }

    #[test]
    fn scripts_send_nav_mesh_agents_and_read_their_state() {
        use navigation::{NavComponents, NavMeshAgentSettings, NavSolid};
        let node = |id: u32, x: f32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform {
                translation: [x, 1.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, -4.0), node(2, 4.0)],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        // The agent walks to object 2, then records its state.
        let script = ScriptSource {
            node: 1,
            path: "Scripts/walker.rhai".into(),
            source: "fn update(ctx) { if ctx.state.sent == () { ctx.destination = 2; \
                     ctx.state.sent = true; } ctx.state.left = ctx.remaining_distance; \
                     ctx.state.x = ctx.x; ctx.state.moving = ctx.has_path; ctx }"
                .into(),
            ..Default::default()
        };
        let mut components = NavComponents::default();
        components.agents.insert(
            1,
            NavMeshAgentSettings {
                base_offset: 1.0,
                ..Default::default()
            },
        );
        let ground = NavSolid::Box {
            center: Vec3::new(0.0, -0.5, 0.0),
            axes: [Vec3::X * 8.0, Vec3::Y * 0.5, Vec3::Z * 8.0],
        };
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))?;
            setup.set_navigation(components.clone(), &[ground])
        })
        .unwrap();
        assert!(game.navigation().unwrap().mesh().walkable_count() > 100);
        for _ in 0..240 {
            game.step(Input::default()).unwrap();
        }
        let at = game.node_position(1).unwrap();
        assert!(
            (at[0] - 4.0).abs() < 0.2 && (at[1] - 1.0).abs() < 1e-3,
            "{at:?}"
        );
        let state = game.behaviors.as_ref().unwrap().instances[0].state.clone();
        let float = |key: &str| state.get(key).and_then(|v| v.as_float().ok()).unwrap();
        assert!(float("left") < 0.2 && (float("x") - at[0]).abs() < 0.1);
        assert_eq!(
            state.get("moving").and_then(|v| v.as_bool().ok()),
            Some(false)
        );
        // Rendering follows the agent; a reset puts it back.
        let drawn = game
            .render_objects()
            .find(|object| object.node == 1)
            .map(|object| object.matrix.w_axis.x);
        assert_eq!(drawn, None, "an empty object is not drawn");
        game.reset().unwrap();
        game.step(Input::default()).unwrap();
        assert!(game.node_position(1).unwrap()[0] < -3.5);
    }

    #[test]
    fn canvas_buttons_are_laid_out_and_clicked_through_the_graphic_raycaster() {
        use events::{EventComponentKind, PointerInput};
        use ui::UiComponentKind;
        let node = |id: u32, parent: Option<u32>| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, None), node(2, Some(1)), node(3, None)],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let script = ScriptSource {
            node: 2,
            path: "Scripts/button.rhai".into(),
            source: "fn on_pointer_click(ctx, event) { ctx.state.clicked = true; ctx } \
                     fn update(ctx) { ctx.state.x = ctx.rect[0]; ctx.state.w = ctx.rect[2]; \
                     ctx.state.screen = ctx.screen[0]; ctx }"
                .into(),
            ..Default::default()
        };
        let mut ui = ui::UiComponents::default();
        ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        // A 200×80 button in the screen's centre.
        ui.set(
            2,
            UiComponentKind::RectTransform,
            Some(Some(serde_json::json!({"size_delta": [200, 80]}))),
        )
        .unwrap();
        let mut events = events::EventComponents::default();
        events
            .set(3, EventComponentKind::EventSystem, Some(None))
            .unwrap();
        events
            .set(3, EventComponentKind::InputModule, Some(None))
            .unwrap();
        events
            .set(1, EventComponentKind::GraphicRaycaster, Some(None))
            .unwrap();
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))?;
            setup.set_ui(ui.clone())?;
            setup.set_events(events.clone(), BTreeMap::new(), BTreeMap::new())
        })
        .unwrap();
        let pointer = |x: f32, down: bool| PointerInput {
            position: [x, 300.0],
            size: [800.0, 600.0],
            inside: true,
            buttons: [down, false, false],
            ..PointerInput::default()
        };
        for (x, down) in [(400.0, false), (400.0, true), (400.0, false)] {
            game.set_pointer(pointer(x, down));
            game.step(Input::default()).unwrap();
        }
        game.step(Input::default()).unwrap();
        let state = game.behaviors.as_ref().unwrap().instances[0].state.clone();
        let float = |key: &str| state.get(key).and_then(|v| v.as_float().ok());
        assert_eq!(
            state.get("clicked").and_then(|v| v.as_bool().ok()),
            Some(true)
        );
        assert_eq!(float("x"), Some(300.0));
        assert_eq!(float("w"), Some(200.0));
        assert_eq!(float("screen"), Some(800.0));
        assert_eq!(game.event_status().unwrap().hovered, Some(2));
        // Outside the button nothing is hovered.
        game.set_pointer(pointer(50.0, false));
        game.step(Input::default()).unwrap();
        assert_eq!(game.event_status().unwrap().hovered, None);
        assert_eq!(game.ui_layout().rects.len(), 2);
    }

    #[test]
    fn objects_placed_while_playing_move_bodies_scripts_and_children() {
        let node = |id: u32, parent: Option<u32>, at: [f32; 3]| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation: at,
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, [0.0, 0.0, 0.0]),
                node(2, Some(1), [0.0, 1.0, 0.0]),
                node(3, None, [5.0, 0.0, 0.0]),
                node(4, None, [-5.0, 0.0, 0.0]),
            ],
        })
        .unwrap();
        let body = |node: u32, dynamic: bool| BodySpec {
            collider: Default::default(),
            physics: BodyPhysics::default(),
            node,
            half_extents: [0.5; 3],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic,
        };
        let rules = Rules::physics_only(vec![body(1, false), body(3, true)]);
        let script = ScriptSource {
            node: 4,
            path: "Scripts/spin.rhai".into(),
            source: "fn update(ctx) { ctx.state.x = ctx.x; ctx }".into(),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        game.step(Input::default()).unwrap();
        let at = |game: &Game, node: u32| game.node_world(node).unwrap().w_axis.truncate();
        // A static body with a child: both move.
        game.place_node(1, Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0)))
            .unwrap();
        assert_eq!(at(&game, 1), Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(at(&game, 2), Vec3::new(2.0, 1.0, 0.0), "the child follows");
        // A child is placed relative to its parent.
        game.place_node(2, Mat4::from_translation(Vec3::new(0.0, 3.0, 0.0)))
            .unwrap();
        assert_eq!(at(&game, 2), Vec3::new(2.0, 3.0, 0.0));
        // A falling body is teleported and keeps simulating from there.
        for _ in 0..10 {
            game.step(Input::default()).unwrap();
        }
        assert!(at(&game, 3).y < 0.0, "falls");
        game.place_node(3, Mat4::from_translation(Vec3::new(5.0, 10.0, 0.0)))
            .unwrap();
        assert!((at(&game, 3).y - 10.0).abs() < 1e-4);
        game.step(Input::default()).unwrap();
        assert!(at(&game, 3).y < 10.0 && at(&game, 3).y > 9.0);
        // A scripted object: the script reads the new place.
        game.place_node(4, Mat4::from_translation(Vec3::new(-7.0, 0.0, 0.0)))
            .unwrap();
        game.step(Input::default()).unwrap();
        assert_eq!(at(&game, 4).x, -7.0);
        let x = game
            .behaviors
            .as_ref()
            .unwrap()
            .instances
            .iter()
            .find(|instance| instance.node == 4)
            .and_then(|instance| instance.state.get("x").cloned())
            .and_then(|value| value.as_float().ok());
        assert_eq!(x, Some(-7.0));
        // Unknown objects and bad matrices are refused.
        assert!(game.place_node(99, Mat4::IDENTITY).is_err());
        assert!(game.place_node(1, Mat4::NAN).is_err());
        assert!(game
            .place_node(1, Mat4::from_translation(Vec3::splat(1.0e9)))
            .is_err());
    }

    #[test]
    fn canvas_controls_call_scripts_and_take_typed_text() {
        use events::{EventComponentKind, PointerInput};
        use serde_json::json;
        use ui::UiComponentKind as Kind;
        let node = |id: u32, parent: Option<u32>| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None),
                node(2, Some(1)),
                node(3, Some(1)),
                node(4, Some(1)),
                node(5, Some(2)),
                node(6, None),
            ],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let script = |node: u32, source: &str| ScriptSource {
            node,
            path: format!("Scripts/n{node}.rhai"),
            source: source.into(),
            ..Default::default()
        };
        let scripts = [
            script(
                2,
                "fn on_play(ctx, id) { ctx.state.played = id; ctx } fn update(ctx) { ctx }",
            ),
            script(3, "fn update(ctx) { ctx.state.v = ctx.value; ctx }"),
            script(
                4,
                "fn on_done(ctx, text) { ctx.state.done = text; ctx } fn update(ctx) { ctx }",
            ),
            script(5, "fn update(ctx) { ctx.text = \"Hi\"; ctx }"),
        ];
        let mut ui = ui::UiComponents::default();
        ui.set(1, Kind::Canvas, Some(None)).unwrap();
        let rect = |position: [f32; 2], size: [f32; 2]| {
            Some(Some(
                json!({"anchored_position": position, "size_delta": size}),
            ))
        };
        // A button in the centre, a slider above it, an input field below.
        ui.set(2, Kind::RectTransform, rect([0.0, 0.0], [200.0, 80.0]))
            .unwrap();
        ui.set(3, Kind::RectTransform, rect([0.0, 200.0], [200.0, 20.0]))
            .unwrap();
        ui.set(4, Kind::RectTransform, rect([0.0, -200.0], [200.0, 40.0]))
            .unwrap();
        for id in [2, 3, 4] {
            ui.set(id, Kind::Image, Some(None)).unwrap();
        }
        ui.set(5, Kind::Text, Some(None)).unwrap();
        ui.set(
            2,
            Kind::Button,
            Some(Some(
                json!({"on_click": [{"function": "on_play"}, {"function": ""}]}),
            )),
        )
        .unwrap();
        ui.set(3, Kind::Slider, Some(None)).unwrap();
        ui.set(
            4,
            Kind::InputField,
            Some(Some(
                json!({"content_type": "integer_number", "on_end_edit": [{"function": "on_done"}]}),
            )),
        )
        .unwrap();
        // Two graphics on one object are refused.
        let mut twice = ui.clone();
        twice.set(2, Kind::Text, Some(None)).unwrap();
        assert!(twice.validate(|id| id <= 6).is_err());
        assert!(ui.validate(|id| id <= 6).is_ok());
        let mut events = events::EventComponents::default();
        events
            .set(6, EventComponentKind::EventSystem, Some(None))
            .unwrap();
        events
            .set(6, EventComponentKind::InputModule, Some(None))
            .unwrap();
        events
            .set(1, EventComponentKind::GraphicRaycaster, Some(None))
            .unwrap();
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(&scripts)?;
            setup.set_ui(ui.clone())?;
            setup.set_events(events.clone(), BTreeMap::new(), BTreeMap::new())
        })
        .unwrap();
        let click = |game: &mut Game, at: [f32; 2]| {
            for down in [false, true, false] {
                game.set_pointer(PointerInput {
                    position: at,
                    size: [800.0, 600.0],
                    inside: true,
                    buttons: [down, false, false],
                    ..PointerInput::default()
                });
                game.step(Input::default()).unwrap();
            }
        };
        let state = |game: &Game, node: u32, key: &str| {
            game.behaviors
                .as_ref()
                .unwrap()
                .instances
                .iter()
                .find(|instance| instance.node == node)
                .and_then(|instance| instance.state.get(key).cloned())
        };
        click(&mut game, [400.0, 300.0]);
        game.step(Input::default()).unwrap();
        assert_eq!(
            state(&game, 2, "played").and_then(|v| v.as_int().ok()),
            Some(2)
        );
        // The slider: a press three quarters along sets the value.
        click(&mut game, [450.0, 100.0]);
        game.step(Input::default()).unwrap();
        let value = state(&game, 3, "v")
            .and_then(|v| v.as_float().ok())
            .unwrap();
        assert!((value - 0.75).abs() < 0.02, "{value}");
        // The script writes the label's text.
        let components = game.ui_components().unwrap().clone();
        assert_eq!(
            game.widgets().text_of(&components, 5).as_deref(),
            Some("Hi")
        );
        // Typing into the input field: letters are dropped (integer only).
        assert!(!game.typing());
        click(&mut game, [400.0, 500.0]);
        assert!(game.typing());
        game.type_text("4x2", 0, false);
        game.type_text("7", 1, true);
        game.step(Input::default()).unwrap();
        game.step(Input::default()).unwrap();
        assert!(!game.typing());
        assert_eq!(
            state(&game, 4, "done").and_then(|v| v.into_string().ok()),
            Some("47".into())
        );
        // Reset restores the authored values.
        game.reset().unwrap();
        let components = game.ui_components().unwrap().clone();
        assert_eq!(
            game.widgets().value(&components, 3),
            Some(ui_widgets::WidgetValue::Number(0.0))
        );
    }

    #[test]
    fn script_components_run_in_lifecycle_phases_and_execution_order() {
        let node = |id: u32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: (1..=4).map(node).collect(),
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        // Every function notes itself in ctx.globals.status.
        let note = r#"fn note(ctx, text) {
                let log = if "status" in ctx.globals { ctx.globals.status } else { "" };
                ctx.globals.status = log + text + ";";
                ctx
            }"#;
        let base = format!(
            r#"{note}
            fn fields() {{ #{{ name: "A", speed: 1.0 }} }}
            fn awake(ctx) {{ note(ctx, "awake:" + ctx.fields.name) }}
            fn on_enable(ctx) {{ note(ctx, "enable:" + ctx.fields.name) }}
            fn start(ctx) {{ note(ctx, "start:" + ctx.fields.name) }}
            fn update(ctx) {{ note(ctx, "update:" + ctx.fields.name) }}
            fn late_update(ctx) {{ note(ctx, "late:" + ctx.fields.name) }}"#
        );
        let early = format!("{base}\nfn order() {{ -10 }}");
        let quitter = format!(
            r#"{note}
            fn update(ctx) {{ ctx.enabled = false; note(ctx, "update:Q") }}
            fn on_disable(ctx) {{ note(ctx, "disable:Q") }}"#
        );
        let doomed = format!(
            r#"{note}
            fn fixed_update(ctx) {{ ctx.destroy = true; note(ctx, "fixed:D") }}
            fn on_destroy(ctx) {{ note(ctx, "destroy:D") }}"#
        );
        let source = |node: u32, slot: usize, source: &str| ScriptSource {
            node,
            path: format!("Scripts/s{node}_{slot}.rhai"),
            source: source.into(),
            slot,
            ..Default::default()
        };
        let mut named_b = source(1, 1, &base);
        named_b.fields.insert("name".into(), serde_json::json!("B"));
        let mut off = source(1, 2, &base);
        off.disabled = true;
        off.fields.insert("name".into(), serde_json::json!("Off"));
        let mut early = source(2, 0, &early);
        early.fields.insert("name".into(), serde_json::json!("E"));
        let scripts = [
            source(1, 0, &base),
            named_b,
            off,
            early,
            source(3, 0, &quitter),
            source(4, 0, &doomed),
        ];
        let mut game =
            Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(&scripts)).unwrap();
        game.step(Input::default()).unwrap();
        let log = game.behavior_status().unwrap_or_default();
        // Phase by phase over all scripts; order −10 first, then by object
        // and component; the disabled one only wakes up.
        assert_eq!(
            log,
            "awake:E;awake:A;awake:B;awake:Off;enable:E;enable:A;enable:B;\
             start:E;start:A;start:B;fixed:D;destroy:D;\
             update:E;update:A;update:B;update:Q;late:E;late:A;late:B;"
        );
        let entity = game.entity_for_node(4).unwrap();
        assert!(game.world().get(entity).is_err(), "destroyed");
        game.step(Input::default()).unwrap();
        let log = game.behavior_status().unwrap_or_default();
        let second = &log[log.find("late:B;").unwrap() + 7..];
        assert_eq!(
            second,
            "disable:Q;update:E;update:A;update:B;late:E;late:A;late:B;"
        );
        // Reset: everything wakes again with the authored switches.
        game.reset().unwrap();
        game.step(Input::default()).unwrap();
        assert!(game.behavior_status().unwrap().starts_with("awake:E;"));
        // More scripts on one object than allowed, or a bad field: refused.
        let crowded: Vec<ScriptSource> = (0..=crate::behaviors::MAX_SCRIPTS_PER_OBJECT)
            .map(|slot| source(1, slot, "fn update(ctx) { ctx }"))
            .collect();
        assert!(Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(&crowded)).is_err());
        let bad = [source(1, 0, "fn fields() { #{ a: [1] } }")];
        assert!(Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(&bad)).is_err());
    }

    #[test]
    fn scripts_find_each_other_send_messages_and_use_libraries() {
        let names = ["Manager", "Coin", "Enemy"];
        let scene = Scene::new(Document {
            version: 1,
            nodes: names
                .iter()
                .enumerate()
                .map(|(index, name)| Node {
                    id: index as u32 + 1,
                    name: (*name).into(),
                    parent: None,
                    transform: Transform::default(),
                    asset: None,
                })
                .collect(),
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let manager = r#"
            fn awake(ctx) { ctx.state.score = 0; ctx.state.ticks = 0; ctx }
            fn on_score(ctx, value) { ctx.state.score += value; ctx }
            fn update(ctx) { ctx.broadcast("on_tick", 1); ctx }
        "#;
        let coin = r#"
            fn awake(ctx) { ctx.state.ticks = 0; ctx }
            fn fixed_update(ctx) {
                let manager = ctx.find_script("GameManager");
                ctx.state.manager = manager;
                ctx.state.found = ctx.find("Enemy");
                ctx.state.missing = ctx.find("Nobody");
                let data = ctx.component(manager, "GameManager");
                ctx.state.seen = data.state.score;
                ctx.send(manager, "on_score", 5);
                ctx
            }
            fn on_tick(ctx, value) { ctx.state.ticks += value; ctx }
        "#;
        // A class-like library: a constructor, a method through `this`
        // and a function the script overrides.
        let unit = r#"
            fn unit_new(hp) { #{ hp: hp, hit: Fn("unit_hit") } }
            fn unit_hit(damage) { this.hp -= damage; }
            fn describe() { "unit" }
        "#;
        let boss = r#"
            fn uses() { ["Lib/Unit"] }
            fn boss_new(hp) { let boss = unit_new(hp * 2); boss.hit = Fn("boss_hit"); boss }
            fn boss_hit(damage) { this.hp -= damage / 2; }
        "#;
        let enemy = r#"
            fn uses() { ["Lib/Unit"] }
            fn fields() { #{ offset: vec3(0.0, 1.0, 0.0), tint: color(1.0, 0.0, 0.0) } }
            fn describe() { "enemy" }
            fn start(ctx) {
                let unit = unit_new(10);
                unit.hit(3);
                ctx.state.hp = unit.hp;
                ctx.state.kind = describe();
                let boss = boss_new(10);
                boss.hit(4);
                ctx.state.boss = boss;
                ctx.fields.offset[1] = 2.0;
                ctx
            }
        "#;
        let source = |node: u32, path: &str, text: &str| ScriptSource {
            node,
            path: path.into(),
            source: text.into(),
            ..Default::default()
        };
        assert_eq!(
            behaviors::script_uses(enemy).unwrap(),
            vec!["Lib/Unit.rhai".to_owned()]
        );
        let mut enemy = source(3, "Scripts/Enemy.rhai", enemy);
        enemy.libraries = vec![
            ("Lib/Unit.rhai".into(), unit.into()),
            ("Lib/Boss.rhai".into(), boss.into()),
        ];
        let scripts = [
            source(1, "Scripts/GameManager.rhai", manager),
            source(2, "Scripts/Coin.rhai", coin),
            enemy,
        ];
        let mut game =
            Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(&scripts)).unwrap();
        let state = |game: &Game, node: u32, key: &str| {
            game.behaviors
                .as_ref()
                .unwrap()
                .instances
                .iter()
                .find(|instance| instance.node == node)
                .and_then(|instance| instance.state.get(key).cloned())
                .unwrap_or(Dynamic::UNIT)
        };
        use rhai::Dynamic;
        game.step(Input::default()).unwrap();
        assert_eq!(state(&game, 2, "manager").as_int().unwrap(), 1);
        assert_eq!(state(&game, 2, "found").as_int().unwrap(), 3);
        assert_eq!(state(&game, 2, "missing").as_int().unwrap(), -1);
        // The message sent in fixed_update arrives in the same tick's
        // events phase; the broadcast from update in the next tick.
        assert_eq!(state(&game, 1, "score").as_int().unwrap(), 5);
        assert_eq!(state(&game, 2, "ticks").as_int().unwrap(), 0);
        game.step(Input::default()).unwrap();
        assert_eq!(state(&game, 1, "score").as_int().unwrap(), 10);
        assert_eq!(
            state(&game, 2, "seen").as_int().unwrap(),
            5,
            "read at phase start"
        );
        assert_eq!(state(&game, 2, "ticks").as_int().unwrap(), 1);
        assert_eq!(state(&game, 3, "hp").as_int().unwrap(), 7);
        assert_eq!(state(&game, 3, "kind").into_string().unwrap(), "enemy");
        // Objects kept in state: the "subclass" method ran (20 − 4 / 2).
        let boss = state(&game, 3, "boss").try_cast::<rhai::Map>().unwrap();
        assert_eq!(boss["hp"].as_int().unwrap(), 18);
        let fields = &game.behaviors.as_ref().unwrap().instances[2].fields;
        assert_eq!(
            fields["offset"].clone().into_typed_array::<f32>().unwrap(),
            [0.0, 2.0, 0.0]
        );
        // A library that does not compile fails the script.
        let mut broken = source(3, "Scripts/Enemy.rhai", "fn uses() { [\"Lib/Bad\"] }");
        broken.libraries = vec![("Lib/Bad.rhai".into(), "fn x( {".into())];
        assert!(Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(&[broken])).is_err());
        assert!(behaviors::script_uses("fn uses() { 5 }").is_err());
    }

    #[test]
    fn scripts_request_particles_and_bad_counts_fail() {
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "Orb".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let run = |source: &str| {
            let script = ScriptSource {
                node: 1,
                path: "Scripts/fx.rhai".into(),
                source: source.into(),
                ..Default::default()
            };
            let mut game = Game::with_setup(&scene, &rules, |setup| {
                setup.set_behaviors(std::slice::from_ref(&script))
            })?;
            game.step(Input::default())?;
            Ok::<_, Error>(game.drain_particle_requests())
        };
        let requests = run(
            "fn update(ctx) { ctx.emit_particles = 40; ctx.stop_particles = true; \
                            ctx.play_particles = true; ctx }",
        )
        .unwrap();
        use behaviors::{ParticleAction, ParticleRequest};
        let request = |action| ParticleRequest { node: 1, action };
        assert_eq!(
            requests,
            [
                request(ParticleAction::Stop),
                request(ParticleAction::Play),
                request(ParticleAction::Emit(40)),
            ]
        );
        assert!(run("fn update(ctx) { ctx.emit_particles = 5000; ctx }").is_err());
        assert!(run("fn update(ctx) { ctx.emit_particles = \"x\"; ctx }").is_err());
    }

    #[test]
    fn scripts_drive_videos_timelines_and_ui_documents() {
        use effects::{
            DirectorSettings, EffectComponents, TimelineClip, TimelineTrack, TrackKind,
            UiDocumentSettings, VideoSettings,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "Show".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        let rules = Rules::physics_only(Vec::new());
        let mut components = EffectComponents::default();
        components.video_players.insert(
            1,
            VideoSettings {
                clip: "Video/a.avi".into(),
                play_on_awake: false,
                ..Default::default()
            },
        );
        components.directors.insert(
            1,
            DirectorSettings {
                tracks: vec![TimelineTrack {
                    kind: TrackKind::Signal,
                    clips: vec![TimelineClip {
                        start: 0.0,
                        duration: 0.0,
                        name: "go".into(),
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        components
            .ui_documents
            .insert(1, UiDocumentSettings::default());
        let lengths = BTreeMap::from([("Video/a.avi".to_owned(), 2.0)]);
        let run = |source: &str| {
            let script = ScriptSource {
                node: 1,
                path: "Scripts/show.rhai".into(),
                source: source.into(),
                ..Default::default()
            };
            Game::with_setup(&scene, &rules, |setup| {
                setup.set_media(&components, &lengths)?;
                setup.set_behaviors(std::slice::from_ref(&script))
            })
        };
        let mut game = run(r#"
            fn on_signal(ctx, name) { ctx.state.signal = name; ctx.play_video = true; ctx }
            fn on_click(ctx, name) { ctx.ui_text = #{ title: "clicked " + name }; ctx }
            fn update(ctx) {
                ctx.ui_value = #{ hp: 25, sound: true };
                ctx.ui_show = #{ menu: ctx.video_playing };
                if ctx.timeline_time > 0.05 { ctx.pause_timeline = true; }
                ctx
            }"#)
        .unwrap();
        assert!(!game.video_playback(1).unwrap().playing);
        game.step(Input::default()).unwrap();
        assert!(
            game.video_playback(1).unwrap().playing,
            "the signal started it"
        );
        game.click_ui_document(1, "start", None);
        for _ in 0..10 {
            game.step(Input::default()).unwrap();
        }
        let document = game.ui_document(1).unwrap();
        assert_eq!(document.texts["title"], "clicked start");
        assert_eq!(document.values["hp"], 25.0);
        assert_eq!(document.values["sound"], 1.0);
        assert!(document.shown["menu"]);
        assert!(!game.director_playback(1).unwrap().playing);
        // Wrong types are script errors.
        let mut bad = run("fn update(ctx) { ctx.ui_text = 5; ctx }").unwrap();
        assert!(bad.step(Input::default()).is_err());
        let mut bad = run("fn update(ctx) { ctx.play_video = 1; ctx }").unwrap();
        assert!(bad.step(Input::default()).is_err());
        // Reset rewinds and restarts.
        game.reset().unwrap();
        assert!(game.ui_document(1).unwrap().texts.is_empty());
        assert!(game.director_playback(1).unwrap().playing);
    }

    #[test]
    fn animators_move_bones_children_follow_and_scripts_switch_clips() {
        use axiom_animation::model::{Channel, ModelClip, Property};
        let node = |id: u32, name: &str, parent: Option<u32>, x: f32| Node {
            id,
            name: name.into(),
            parent,
            transform: Transform {
                translation: [x, 0.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, "Hero", None, 3.0),
                node(2, "Hips", Some(1), 0.0),
                node(3, "Sword", Some(2), 1.0),
            ],
        })
        .unwrap();
        let clip = |name: &str, z: f32| ModelClip {
            version: 1,
            name: name.into(),
            duration: 1.0,
            channels: vec![Channel {
                path: "Hips".into(),
                property: Property::Translation,
                interpolation: axiom_animation::Interpolation::Linear,
                times: vec![0.0, 1.0],
                values: vec![[0.0; 4], [0.0, 0.0, z, 0.0]],
            }],
            skeleton: Vec::new(),
        };
        let clips = BTreeMap::from([
            ("a.aanim".to_owned(), clip("Idle", 0.0)),
            ("b.aanim".to_owned(), clip("Run", 2.0)),
        ]);
        let components = BTreeMap::from([(
            1,
            animators::AnimatorSettings {
                clips: vec!["a.aanim".into(), "b.aanim".into()],
                ..Default::default()
            },
        )]);
        let script = ScriptSource {
            node: 1,
            path: "Scripts/hero.rhai".into(),
            source: "fn update(ctx) { if ctx.time > 0.2 { ctx.play_animation = \"Run\"; } ctx }"
                .into(),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_animators(&components, &clips)?;
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        for _ in 0..40 {
            game.step(Input::default()).unwrap();
        }
        let status = game.animator_status(1).unwrap();
        assert_eq!(status.clip.as_deref(), Some("Run"));
        // The sword under the animated hips moves with them.
        let sword = game.node_world(3).unwrap().w_axis;
        let expected = 2.0 * status.time;
        assert!((sword.x - 4.0).abs() < 1e-4, "{sword:?}");
        assert!((sword.z - expected).abs() < 0.05, "{sword:?} vs {expected}");
        game.reset().unwrap();
        assert_eq!(
            game.animator_status(1).unwrap().clip.as_deref(),
            Some("Idle")
        );
        assert!(game.node_world(3).unwrap().w_axis.z.abs() < 1e-5);
        let bad = ScriptSource {
            source: "fn update(ctx) { ctx.play_animation = 5; ctx }".into(),
            ..script
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_animators(&components, &clips)?;
            setup.set_behaviors(std::slice::from_ref(&bad))
        })
        .unwrap();
        assert!(game.step(Input::default()).is_err());
    }

    #[test]
    fn scripted_gate_game_and_reset() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules: Rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        let mut game = Game::new(&scene, &rules).unwrap();
        assert!(game.scripted());
        assert_eq!(game.target(), 2);
        for _ in 0..180 {
            game.step(Input {
                right: true,
                ..Default::default()
            })
            .unwrap();
        }
        assert!(game.won());
        assert_eq!(game.score(), 2);
        assert!(game
            .render_objects()
            .all(|object| ![7, 8].contains(&object.node)));
        assert_eq!(
            game.events()
                .iter()
                .map(|e| e.rule.as_str())
                .collect::<Vec<_>>(),
            ["key_collected", "timer_ready", "exit_reached"]
        );
        let tick = game.world().tick();
        game.step(Input::default()).unwrap();
        assert_eq!(game.world().tick(), tick);
        game.reset().unwrap();
        assert!(!game.won());
        assert_eq!(game.score(), 0);
        assert!(game.events().is_empty());
        assert_eq!(game.world().tick(), 0);
        assert!(game.render_objects().any(|object| object.node == 7));
    }

    #[test]
    fn game_binds_sphere_body_and_rejects_unequal_extents() {
        let (scene, mut rules) = fixture();
        rules.bodies[0].shape = ColliderShape::Sphere;
        let game = Game::new(&scene, &rules).unwrap();
        let id = game.entity_for_node(1).unwrap();
        assert_eq!(
            game.world()
                .components()
                .column::<Body3d>(BODY_COMPONENT)
                .unwrap()
                .get(id)
                .unwrap()
                .shape,
            ColliderShape::Sphere
        );
        rules.bodies[0].half_extents[0] = 0.25;
        assert!(Game::new(&scene, &rules).is_err());
    }

    #[test]
    fn static_wall_blocks_player() {
        let (scene, mut rules) = fixture();
        let mut doc = scene.document().clone();
        doc.nodes.push(Node {
            id: 4,
            name: "Wall".into(),
            parent: None,
            asset: None,
            transform: Transform {
                translation: [0.9, 0.5, 0.0],
                ..Transform::default()
            },
        });
        rules.bodies.push(BodySpec {
            collider: Default::default(),
            physics: Default::default(),
            node: 4,
            half_extents: [0.2, 0.5, 2.0],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
        });
        let mut game = Game::new(&Scene::new(doc).unwrap(), &rules).unwrap();
        for _ in 0..60 {
            game.step(Input {
                right: true,
                ..Input::default()
            })
            .unwrap();
        }
        assert!(game.player_position()[0] < 0.25);
        assert_eq!(game.score(), 0);
    }
}
