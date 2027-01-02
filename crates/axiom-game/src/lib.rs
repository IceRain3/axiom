//! Instantiate an authoring scene into a headless, fixed-step game world.
#![forbid(unsafe_code)]

pub mod animator_machine;
pub mod animators;
pub mod app;
#[cfg(feature = "audio")]
pub mod audio;
pub mod behaviors;
pub mod bindings;
pub mod buffers;
pub mod cloth;
pub mod constraints;
#[cfg(feature = "desktop")]
pub mod desktop;
pub mod dynamic_mesh;
pub mod effects;
pub mod events;
pub mod growth;
pub mod jobs;
pub mod lights;
pub mod limits;
pub mod media;
mod mesh_collider;
#[cfg(feature = "render")]
pub mod mesh_painter;
pub mod meshes;
#[cfg(feature = "modules")]
pub mod modules;
pub mod native;
mod nav_build;
pub mod navigation;
pub mod particles;
pub mod physics;
pub mod physics_runtime;
mod places;
pub mod players;
pub mod probe;
pub mod runtime;
pub mod saves;
pub mod script;
mod script_animation;
mod script_api;
pub mod script_fields;
mod script_growth;
mod script_host;
mod script_math;
mod script_mesh;
#[cfg(feature = "modules")]
mod script_modules;
mod script_net;
mod script_state;
mod script_ui;
mod session;
mod shift;
#[cfg(feature = "render")]
pub mod skinning;
mod smooth;
mod stage;
mod stock;
#[cfg(feature = "render")]
pub mod text_mesh;
pub mod ui;
#[cfg(feature = "render")]
mod ui_batches;
#[cfg(feature = "render")]
pub mod ui_canvas;
pub mod ui_document;
pub mod ui_edit;
#[cfg(feature = "render")]
pub mod ui_render;
mod ui_state;
#[cfg(feature = "render")]
pub mod ui_text;
/// Without fonts texts have no sizes, and old ones keep theirs.
#[cfg(not(feature = "render"))]
pub mod ui_text {
    use crate::ui::{self, UiComponents, UiLayout, UiNode};
    use std::path::Path;

    pub fn renew(_: &Path, _: &mut UiComponents) {}

    pub fn layout_of(
        _: &Path,
        components: &UiComponents,
        nodes: &[UiNode],
        screen: [f32; 2],
    ) -> UiLayout {
        ui::layout(components, nodes, screen)
    }
}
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
pub use axiom_physics::{ColliderShape, CollisionFilter, Combine};
use axiom_runtime::{Component, SystemFn, SystemSpec, World};
use axiom_scene::Scene;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use native::{NativeLogic, NativeTick, RuntimeVisual, RUNTIME_VISUAL};
pub use physics::{Axis, ColliderExtra};
pub use script_host::{HostRequest, OneShot, CTX_KEYS, OBJECT_KEYS, REQUEST_KEYS};
pub use script_net::Access as NetworkAccess;
use serde::{Deserialize, Serialize};
pub use stage::{AudioLook, CameraLook, Cursor, DebugLine, LightLook, Look, Pool, ShapesLook};
use stage::{Object, Stage};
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

/// Every object of a full scene, and what appears while playing.
const MAX_BODIES: usize = axiom_scene::MAX_NODES + native::MAX_RUNTIME_OBJECTS;
const MAX_RULE_BYTES: u64 = 16 * 1024 * 1024;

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
    /// 0..100.
    pub friction: f32,
    /// Bounciness 0..1.
    pub bounciness: f32,
    /// How they are put together with those of the other collider.
    #[serde(skip_serializing_if = "Combine::is_old")]
    pub friction_combine: Combine,
    #[serde(skip_serializing_if = "Combine::is_old")]
    pub bounce_combine: Combine,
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
    /// Continuous collision detection: nothing on its way is passed through.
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
            friction_combine: Combine::Old,
            bounce_combine: Combine::Old,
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
    /// What a collider added now begins with. Scenes saved before keep the
    /// defaults of their time.
    pub fn fresh() -> Self {
        Self {
            friction_combine: Combine::Average,
            bounce_combine: Combine::Average,
            ..Self::default()
        }
    }

    /// With a Rigidbody added now: it turns, and slowly stops turning.
    pub fn with_rigidbody(self) -> Self {
        Self {
            rotate: true,
            angular_damping: 0.05,
            ..self
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a Rigidbody or its collider",
            &[
                ("mass", &[self.mass], 0.01, 1000.0),
                ("gravity_scale", &[self.gravity_scale], -10.0, 10.0),
                ("damping", &[self.damping], 0.0, 100.0),
                ("bounciness", &[self.bounciness], 0.0, 1.0),
                ("angular_damping", &[self.angular_damping], 0.0, 100.0),
            ],
        )?;
        if self.locks > 63 {
            return Err(Error("invalid rigidbody settings".into()));
        }
        if !(0.0..=axiom_physics::MAX_FRICTION).contains(&self.friction) {
            return Err(Error(format!(
                "friction is from 0 to {}, not {}",
                axiom_physics::MAX_FRICTION,
                self.friction
            )));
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
        }
        // It rests while the body is kinematic.
        body.ccd = self.continuous && (body.inverse_mass > 0.0 || body.kinematic);
        body.gravity_scale = self.gravity_scale;
        body.damping = self.damping;
        body.friction = self.friction;
        body.restitution = self.bounciness;
        body.friction_combine = self.friction_combine;
        body.bounce_combine = self.bounce_combine;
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

pub struct RenderObject<'a> {
    /// Authored node ID, or zero for a runtime-spawned entity.
    pub node: u32,
    /// Its number among the objects of the scene, for tables of a host; an
    /// object that comes later may have the number of one that is gone.
    pub place: Option<usize>,
    pub entity: u32,
    pub asset: Option<&'a str>,
    pub matrix: Mat4,
    pub tint: [f32; 4],
    /// A mesh made while the game runs, drawn instead of the asset's.
    pub mesh: Option<&'a dynamic_mesh::MeshRef>,
    /// The asset and the material a script gave it instead of its own.
    pub model: Option<&'a str>,
    pub material: Option<&'a str>,
    /// How opaque it is, and its numbers for custom shaders.
    pub opacity: f32,
    pub values: [f32; 4],
    /// How it glows instead of the way its material does.
    pub glow: Option<[f32; 3]>,
    /// Drawn over the world: it or something above it is.
    pub front: bool,
}

/// Where the objects are shown now ([`Game::places`]).
pub struct Places<'a> {
    stage: &'a Stage,
    matrices: stage::Matrices,
}

impl Places<'_> {
    pub fn world(&self, node: u32) -> Option<Mat4> {
        self.matrices.get(self.stage.live(node)?).copied()
    }
}

/// The interface of a game at one moment, for a thread that draws it.
pub struct Interface {
    pub components: ui::UiComponents,
    pub layout: ui::UiLayout,
    pub widgets: ui_widgets::WidgetRuntime,
    /// Where the canvases are.
    pub worlds: BTreeMap<u32, glam::Mat4>,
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
    ui: &'a mut Option<ui_state::Tracked>,
    navigation: &'a mut Option<navigation::NavRuntime>,
    constraints: &'a mut Option<constraints::ConstraintComponents>,
    /// Mesh and Terrain colliders waiting for their triangles.
    pending_meshes: &'a mut BTreeMap<u32, BodySpec>,
    /// Bodies' frames relative to their objects (offset, rotation).
    body_frames: &'a mut BTreeMap<u32, (Vec3, Quat)>,
    /// Entities of turned bodies that do not rotate (see `Object::frozen`).
    frozen: &'a mut BTreeSet<u32>,
    /// Objects given bodies during setup.
    created_bodies: &'a mut BTreeSet<u32>,
    /// Hidden component nodes and their objects.
    extras: &'a mut BTreeMap<u32, u32>,
    physics: &'a mut Option<physics_runtime::PhysicsRuntime>,
    census: &'a mut limits::Census,
    media: &'a mut Option<media::MediaRuntime>,
    /// Told on the console once the game runs.
    warnings: &'a mut Vec<String>,
    scene_setup: &'a mut SceneSetup,
}

/// Object settings installed after the setup.
#[derive(Default)]
struct SceneSetup {
    /// See [`GameSetup::as_part`].
    part: bool,
    nav_sources: BTreeMap<u32, navigation::NavSolid>,
    pools: Vec<Pool>,
    inactive: BTreeSet<u32>,
    tags: BTreeMap<u32, String>,
    fog: axiom_core::fog::Fog,
    antialiasing: Option<u32>,
    reflections: Option<u32>,
    looks: BTreeMap<u32, Look>,
    /// Text Meshes' texts.
    texts: BTreeMap<u32, String>,
    #[cfg(feature = "render")]
    ui_files: Option<std::sync::Arc<ui_text::Book>>,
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
    /// Prefab instances in the scene kept out of the game until scripts
    /// spawn them (`ctx.instantiate`).
    pub fn set_pools(&mut self, pools: Vec<Pool>) -> Result<()> {
        let mut roots = BTreeSet::new();
        for root in pools.iter().flat_map(|pool| &pool.roots) {
            if !self.entities.contains_key(root) || !roots.insert(*root) {
                return Err(Error("invalid pooled object".into()));
            }
        }
        self.scene_setup.pools = pools;
        Ok(())
    }

    /// The fog of the scene; scripts may change it (`ctx.fog`).
    pub fn set_fog(&mut self, fog: axiom_core::fog::Fog) -> Result<()> {
        fog.validate()?;
        self.scene_setup.fog = fog;
        Ok(())
    }

    /// Samples of each pixel at the edges while the player chose nothing
    /// (`ctx.antialiasing`): 0, 2, 4 or 8.
    pub fn set_antialiasing(&mut self, samples: u32) -> Result<()> {
        if !app::smooth(&samples) {
            return Err(Error(format!(
                "antialiasing is 0, 2, 4 or 8 samples, not {samples}"
            )));
        }
        self.scene_setup.antialiasing = Some(samples);
        Ok(())
    }

    /// How finely reflections are looked for while the player chose nothing
    /// (`ctx.reflections`), 0 to 3.
    pub fn set_reflections(&mut self, level: u32) -> Result<()> {
        if level > 3 {
            return Err(Error(format!("reflections are 0, 1, 2 or 3, not {level}")));
        }
        self.scene_setup.reflections = Some(level);
        Ok(())
    }

    /// Objects switched off at the start (Unity's unchecked GameObject) and
    /// the objects' tags.
    pub fn set_objects(
        &mut self,
        inactive: BTreeSet<u32>,
        tags: BTreeMap<u32, String>,
    ) -> Result<()> {
        if inactive
            .iter()
            .chain(tags.keys())
            .any(|node| !self.entities.contains_key(node))
        {
            return Err(Error("unknown inactive or tagged object".into()));
        }
        self.scene_setup.inactive = inactive;
        self.scene_setup.tags = tags;
        Ok(())
    }

    /// The lights, cameras and sounds scripts may change, as authored.
    /// The game is only made to join another one: it never starts over.
    pub fn as_part(&mut self) {
        self.scene_setup.part = true;
    }

    pub fn set_looks(&mut self, looks: BTreeMap<u32, Look>) -> Result<()> {
        if looks.keys().any(|node| !self.entities.contains_key(node)) {
            return Err(Error("a look of an unknown object".into()));
        }
        self.scene_setup.looks = looks;
        Ok(())
    }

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

    /// Whether the node's collider moves with a Rigidbody: its own, or the
    /// nearest above it.
    fn on_rigidbody(&self, node: u32, parents: &BTreeMap<u32, u32>) -> bool {
        let bodies = self.world.components();
        let Ok(bodies) = bodies.column::<Body3d>(BODY_COMPONENT) else {
            return false;
        };
        let above = |node: &u32| parents.get(node).copied();
        for node in std::iter::successors(above(&node), above).take(256) {
            if let Some(spec) = self.pending_meshes.get(&node).filter(|spec| spec.dynamic) {
                return !spec.physics.kinematic;
            }
            let entity = self.entities.get(&node);
            if let Some(body) = entity.and_then(|entity| bodies.get(*entity)) {
                if body.inverse_mass > 0.0 || body.kinematic {
                    return body.inverse_mass > 0.0;
                }
            }
        }
        false
    }

    /// Give Mesh and Terrain colliders their triangles (world space). A
    /// Mesh Collider that moves with a Rigidbody is the convex hull of its
    /// mesh.
    pub fn set_collider_meshes(&mut self, meshes: BTreeMap<u32, ColliderMesh>) -> Result<()> {
        let nodes = self.scene.document().nodes.iter();
        let parents: BTreeMap<u32, u32> = nodes
            .filter_map(|node| Some((node.id, node.parent?)))
            .collect();
        for (node, mesh) in meshes {
            let Some(spec) = self.pending_meshes.remove(&node) else {
                continue;
            };
            let entity = *self
                .entities
                .get(&node)
                .ok_or_else(|| Error("unknown mesh collider object".into()))?;
            let origin = self.scene.world_matrix(node)?;
            let (_, rotation, translation) = origin.to_scale_rotation_translation();
            // Triangles stay where they are; a hull turns with its object.
            let moves = if spec.dynamic {
                !spec.physics.kinematic
            } else {
                self.on_rigidbody(node, &parents)
            };
            let turn = if moves { rotation } else { Quat::IDENTITY };
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for vertex in &mesh.vertices {
                let vertex = turn.conjugate() * Vec3::from_array(*vertex);
                lo = lo.min(vertex);
                hi = hi.max(vertex);
            }
            if mesh.vertices.is_empty() || !lo.is_finite() || !hi.is_finite() {
                return Err(Error(format!(
                    "object {node}: the mesh collider has no triangles"
                )));
            }
            let center = turn * ((lo + hi) * 0.5);
            let half = ((hi - lo) * 0.5)
                .max(Vec3::splat(0.005))
                .min(Vec3::splat(500.0));
            let mut body = if spec.dynamic && !spec.physics.kinematic {
                Body3d::dynamic(center.to_array(), half.to_array())
            } else {
                Body3d::fixed(center.to_array(), half.to_array())
            };
            body.kinematic = spec.dynamic && spec.physics.kinematic;
            body.collision = spec.collision;
            spec.physics.validate()?;
            axiom_physics::shapes::initialize(self.world)?;
            let back = turn.conjugate();
            let relative = mesh
                .vertices
                .iter()
                .map(|v| back * (Vec3::from_array(*v) - center));
            let shape = if moves {
                body.shape = ColliderShape::Convex;
                let points: Vec<Vec3> = relative.collect();
                axiom_physics::shapes::TriMesh::convex(&points)
                    .map_err(|error| Error(format!("object {node}: {error}")))?
            } else {
                body.shape = if spec.shape == ColliderShape::Terrain {
                    ColliderShape::Terrain
                } else {
                    ColliderShape::Mesh
                };
                let relative = relative.map(|v| v.to_array()).collect();
                axiom_physics::shapes::TriMesh::new(relative, mesh.triangles, mesh.one_sided)?
            };
            if let Some(hull) = shape.hull() {
                let left = hull.left_out();
                if left > half.max_element() * 0.015 {
                    let mut nodes = self.scene.document().nodes.iter();
                    let name = nodes.find(|own| own.id == node);
                    let name = name.map_or("?", |own| own.name.as_str());
                    self.warnings.push(format!(
                        "the convex collider of \"{name}\" is simpler than its mesh: a hull has at most {} faces, so details up to {left:.2} m were left out ({} vertices in the mesh); give it a simpler mesh or several colliders",
                        axiom_physics::hull::MAX_FACES,
                        mesh.vertices.len(),
                    ));
                }
            }
            body.mesh = entity;
            self.world.insert_component(
                entity,
                axiom_physics::shapes::MESH_COMPONENT,
                axiom_physics::shapes::MeshShape(std::sync::Arc::new(shape)),
            )?;
            stage::orient(&mut body, turn);
            spec.physics.apply(&mut body);
            if stage::freeze(&mut body, spec.physics.rotate) {
                self.frozen.insert(entity);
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
        self.scene_setup.texts = components
            .text_meshes
            .iter()
            .map(|(&id, text)| (id, text.text.clone()))
            .collect();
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
            frozen: self.frozen,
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
        *self.behaviors = Some(Behaviors::new(self.scene, sources)?);
        Ok(())
    }

    /// Who builds objects that join while the game runs, after the scripts.
    pub fn set_supplier(&mut self, supplier: std::sync::Arc<dyn growth::Supplier>) {
        if let Some(behaviors) = self.behaviors {
            behaviors.set_supplier(supplier);
        }
    }

    /// Prefabs to have so many instances of, built in the background from the
    /// first tick on; after the supplier.
    pub fn set_stock(&mut self, stock: Vec<(String, usize)>) {
        if let Some(behaviors) = self.behaviors {
            behaviors.set_stock(stock);
        }
    }

    /// Load the modules scripts name (`ctx.module`), after the scripts.
    #[cfg(feature = "modules")]
    pub fn set_modules(&mut self, sources: &[modules::ModuleSource]) -> Result<()> {
        match self.behaviors {
            Some(behaviors) => behaviors.set_modules(sources),
            None if sources.is_empty() => Ok(()),
            None => Err(Error("modules are for scripts, and there are none".into())),
        }
    }

    /// Install the scene's event components. `cameras` gives the field of
    /// view of each object with a Camera (Physics Raycasters cast through
    /// it), `bounds` the local mesh box of each asset path (Graphic
    /// Raycasters hit those boxes).
    pub fn set_events(
        &mut self,
        components: events::EventComponents,
        cameras: BTreeMap<u32, events::Lens>,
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

    /// The objects of the obstacles on hidden nodes, after the navigation.
    pub fn set_obstacle_owners(&mut self, owners: &BTreeMap<u32, u32>) {
        if let Some(navigation) = self.navigation {
            navigation.set_owners(owners);
        }
    }

    /// What of the objects without a collider agents walk on or around,
    /// for floors baked again while the game runs (`ctx.build_nav_mesh`).
    pub fn set_nav_sources(&mut self, sources: Vec<(u32, navigation::NavSolid)>) {
        self.scene_setup.nav_sources = sources.into_iter().collect();
    }

    /// The project folder, for the fonts and pictures of the interface: a
    /// text or a picture places others by its size.
    #[cfg(feature = "render")]
    pub fn set_ui_files(&mut self, root: &std::path::Path) {
        self.scene_setup.ui_files = Some(ui_text::Book::of(root));
    }

    #[cfg(not(feature = "render"))]
    pub fn set_ui_files(&mut self, _: &std::path::Path) {}

    /// Install the scene's canvases and layout components.
    pub fn set_ui(&mut self, components: ui::UiComponents) -> Result<()> {
        if components.is_empty() {
            return Ok(());
        }
        components.validate(|id| self.entities.contains_key(&id))?;
        *self.ui = Some(components.into());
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
        clips: &BTreeMap<String, std::sync::Arc<axiom_animation::model::ModelClip>>,
    ) -> Result<()> {
        self.set_avatar_animators(components, clips, &BTreeMap::new())
    }

    /// [`Self::set_animators`] with the avatars the components name.
    pub fn set_avatar_animators(
        &mut self,
        components: &BTreeMap<u32, animators::AnimatorSettings>,
        clips: &BTreeMap<String, std::sync::Arc<axiom_animation::model::ModelClip>>,
        avatars: &BTreeMap<String, std::sync::Arc<axiom_animation::avatar::Avatar>>,
    ) -> Result<()> {
        self.set_players_of_clips(components, &BTreeMap::new(), clips, avatars)
    }

    /// [`Self::set_avatar_animators`] and the Animation components. Where an
    /// object has both, the Animator has the bones its clip moves.
    /// The components of objects a game has a limited number of.
    pub fn set_limited(&mut self, all: BTreeMap<u32, Vec<limits::Limited>>) {
        *self.census = limits::Census::new(all);
    }

    pub fn set_players_of_clips(
        &mut self,
        components: &BTreeMap<u32, animators::AnimatorSettings>,
        animations: &BTreeMap<u32, animators::AnimatorSettings>,
        clips: &BTreeMap<String, std::sync::Arc<axiom_animation::model::ModelClip>>,
        avatars: &BTreeMap<String, std::sync::Arc<axiom_animation::avatar::Avatar>>,
    ) -> Result<()> {
        if !self.animators.is_empty() {
            return Err(Error("Animators are already installed".into()));
        }
        let document = self.scene.document();
        *self.animators = animators::SceneAnimators::with_animations(
            document, components, animations, clips, avatars,
        )?;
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

/// Write a file of the player's so that a crash leaves the old one or the
/// new one.
pub fn save_file(
    path: &std::path::Path,
    value: &impl serde::Serialize,
) -> std::result::Result<(), std::io::Error> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&temporary, path)
}

/// Play state is separate from the authoring scene. Reset restores a native checkpoint.
pub struct Game {
    pub(crate) stage: Stage,
    player: u32,
    native_mode: bool,
    native_logic: Option<NativeLogic>,
    spawn_assets: BTreeSet<String>,
    reset_epoch: u64,
    event_baseline: usize,
    session_definition: SessionDefinition,
    body_entities: BTreeSet<u32>,
    waits: bool,
    audio_voices: usize,
    /// Event components objects had before scripts changed them.
    event_changes: BTreeMap<u32, events::EventRuntime>,
    pickup_count: usize,
    script: Option<Script>,
    behaviors: Option<Behaviors>,
    contacts: Option<ContactTracker>,
    /// Event System, raycasters and Event Triggers (see [`events`]).
    events: Option<events::EventRuntime>,
    /// Local mesh boxes by asset path (Graphic Raycasters).
    event_bounds: BTreeMap<String, (Vec3, Vec3)>,
    event_input_tick: Option<u64>,
    /// Sound and particle requests of Event Trigger entries.
    event_sounds: std::sync::Mutex<Vec<behaviors::SoundRequest>>,
    guard: axiom_physics::guard::BodyGuard,
    /// Objects whose physics broke since the start, and what is to be told.
    broken_bodies: BTreeSet<Option<u32>>,
    faults: std::sync::Mutex<Vec<behaviors::ScriptLog>>,
    event_particles: std::sync::Mutex<Vec<behaviors::ParticleRequest>>,
}

/// The running scene for the Event System.
struct StageEvents<'a> {
    stage: &'a Stage,
    bounds: &'a BTreeMap<String, (Vec3, Vec3)>,
}

impl StageEvents<'_> {
    fn at(&self, index: usize) -> events::EventObject {
        let object = &self.stage.objects[index];
        events::EventObject {
            node: object.node,
            parent: object.parent.map(|parent| self.stage.objects[parent].node),
            matrix: self.stage.world_of(index),
            bounds: object
                .asset
                .as_ref()
                .and_then(|path| self.bounds.get(path).copied()),
            alive: self.stage.alive(index),
        }
    }
}

impl events::EventScene for StageEvents<'_> {
    fn parent(&self, node: u32) -> Option<u32> {
        let index = *self.stage.index.get(&node)?;
        let parent = self.stage.objects[index].parent?;
        Some(self.stage.objects[parent].node)
    }

    fn alive(&self, node: u32) -> bool {
        let index = self.stage.index.get(&node);
        index.is_some_and(|&index| self.stage.alive(index))
    }

    fn object(&self, node: u32) -> Option<events::EventObject> {
        self.stage.index.get(&node).map(|&index| self.at(index))
    }

    fn hierarchy(&self, root: u32) -> Vec<events::EventObject> {
        let Some(&root) = self.stage.index.get(&root) else {
            return Vec::new();
        };
        let mut found = self.stage.subtree(root);
        found.sort_unstable();
        found.retain(|&index| self.stage.alive(index));
        found.into_iter().map(|index| self.at(index)).collect()
    }
}

/// What a session was made of, to know its saves by. Written out only when
/// one is saved or read: it holds every object of the scene.
struct SessionDefinition {
    scene: axiom_scene::Document,
    rules: Rules,
    rest: serde_json::Value,
}

impl SessionDefinition {
    fn value(&self) -> serde_json::Value {
        let mut value = self.rest.clone();
        value["scene"] = serde_json::json!(self.scene);
        value["rules"] = serde_json::json!(self.rules);
        value
    }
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
        let mut frozen = BTreeSet::new();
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
                    let (body, own, stiff) = stage::body_of(spec, matrix)?;
                    if stiff {
                        frozen.insert(entity);
                    }
                    frame = own;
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
                tag: String::new(),
                children: Vec::new(),
                active: true,
                moved: false,
                frozen: false,
                rotates: specs.get(&node.id).is_some_and(|spec| spec.physics.rotate),
                yaw: None,
                mass: specs.get(&node.id).map_or(1.0, |spec| spec.physics.mass),
                authored: Default::default(),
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
        let mut census = limits::Census::default();
        let mut media = None;
        let mut scene_setup = SceneSetup::default();
        let mut warnings = Vec::new();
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
            census: &mut census,
            event_bounds: &mut event_bounds,
            players: &mut player_runtime,
            ui: &mut ui_components,
            navigation: &mut navigation,
            constraints: &mut constraint_components,
            pending_meshes: &mut pending_meshes,
            body_frames: &mut body_frames,
            frozen: &mut frozen,
            created_bodies: &mut created_bodies,
            extras: &mut extras,
            physics: &mut physics,
            media: &mut media,
            warnings: &mut warnings,
            scene_setup: &mut scene_setup,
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
            object.frozen = frozen.contains(&object.entity);
            // Joints, wheels and articulations let their bodies turn.
            object.rotates |= !object.frozen
                && world
                    .components()
                    .column::<Body3d>(BODY_COMPONENT)?
                    .get(object.entity)
                    .is_some_and(|body| body.angular.is_some());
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
        let session_definition = SessionDefinition {
            scene: scene.document().clone(),
            rules: rules.clone(),
            rest: session_definition,
        };
        let body_entities = specs
            .keys()
            .chain(&created_bodies)
            .map(|node| entities[node])
            .collect();
        for object in &mut objects {
            object.active = !scene_setup.inactive.contains(&object.node);
            if let Some(tag) = scene_setup.tags.remove(&object.node) {
                object.tag = tag;
            }
        }
        let count = objects.len();
        let mut stage = Stage {
            world,
            objects: objects.into(),
            entities,
            animation,
            animators,
            animated: vec![None; count].into(),
            posed: vec![None; count].into(),
            players: player_runtime,
            widgets: ui_components
                .as_ref()
                .map(|components| ui_widgets::WidgetRuntime::new(components))
                .unwrap_or_default(),
            ui: ui_components,
            screen: [1280.0, 720.0],
            navigation,
            constraints: constraint_components,
            physics,
            self_driven,
            media,
            census,
            time_scale: 1.0,
            fog: scene_setup.fog,
            authored_fog: scene_setup.fog,
            dt: FIXED_DT as f32,
            ..Stage::default()
        };
        if let Some(samples) = scene_setup.antialiasing {
            stage.app.antialiasing = samples;
        }
        if let Some(level) = scene_setup.reflections {
            stage.app.reflections = level;
        }
        stage.nav_sources = scene_setup.nav_sources;
        #[cfg(feature = "render")]
        {
            stage.ui_state.book = scene_setup.ui_files;
        }
        stage.index_objects();
        stage.set_looks(scene_setup.looks);
        stage.set_texts(scene_setup.texts);
        stage.set_pools(&scene_setup.pools)?;
        // Colliders are told whose they are before anybody asks.
        stage.carry_static_children()?;
        if !scene_setup.part {
            stage.checkpoint = stage.world.checkpoint()?;
        }
        let mut game = Self {
            stage,
            player,
            native_mode,
            native_logic,
            spawn_assets,
            reset_epoch: 0,
            event_baseline: 0,
            session_definition,
            body_entities,
            audio_voices: 32,
            waits: false,
            event_changes: BTreeMap::new(),
            pickup_count: pickups.len(),
            script,
            behaviors,
            contacts,
            events,
            event_bounds,
            event_input_tick: None,
            event_sounds: Default::default(),
            guard: Default::default(),
            broken_bodies: BTreeSet::new(),
            faults: Default::default(),
            event_particles: Default::default(),
        };
        game.stage.refresh_animated();
        for text in warnings {
            game.warn(text);
        }
        Ok(game)
    }

    /// Playback state of the Animator on `node`.
    pub fn animator_status(&self, node: u32) -> Option<animators::AnimatorStatus> {
        self.stage.animators.status(node)
    }

    /// Authored objects as (id, parent, name), for binding skinned meshes.
    pub fn hierarchy(&self) -> impl Iterator<Item = (u32, Option<u32>, &str)> {
        self.stage.objects.iter().map(|object| {
            (
                object.node,
                object.parent.map(|parent| self.stage.objects[parent].node),
                object.name.as_str(),
            )
        })
    }

    /// Every authored object with a mesh, also those out of the game now
    /// (switched off, or prefab instances scripts may still create).
    pub fn mesh_objects(&self) -> impl Iterator<Item = (u32, &str)> {
        self.stage
            .objects
            .iter()
            .filter(|object| object.extra_of.is_none())
            .filter_map(|object| Some((object.node, object.asset.as_deref()?)))
    }

    /// All authored and declared spawn assets, including currently removed objects.
    pub fn asset_paths(&self) -> impl Iterator<Item = &str> {
        self.stage
            .objects
            .iter()
            .filter(move |_| !self.native_mode)
            .filter_map(|object| object.asset.as_deref())
            .chain(self.spawn_assets.iter().map(String::as_str))
    }

    pub fn world(&self) -> &World {
        &self.stage.world
    }

    pub fn entity_for_node(&self, node: u32) -> Option<u32> {
        self.stage.entities.get(&node).copied()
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
        let index = self.stage.live(node)?;
        Some(self.stage.world_of(index).w_axis.truncate().to_array())
    }

    pub fn contacts(&self) -> Option<&ContactTracker> {
        self.contacts.as_ref()
    }

    pub fn animation(&self) -> Option<&RuntimePose> {
        self.stage.animation.as_ref()
    }

    pub fn has_behaviors(&self) -> bool {
        self.behaviors.is_some()
    }

    /// `print`/`debug` output of behavior scripts since the last call.
    pub fn drain_script_logs(&self) -> Vec<behaviors::ScriptLog> {
        let mut logs = self
            .behaviors
            .as_ref()
            .map(Behaviors::drain_logs)
            .unwrap_or_default();
        if let Ok(mut faults) = self.faults.lock() {
            logs.append(&mut faults);
        }
        logs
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

    /// `ctx.play_one_shot(volume)` requests since the last call.
    pub fn drain_one_shots(&self) -> Vec<OneShot> {
        self.behaviors
            .as_ref()
            .map(Behaviors::drain_one_shots)
            .unwrap_or_default()
    }

    /// What scripts asked the host for: quit, load a scene.
    pub fn drain_host_requests(&self) -> Vec<HostRequest> {
        self.behaviors
            .as_ref()
            .map(Behaviors::drain_requests)
            .unwrap_or_default()
    }

    /// The scene scripts asked for could not be loaded: `ctx.loading_scene`
    /// is empty again, and they may ask for it once more.
    pub fn scene_not_loaded(&self) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.scene_not_loaded();
        }
    }

    /// Bytes the lists and meshes made by scripts take now (of at most
    /// [`buffers::MAX_MEMORY`]).
    pub fn script_memory_used(&self) -> usize {
        self.behaviors.as_ref().map_or(0, Behaviors::used_memory)
    }

    /// Materials that scripts want before they are worn
    /// (`ctx.prepare_material`).
    pub fn wanted_materials(&self) -> impl Iterator<Item = &str> {
        self.stage.materials.wanted.iter().map(String::as_str)
    }

    /// Which of them can be drawn now. A host that never calls this draws
    /// nothing, and all count as ready.
    pub fn set_ready_materials(&mut self, ready: impl IntoIterator<Item = String>) {
        self.stage.materials.ready = Some(ready.into_iter().collect());
    }

    /// Most operations of one call of a script
    /// ([`behaviors::MAX_OPERATIONS`] at first).
    pub fn set_script_operations(&mut self, most: u64) {
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.set_operations(most);
        }
    }

    /// Most sounds of the scene at once: 32 at first, up to
    /// `axiom_audio::MAX_VOICES`.
    /// The volumes of groups of sounds as the project has them, 0 to 1, that
    /// of all sounds under [`app::MASTER`]. What the player chose goes
    /// before them.
    pub fn set_sound_volumes(&mut self, volumes: BTreeMap<String, f32>) {
        self.stage.app.volumes = volumes;
    }

    /// How loud the sounds of a group are now, with the volume of all.
    pub fn sound_volume(&self, group: &str) -> f32 {
        self.stage.app.master_volume() * self.stage.app.group_volume(group)
    }

    pub fn set_audio_voices(&mut self, voices: usize) {
        self.audio_voices = voices;
    }

    pub fn audio_voices(&self) -> usize {
        self.audio_voices
    }

    /// Most bytes they may take ([`buffers::MAX_MEMORY`] at first).
    pub fn set_script_memory_limit(&mut self, bytes: usize) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.set_memory_limit(bytes);
        }
    }

    /// When a script fails, switch that script off, log its error
    /// ([`behaviors::LogKind::Fault`]) and go on, as players want it.
    /// Otherwise the step returns the error, as checks want it.
    pub fn set_script_errors_stop(&mut self, stop: bool) {
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.set_forgiving(!stop);
        }
    }

    /// Start `random()` elsewhere; without it every run gives the same
    /// numbers.
    pub fn set_random_seed(&mut self, seed: u64) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.seed(seed);
        }
    }

    /// Whether each tick waits for the background work started before it:
    /// colliders, floors and calls of modules. Then the game goes the same
    /// way every time, however fast its ticks are counted (checks, tests).
    pub fn set_wait_for_background(&mut self, wait: bool) {
        self.waits = wait;
        self.stage.app.fixed_clock = wait;
    }

    fn settle(&self) {
        self.stage.settle_colliders();
        self.stage.settle_nav_build();
        if let Some(behaviors) = &self.behaviors {
            behaviors.settle();
        }
    }

    /// What the scripts may do on the network, and the name by which games
    /// know their like.
    pub fn allow_network(&mut self, access: NetworkAccess, game: &str) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.allow_network(access, game);
        }
    }

    /// What scripts chose of the window, the speed and the shadows. Hosts
    /// do it and keep it for the next start.
    pub fn app_choices(&self) -> &app::AppChoices {
        &self.stage.app.chosen
    }

    pub fn set_app_choices(&mut self, chosen: app::AppChoices) {
        self.stage.app.chosen = chosen;
        if let Some(bindings) = &mut self.stage.bindings {
            bindings.choose(&self.stage.app.chosen);
        }
    }

    /// The controls are those of these names, and scripts may give actions
    /// others than `map` has.
    pub fn name_controls(&mut self, names: Vec<String>, map: axiom_input::ActionMap) -> Result<()> {
        let mut bindings = bindings::Bindings::new(names, map)?;
        bindings.choose(&self.stage.app.chosen);
        self.stage.bindings = Some(Box::new(bindings));
        Ok(())
    }

    /// Other bindings for the actions, when they were changed since the last
    /// call.
    pub(crate) fn take_action_map(&mut self) -> Option<axiom_input::ActionMap> {
        self.stage.bindings.as_mut()?.take_map()
    }

    /// The control of a turn of the wheel (see [`GameRuntime::set_pointer`]).
    ///
    /// [`GameRuntime::set_pointer`]: runtime::GameRuntime::set_pointer
    pub(crate) fn turn_wheel(&mut self, lines: f32) -> Option<u16> {
        self.stage.bindings.as_mut()?.turn_wheel(lines)
    }

    /// The window as it is: pixels inside, and whether it fills the screen.
    pub fn set_window(&mut self, size: [u32; 2], fullscreen: bool) {
        self.stage.app.window = size;
        self.stage.app.fullscreen = fullscreen;
    }

    /// A frame came `elapsed` seconds after the one before it (`ctx.fps`).
    pub fn count_frame(&mut self, elapsed: f64, seen: bool) {
        self.stage.app.count_frame(elapsed, seen);
    }

    /// Objects the game holds, in it and waiting.
    pub fn stage_size(&self) -> usize {
        self.stage.objects.len()
    }

    /// `ctx.globals` and saved values, for the next scene.
    pub fn script_memory(&self) -> behaviors::ScriptMemory {
        self.behaviors
            .as_ref()
            .map(Behaviors::memory)
            .unwrap_or_default()
    }

    pub fn restore_script_memory(&mut self, memory: behaviors::ScriptMemory) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.remember(memory);
        }
    }

    /// Values scripts saved in earlier runs (`ctx.load`).
    pub fn set_saves(&mut self, saves: BTreeMap<String, serde_json::Value>) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.set_saves(saves);
        }
    }

    /// Saved values as their files gave them ([`saves::SaveFiles::open`]).
    pub fn set_saved(&mut self, values: BTreeMap<String, saves::Saved>) {
        if let Some(behaviors) = &self.behaviors {
            behaviors.set_saved(values);
        }
    }

    /// Lists that [`saves::SaveFiles`] has written: the game lets go of
    /// them and reads them when a script asks.
    pub fn settle_saves(&self, written: Vec<saves::Written>) {
        if let Some(behaviors) = self.behaviors.as_ref().filter(|_| !written.is_empty()) {
            behaviors.settle_saves(written);
        }
    }

    /// The saved values scripts changed since the last call, for
    /// [`saves::SaveFiles::store`].
    pub fn take_save_changes(&self) -> Vec<saves::Change> {
        let behaviors = self.behaviors.as_ref();
        behaviors.map_or_else(Vec::new, Behaviors::save_changes)
    }

    /// The same without the lists, all of them:
    /// Every saved value when scripts changed one since the last call: the
    /// host keeps them on disk.
    pub fn take_changed_saves(&self) -> Option<BTreeMap<String, serde_json::Value>> {
        self.behaviors.as_ref()?.changed_saves()
    }

    /// The pointer over the game view this frame (Event System input).
    pub fn set_pointer(&mut self, mut pointer: events::PointerInput) {
        if let Some(bindings) = &mut self.stage.bindings {
            bindings.filter_pointer(&mut pointer, self.stage.devices.pointer.buttons);
        }
        if pointer.size.iter().all(|v| v.is_finite() && *v >= 1.0) {
            self.stage.screen = pointer.size;
        }
        self.stage.devices.set_pointer(pointer);
        if let Some(events) = &mut self.events {
            events.set_pointer(pointer);
        }
    }

    /// A key of the keyboard went down or up (`ctx.key("W")`); names are
    /// those of the input settings (`KeyW`, `Space`, `ArrowUp`…).
    pub fn set_key(&mut self, name: &str, down: bool) {
        let bindings = self.stage.bindings.as_mut();
        if let Some(bindings) = bindings.filter(|own| down && own.is_listening()) {
            if stage::key_name(name) == "Escape" {
                bindings.end(None);
            }
            return;
        }
        self.stage.devices.set_key(name, down);
    }

    /// Letters typed while no Input Field takes them (`ctx.typed`).
    pub fn type_letters(&mut self, text: &str) {
        self.stage.devices.type_text(text);
    }

    /// Whether scripts read the Escape key: then hosts leave it to them
    /// instead of closing the game.
    pub fn uses_escape(&self) -> bool {
        let listening = self.stage.bindings.as_ref();
        self.stage.devices.escape_used || listening.is_some_and(|own| own.is_listening())
    }

    /// Release every key (the game lost the focus).
    pub fn clear_keys(&mut self) {
        self.stage.devices.clear_keys();
        if let Some(bindings) = &mut self.stage.bindings {
            bindings.clear();
        }
    }

    /// Looks scripts changed on an object: colour, light, camera, sound.
    /// How much of the shapes of its mesh an object has now, where that is
    /// not what the model says.
    pub fn shapes(&self, node: u32) -> Option<&BTreeMap<String, f32>> {
        Some(&self.look(node)?.shapes.as_ref()?.set)
    }

    pub fn look(&self, node: u32) -> Option<&Look> {
        self.stage.looks.get(&node)
    }

    /// How many times the object entered the game (spawned or switched
    /// on), None while it is out of it. Hosts start its sounds, particles
    /// and trails again when the number changes.
    pub fn incarnation(&self, node: u32) -> Option<u32> {
        let index = self.stage.live(node)?;
        self.stage.incarnations.get(index).copied()
    }

    /// The object holding a hidden component node, itself otherwise.
    pub fn is_active(&self, node: u32) -> bool {
        self.stage.live(node).is_some()
    }

    /// The mouse cursor scripts asked for.
    pub fn cursor(&self) -> Cursor {
        self.stage.cursor
    }

    /// Lines scripts drew for debugging (`ctx.draw_line`).
    pub fn debug_lines(&self) -> &[DebugLine] {
        &self.stage.lines
    }

    /// Seconds of game time since the start.
    pub fn time(&self) -> f64 {
        self.stage.time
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
        self.stage
            .world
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
        self.stage
            .objects
            .iter()
            .filter(|object| object.pickup && !self.stage.world.contains(object.entity))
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
        if let Some(animation) = &mut self.stage.animation {
            animation.reset()?;
        }
        // Objects have the components of the start again.
        let changed = self.stage.changed_nodes();
        for &node in &changed {
            self.stage.ungraft(node)?;
            self.restore_events(node);
        }
        self.stage.reverted.clear();
        if let Some(behaviors) = &self.behaviors {
            behaviors.reverted(&changed);
        }
        self.stage.animators.restart();
        self.stage.refresh_animated();
        self.stage.world.rollback(self.stage.checkpoint)?;
        self.stage.reset();
        if let Some(behaviors) = &mut self.behaviors {
            behaviors.reset();
        }
        if let Some(events) = &mut self.events {
            events.reset();
        }
        self.stage.players.reset();
        if let Some(bindings) = &mut self.stage.bindings {
            bindings.restart();
        }
        if let Some(navigation) = &mut self.stage.navigation {
            navigation.reset();
        }
        if let Some(physics) = &mut self.stage.physics {
            physics.reset();
        }
        if let Some(media) = &mut self.stage.media {
            media.reset();
        }
        if let Some(components) = &self.stage.ui {
            self.stage.widgets.reset(components);
        }
        self.stage.hold(None);
        self.guard = Default::default();
        self.broken_bodies.clear();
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
                &mut self.stage.world,
                &self.stage.entities,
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
        if logic.is_some() {
            self.stage.hold(None);
        }
        if let Some(after) = logic.and_then(|logic| logic.after) {
            after(&mut NativeTick::new(
                &mut self.stage.world,
                &self.stage.entities,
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

    /// One host tick. Slow motion runs a shorter step, fast motion several
    /// steps; at time scale 0 only UI, events and scripts run.
    fn advance_world(
        &mut self,
        direction: Vec2,
        input: Option<&axiom_input::InputState>,
    ) -> Result<()> {
        if self.won() {
            return Ok(());
        }
        self.stage.frame += 1;
        if let Some(bindings) = &mut self.stage.bindings {
            bindings.pass_time(FIXED_DT);
            if let Some(input) = input {
                bindings.sample_menu(input.tick())?;
            }
        }
        // Lines without a time are for the frames between two ticks.
        let time = self.stage.time;
        self.stage.lines.retain(|line| line.until > time);
        let scale = self.stage.time_scale;
        let steps = scale.ceil().max(1.0) as u32;
        for _ in 0..steps {
            let dt = if scale == 1.0 {
                FIXED_DT
            } else {
                FIXED_DT * f64::from(scale) / f64::from(steps)
            };
            self.tick(direction, input, dt)?;
            self.stage.devices.consume();
        }
        self.stage.aim_animators();
        self.stage.remember();
        Ok(())
    }

    /// Move objects where the clips of their Animators took them: characters
    /// through what stops them, bodies by their speed.
    fn follow_ways(&mut self, dt: f32) -> Result<()> {
        for (node, way) in self.stage.animators.take_ways() {
            let stage = &mut self.stage;
            let Some(&index) = stage.index.get(&node) else {
                continue;
            };
            let world = stage.world_of(index);
            let shift = world.transform_vector3(way.shift);
            if !shift.is_finite() {
                continue;
            }
            let walks = stage.controller_shape(index).is_some();
            let body = stage.body(index).filter(|body| body.inverse_mass > 0.0);
            let falls = body.is_some() && !walks;
            if walks {
                if let Some(physics) = &mut stage.physics {
                    physics.request(node, physics_runtime::PhysicsRequest::Move(shift));
                }
            } else if falls {
                stage.edit_body(index, |body| {
                    // Up and down it is as gravity has it.
                    body.velocity[0] = shift.x / dt;
                    body.velocity[2] = shift.z / dt;
                })?;
            }
            let shift = if walks || falls { Vec3::ZERO } else { shift };
            if way.turn == 0.0 && shift == Vec3::ZERO {
                continue;
            }
            let (scale, turn, place) = world.to_scale_rotation_translation();
            let up = turn * Vec3::Y;
            let turn = glam::Quat::from_axis_angle(up, way.turn) * turn;
            let world =
                glam::Mat4::from_scale_rotation_translation(scale, turn.normalize(), place + shift);
            stage.set_world(index, world)?;
        }
        Ok(())
    }

    /// Calls of `on_animation_event` for what the clips passed: of the
    /// scripts on the object of the Animator and above it.
    fn passed_events(&mut self) -> Vec<behaviors::ScriptCall> {
        let passed = self.stage.animators.take_passed();
        let mut calls = Vec::new();
        for event in passed {
            let mut at = self.stage.index.get(&event.node).copied();
            while let Some(index) = at {
                calls.push(behaviors::ScriptCall {
                    node: self.stage.objects[index].node,
                    function: "on_animation_event".into(),
                    argument: behaviors::CallArgument::Animation(event.clone()),
                });
                at = self.stage.objects[index].parent;
            }
        }
        calls
    }

    fn tick(
        &mut self,
        direction: Vec2,
        input: Option<&axiom_input::InputState>,
        dt: f64,
    ) -> Result<()> {
        let running = dt > 0.0;
        if self.waits {
            self.settle();
        }
        self.stage.dt = dt as f32;
        if running {
            if self.stage.animation.is_some() {
                self.stage.release();
            }
            if let Some(animation) = &mut self.stage.animation {
                animation.advance(dt as f32)?;
            }
            if !self.stage.animators.is_empty() {
                let stage = &mut self.stage;
                let (world, objects, index) = (&stage.world, &stage.objects, &stage.index);
                stage.animators.advance_where(dt as f32, |node| {
                    index
                        .get(&node)
                        .is_some_and(|&at| world.contains(objects[at].entity))
                });
                stage.refresh_animated();
                stage.follow_clip_moves()?;
                stage.follow_clip_values();
                if self.behaviors.is_none() {
                    for (node, active) in std::mem::take(&mut self.stage.switches) {
                        if let Some(&index) = self.stage.index.get(&node) {
                            self.stage.set_active(index, active)?;
                        }
                    }
                }
                self.follow_ways(dt as f32)?;
            }
        }
        if !self.native_mode {
            self.stage.release();
            let direction = direction * 5.0;
            let body = self
                .stage
                .world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)?
                .get_mut(self.player)
                .ok_or_else(|| Error("missing player body".into()))?;
            body.velocity[0] = direction.x;
            body.velocity[2] = direction.y;
        }
        self.step_ui();
        let mut calls = self.passed_events();
        calls.extend(self.step_media());
        calls.extend(self.step_events(input)?);
        self.stage.release();
        if let Some(input) = input {
            calls.extend(self.step_players(input)?);
        }
        let heard = self.stage.bindings.as_mut();
        if let Some((node, name)) = heard.and_then(|bindings| bindings.take_heard()) {
            calls.push(behaviors::ScriptCall {
                node,
                function: "on_key_heard".into(),
                argument: name.map_or(
                    behaviors::CallArgument::Nothing,
                    behaviors::CallArgument::Text,
                ),
            });
        }
        let status = self.event_status().unwrap_or_default();
        let stage = &mut self.stage;
        let stepped = self
            .behaviors
            .as_mut()
            .map(|behaviors| behaviors.step(stage, direction, input, &calls, status));
        self.finish_growth();
        stepped.transpose()?;
        if let Some(behaviors) = &mut self.behaviors {
            for device in behaviors.take_joins() {
                self.stage.players.request_join(device);
            }
            if let (Some(request), Some(events)) = (behaviors.take_select(), &mut self.events) {
                events.request_select(request);
            }
        }
        if !running {
            self.stage.hold(None);
            return Ok(());
        }
        // Nobody stands on a floor that was moved with all the rest.
        self.guard.shift(std::mem::take(&mut self.stage.shifted));
        self.step_navigation()?;
        self.step_mesh_colliders()?;
        self.tell_of_clips();
        let worlds = self.stage.carry_static_children()?;
        self.step_physics_before(worlds)?;
        let stage = &mut self.stage;
        let characters = &stage.self_driven;
        self.guard
            .carry(&mut stage.world, dt as f32, |id| characters.contains(&id))?;
        if self.behaviors.is_some() {
            self.stage.note_approach();
        }
        self.stage.world.step_by(dt)?;
        self.mend_bodies()?;
        let worlds = self.step_physics_after()?;
        self.stage.time += dt;
        if let Some(script) = &mut self.script {
            script.step(
                &mut self.stage.world,
                &self.stage.entities,
                self.stage.animation.as_ref(),
            )?;
        } else if !self.native_mode {
            let player = Vec3::from_array(self.player_position());
            let pickups = self.pickup_count > 0;
            let objects = self.stage.objects.iter().enumerate();
            for (index, object) in objects.take_while(|_| pickups) {
                let matrix = self
                    .stage
                    .animation
                    .as_ref()
                    .and_then(|pose| pose.matrix_at(index))
                    .unwrap_or(object.matrix);
                if object.pickup
                    && self.stage.world.contains(object.entity)
                    && player.distance_squared(matrix.w_axis.truncate()) <= 1.0
                {
                    self.stage.world.despawn(object.entity)?;
                }
            }
        }
        if let Some(contacts) = &mut self.contacts {
            contacts.sample(&self.stage.world)?;
        }
        // Rules of the old kind may have moved bodies since.
        self.stage.hold(worlds.filter(|_| self.script.is_none()));
        Ok(())
    }

    /// Clips that lost movements on the way to other bones.
    fn tell_of_clips(&mut self) {
        for text in self.stage.animators.take_notes() {
            self.warn(text);
        }
    }

    /// Say something on the console.
    fn warn(&self, text: String) {
        let warning = behaviors::ScriptLog {
            kind: behaviors::LogKind::Warning,
            path: String::new(),
            line: None,
            text,
        };
        if let Ok(mut faults) = self.faults.lock() {
            faults.push(warning);
        }
    }

    /// Colliders of runtime meshes; a mesh none can be made of is told
    /// about, and the object keeps the collider it has.
    fn step_mesh_colliders(&mut self) -> Result<()> {
        for (node, error) in self.stage.step_mesh_colliders()? {
            let name = self.stage.index.get(&node);
            let name = name.map_or("?", |&index| self.stage.objects[index].name.as_str());
            let fault = behaviors::ScriptLog {
                kind: behaviors::LogKind::Error,
                path: String::new(),
                line: None,
                text: format!("the collider of \"{name}\" was not built: {error}"),
            };
            if let Ok(mut faults) = self.faults.lock() {
                faults.push(fault);
            }
        }
        Ok(())
    }

    /// One broken body does not end the game: it stops, and the console
    /// tells whose it is (once until the game starts again).
    fn mend_bodies(&mut self) -> Result<()> {
        for entity in self.guard.mend(&mut self.stage.world)? {
            let node = self.stage.owner_of(entity);
            if !self.broken_bodies.insert(node) {
                continue;
            }
            let name = node
                .and_then(|node| self.stage.index.get(&node))
                .map_or("?", |&index| self.stage.objects[index].name.as_str());
            let fault = behaviors::ScriptLog {
                kind: behaviors::LogKind::Error,
                path: String::new(),
                line: None,
                text: format!(
                    "the physics of \"{name}\" broke down (speed or place out of range): the object was stopped"
                ),
            };
            if let Ok(mut faults) = self.faults.lock() {
                faults.push(fault);
            }
        }
        Ok(())
    }

    /// Advance videos and timelines: Animation tracks pose their objects,
    /// Audio tracks queue sounds; returns signal and click calls.
    fn step_media(&mut self) -> Vec<behaviors::ScriptCall> {
        let Some(media) = &mut self.stage.media else {
            return Vec::new();
        };
        let (world, objects, index) = (&self.stage.world, &self.stage.objects, &self.stage.index);
        media.step(self.stage.dt, &|node| {
            index
                .get(&node)
                .is_some_and(|&at| world.contains(objects[at].entity))
        });
        let mut posed = false;
        for (node, clip, time) in media.poses() {
            posed |= self.stage.animators.drive(*node, clip, *time);
        }
        let sounds = media.take_sounds();
        if !sounds.is_empty() {
            if let Ok(mut queue) = self.event_sounds.lock() {
                queue.extend(sounds);
            }
        }
        let calls = media.take_calls();
        if posed {
            self.stage.refresh_animated();
        }
        calls
    }

    /// Playback of the Video Player on `node`.
    pub fn video_playback(&self, node: u32) -> Option<media::Playback> {
        self.stage.media.as_ref()?.video(node)
    }

    /// Whether the video on `node` has a frame to show on the camera: from
    /// play to stop, on pause and at its end too, while the object is in
    /// the game and no Activation track hides it.
    pub fn shows_video(&self, node: u32) -> bool {
        let shown = |media: &media::MediaRuntime| media.video_shown(node);
        self.stage.media.as_ref().is_some_and(shown)
            && self
                .stage
                .live(node)
                .is_some_and(|index| !self.timeline_hidden().contains(&index))
    }

    /// Playback of the Playable Director on `node`.
    pub fn director_playback(&self, node: u32) -> Option<media::Playback> {
        self.stage.media.as_ref()?.director(node)
    }

    /// Script changes to the UI Document on `node`.
    pub fn ui_document(&self, node: u32) -> Option<&media::DocumentState> {
        self.stage.media.as_ref()?.document(node)
    }

    /// What the Text Mesh on `node` says now.
    pub fn text_mesh(&self, node: u32) -> Option<&str> {
        self.stage.texts.get(&node).map(String::as_str)
    }

    /// Whether the UI Document on `node` is on the screen: its object is in
    /// the game (it needs no mesh) and no Activation track hides it.
    pub fn shows_ui_document(&self, node: u32) -> bool {
        self.stage
            .live(node)
            .is_some_and(|index| !self.timeline_hidden().contains(&index))
    }

    /// A click on an element of the UI Document on `node` (the host lays
    /// documents out and hit-tests): calls `on_click(ctx, name)`.
    pub fn click_ui_document(&mut self, node: u32, element: &str, toggle: Option<bool>) {
        if let Some(media) = &mut self.stage.media {
            media.click(node, element, toggle);
        }
    }

    /// A video or timeline request from the host or an agent.
    pub fn media_request(&mut self, node: u32, request: media::MediaRequest) {
        if let Some(media) = &mut self.stage.media {
            media.apply(node, request);
        }
    }

    /// Objects hidden now (by Activation tracks), with their children.
    fn timeline_hidden(&self) -> BTreeSet<usize> {
        let Some(hidden) = self.stage.media.as_ref().map(media::MediaRuntime::hidden) else {
            return BTreeSet::new();
        };
        if hidden.is_empty() {
            return BTreeSet::new();
        }
        (0..self.stage.objects.len())
            .filter(|&index| {
                let mut current = Some(index);
                let mut steps = 0;
                while let Some(slot) = current {
                    if hidden.contains(&self.stage.objects[slot].node) {
                        return true;
                    }
                    steps += 1;
                    if steps > 64 {
                        break;
                    }
                    current = self.stage.objects[slot].parent;
                }
                false
            })
            .collect()
    }

    /// Objects in the game that are not drawn: a script made them
    /// invisible or an Activation track hides them.
    pub fn hidden_nodes(&self) -> BTreeSet<u32> {
        let looks = self.stage.looks.iter();
        let mut hidden: BTreeSet<u32> = looks
            .filter(|(_, look)| look.hidden)
            .map(|(id, _)| *id)
            .collect();
        let by_time = self.timeline_hidden();
        hidden.extend(by_time.into_iter().map(|at| self.stage.objects[at].node));
        hidden
    }

    /// Script physics requests, Constant Forces, Wheel Colliders and
    /// Character Controllers, before the physics step.
    /// `worlds` are the world matrices when they are known.
    fn step_physics_before(&mut self, worlds: Option<stage::Matrices>) -> Result<()> {
        let Some(mut physics) = self.stage.physics.take() else {
            return Ok(());
        };
        // Wheels ray-cast from their unposed (suspension top) matrices.
        let posed = physics.has_wheels() && {
            let awake = self.stage.awake();
            let any = awake.iter().any(|&at| self.stage.posed[at].is_some());
            any
        };
        let worlds = match worlds.filter(|_| !posed) {
            Some(worlds) => worlds,
            None => {
                let mut other = vec![None; self.stage.objects.len()];
                // Through the list inside: that is noted, both times.
                std::mem::swap(&mut *self.stage.posed, &mut other);
                let worlds = self.stage.matrices();
                std::mem::swap(&mut *self.stage.posed, &mut other);
                worlds
            }
        };
        let index = &self.stage.index;
        let wheels = physics.wheel_nodes().filter_map(|node| {
            let slot = *index.get(&node)?;
            self.stage.alive(slot).then(|| (node, worlds[slot]))
        });
        let wheels: BTreeMap<u32, glam::Mat4> = wheels.collect();
        let world_of = |node: u32| wheels.get(&node).copied();
        let objects = &self.stage.objects;
        let entity_of = |node: u32| index.get(&node).map(|&slot| objects[slot].entity);
        let by_entity = &self.stage.by_entity;
        // A character does not bump into its own hands and weapons.
        let part_of = |entity: u32, node: u32| {
            let mut current = by_entity.get(&entity).copied();
            for _ in 0..64 {
                let Some(at) = current else {
                    return false;
                };
                if objects[at].node == node {
                    return true;
                }
                current = objects[at].parent;
            }
            false
        };
        let result = physics.before_step(
            &mut self.stage.world,
            self.stage.dt,
            &world_of,
            &entity_of,
            &part_of,
        );
        self.stage.physics = Some(physics);
        result
    }

    /// Cloth and wheel poses, after the physics step.
    /// Returns the world matrices of the new state when it needed them.
    fn step_physics_after(&mut self) -> Result<Option<stage::Matrices>> {
        let Some(mut physics) = self.stage.physics.take() else {
            return Ok(None);
        };
        for (node, pose) in physics.wheel_poses() {
            if let Some(&slot) = self.stage.index.get(&node) {
                self.stage.posed[slot] = Some(pose);
            }
        }
        let worlds = self.stage.matrices();
        let index = &self.stage.index;
        let world_of = |node: u32| {
            let slot = *index.get(&node)?;
            self.stage.alive(slot).then(|| worlds[slot])
        };
        let time = self.stage.time as f32;
        let result = physics.after_step(&self.stage.world, self.stage.dt, time, &world_of);
        self.stage.physics = Some(physics);
        result.map(|()| Some(worlds))
    }

    /// Joints, controllers, wheels, forces and cloth (None without them).
    pub fn physics(&self) -> Option<&physics_runtime::PhysicsRuntime> {
        self.stage.physics.as_ref()
    }

    /// The deformed vertices of an object's Cloth (object space) and a
    /// stamp that changes with them.
    pub fn cloth_vertices(&self, node: u32) -> Option<(&[cloth::Vertex], u64)> {
        let cloth = self.stage.physics.as_ref()?.cloth(node)?;
        Some((cloth.vertices(), cloth.stamp))
    }

    /// Apply scripts' destinations, then move the agents; bodies of agents
    /// follow them.
    fn step_navigation(&mut self) -> Result<()> {
        self.stage.step_nav_builds();
        let Some(mut navigation) = self.stage.navigation.take() else {
            return Ok(());
        };
        let worlds = self.stage.matrices();
        let index = &self.stage.index;
        let world_of = |node: u32| {
            let slot = *index.get(&node)?;
            self.stage.alive(slot).then(|| worlds[slot])
        };
        let alive = |node: u32| {
            index
                .get(&node)
                .is_some_and(|&slot| self.stage.world.contains(self.stage.objects[slot].entity))
        };
        navigation.step(self.stage.dt, &world_of, &alive);
        for node in navigation.agent_nodes() {
            let slot = self.stage.index.get(&node).copied();
            let slot = slot.filter(|slot| !self.stage.stock.waits(*slot));
            if let Some((slot, matrix)) = slot.zip(navigation.agent_matrix(node)) {
                self.stage.drive_body(slot, matrix);
            }
        }
        self.stage.navigation = Some(navigation);
        Ok(())
    }

    /// The baked floors and agents (None without navigation components).
    pub fn navigation(&self) -> Option<&navigation::NavRuntime> {
        self.stage.navigation.as_ref()
    }

    /// Canvases, what is under them, and their parents: in the order of the
    /// scene.
    fn interface_nodes(&self, components: &ui::UiComponents) -> Vec<ui::UiNode> {
        let mut involved = BTreeSet::new();
        for canvas in components.canvases.keys() {
            let Some(&index) = self.stage.index.get(canvas) else {
                continue;
            };
            if !self.stage.alive(index) || !involved.insert(index) {
                continue;
            }
            involved.extend(self.stage.subtree(index));
            let mut parent = self.stage.objects[index].parent;
            while let Some(at) = parent.filter(|at| involved.insert(*at)) {
                parent = self.stage.objects[at].parent;
            }
        }
        involved
            .into_iter()
            .map(|index| (index, &self.stage.objects[index]))
            .filter(|(index, object)| object.extra_of.is_none() && self.stage.alive(*index))
            .map(|(_, object)| ui::UiNode {
                node: object.node,
                parent: object.parent.map(|parent| self.stage.objects[parent].node),
                alive: true,
            })
            .collect()
    }

    /// Lay out the canvases for the current screen size.
    fn step_ui(&mut self) {
        let Some(components) = &self.stage.ui else {
            return;
        };
        // Only when an object came, went or has another parent.
        let family = [self.stage.family, self.stage.world.census()];
        if self.stage.ui_state.outdated(components, family) {
            let nodes = self.interface_nodes(components);
            self.stage.ui_state.see(components, family, nodes);
        }
        // Scroll Rects spring back and coast on the last layout.
        let Some(components) = &self.stage.ui else {
            return;
        };
        let (state, widgets) = (&mut self.stage.ui_state, &mut self.stage.widgets);
        let scroll_rects = &state.controls.scroll_rects;
        widgets.tick_of(
            components,
            scroll_rects,
            &self.stage.ui_layout,
            FIXED_DT as f32,
        );
        let layout = &mut self.stage.ui_layout;
        state.lay_out(components, widgets, self.stage.screen, layout);
    }

    /// The UI controls' values and states.
    pub fn widgets(&self) -> &ui_widgets::WidgetRuntime {
        &self.stage.widgets
    }

    /// The scene's UI components (settings), if it has any.
    pub fn ui_components(&self) -> Option<&ui::UiComponents> {
        self.stage.ui.as_deref()
    }

    /// Numbers that change with the UI components and their layout, for
    /// hosts that keep what they drew.
    pub fn ui_stamp(&self) -> Option<[u64; 2]> {
        let components = self.stage.ui.as_ref()?;
        Some(self.stage.ui_state.stamp(components))
    }

    /// The elements that may look different since the stamp was that, or are
    /// at another place; None: any.
    pub fn ui_touched(&self, [looks, places]: [u64; 2]) -> Option<BTreeSet<u32>> {
        let mut touched = self.stage.ui.as_ref()?.touched(looks)?;
        touched.extend(self.stage.ui_state.moved(places)?);
        Some(touched)
    }

    /// How often the interface was laid out since the start.
    pub fn ui_layouts(&self) -> u64 {
        self.stage.ui_state.count
    }

    /// Text typed into the focused Input Field (characters, then
    /// `backspaces` deletions, then Enter when `submit`).
    pub fn type_text(&mut self, text: &str, backspaces: u32, submit: bool) {
        if let Some(components) = &self.stage.ui {
            self.stage
                .widgets
                .type_text(components, text, backspaces, submit);
        }
    }

    /// Do what a key does in the focused Input Field.
    pub fn edit_text(&mut self, edit: &ui_edit::TextEdit) {
        if let Some(components) = &self.stage.ui {
            self.stage.widgets.edit(components, edit);
        }
    }

    /// Where the pointer wants the caret: hosts answer with
    /// [`Self::place_caret`], they know where the letters are.
    pub fn take_caret_request(&mut self) -> Option<ui_edit::CaretRequest> {
        self.stage.widgets.take_caret_request()
    }

    pub fn place_caret(&mut self, at: usize, select: bool) {
        self.stage.widgets.place_caret(at, select);
    }

    /// Text copied or cut in an Input Field, for the clipboard.
    pub fn take_copied(&mut self) -> Option<String> {
        self.stage.widgets.take_copied()
    }

    /// Whether an Input Field is being typed into (hosts then send keys
    /// there instead of to the game's input).
    pub fn typing(&self) -> bool {
        self.stage.widgets.focused.is_some()
    }

    /// The interface as a screen of this size will show it first.
    pub fn interface_at(&mut self, screen: [f32; 2]) -> Option<Interface> {
        self.stage.screen = screen;
        self.step_ui();
        let components = self.stage.ui.as_deref()?.clone();
        let layout = self.stage.ui_layout.clone();
        let canvases = layout.canvases.iter().map(|canvas| canvas.node);
        let worlds = self.node_worlds(canvases).into_iter().collect();
        Some(Interface {
            components,
            layout,
            widgets: self.stage.widgets.clone(),
            worlds,
        })
    }

    /// The UI layout of the last step (empty without canvases).
    pub fn ui_layout(&self) -> &ui::UiLayout {
        &self.stage.ui_layout
    }

    /// One step of the players: sample devices, join and leave, and the
    /// script calls for action messages and join/leave notifications.
    fn step_players(
        &mut self,
        input: &axiom_input::InputState,
    ) -> Result<Vec<behaviors::ScriptCall>> {
        if self.stage.players.components().is_empty() {
            return Ok(Vec::new());
        }
        let index = &self.stage.index;
        let objects = &self.stage.objects;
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
        let messages = self.stage.players.step(input.map(), input, children)?;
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
        let Some(bindings) = &mut self.stage.bindings else {
            return self.stage.players.set_device_controls(device, updates, map);
        };
        let passed = bindings.filter(device, updates);
        let players = &mut self.stage.players;
        let merged = players.set_device_controls(device, &passed, map)?;
        bindings.feed_menu(&merged)?;
        Ok(merged)
    }

    /// A gamepad (device 1–4) was connected or disconnected.
    pub fn set_device_connected(&mut self, device: usize, connected: bool) {
        self.stage.players.set_connected(device, connected);
    }

    /// The players: object, number and device.
    pub fn players(&self) -> &[players::PlayerView] {
        self.stage.players.players()
    }

    /// One step of the Event System: raycast, dispatch Event Trigger
    /// actions and return the script calls (hooks and trigger functions).
    fn step_events(
        &mut self,
        input: Option<&axiom_input::InputState>,
    ) -> Result<Vec<behaviors::ScriptCall>> {
        use events::TriggerAction;
        let Some(mut runtime) = self.events.take() else {
            return Ok(Vec::new());
        };
        let scene = StageEvents {
            stage: &self.stage,
            bounds: &self.event_bounds,
        };
        let world = &self.stage.world;
        let (objects, by_entity) = (&self.stage.objects, &self.stage.by_entity);
        let raycast = |origin: Vec3, direction: Vec3, distance: f32, layers: u32| {
            let hit = axiom_physics::queries::raycast(
                world,
                axiom_physics::queries::Ray {
                    origin: origin.to_array(),
                    direction: direction.to_array(),
                    distance,
                    filter: axiom_physics::queries::Filter {
                        layers,
                        // The camera may be inside its player.
                        skip_inside: true,
                        ..Default::default()
                    },
                },
            )
            .ok()
            .flatten()?;
            let object = &objects[*by_entity.get(&hit.id)?];
            Some((object.extra_of.unwrap_or(object.node), hit.distance as f32))
        };
        let behaviors = self.behaviors.as_ref();
        // Put back when the step is over.
        let triggers = runtime.take_triggers();
        let ui_components = self.stage.ui.as_deref();
        // Once keys go from control to control, a click takes them along.
        // Before that it selects nothing: Space stays the game's.
        let selecting = runtime.selected().is_some();
        let handles = |node: u32, kind: events::EventKind| {
            (selecting
                && kind == events::EventKind::Select
                && ui_components.is_some_and(|ui| ui_widgets::selectable(ui, node).is_some()))
                || behaviors.is_some_and(|behaviors| behaviors.has_handler(node, kind.hook()))
                || ui_components
                    .is_some_and(|ui| ui_widgets::WidgetRuntime::handles(ui, node, kind))
                || triggers
                    .get(&node)
                    .is_some_and(|trigger| trigger.handles(kind))
        };
        // Canvases with a Graphic Raycaster: the topmost thing drawn under
        // the pointer that takes it. The event is for the first of it and its
        // parents that handles it; nobody else gets it, even when none does.
        if let Some(components) = &self.stage.ui {
            let canvases: BTreeSet<u32> = runtime
                .components()
                .graphic_raycasters
                .keys()
                .copied()
                .filter(|id| components.canvases.contains_key(id))
                .filter(|id| self.stage.live(*id).is_some())
                .collect();
            let pointer = *runtime.pointer();
            let pointer_kinds = [
                events::EventKind::PointerEnter,
                events::EventKind::PointerDown,
                events::EventKind::PointerClick,
                events::EventKind::BeginDrag,
                events::EventKind::Drop,
                events::EventKind::Scroll,
            ];
            let candidate = |node: u32, within: &dyn Fn(u32) -> bool| {
                // An object that draws nothing takes what it handles itself.
                let takes = components
                    .raycast_target(node)
                    .unwrap_or_else(|| pointer_kinds.iter().any(|&kind| handles(node, kind)));
                if !takes {
                    return false;
                }
                let mut parent = events::EventScene::parent(&scene, node);
                for _ in 0..64 {
                    let Some(id) = parent else { break };
                    if components.clips(id) && !within(id) {
                        return false;
                    }
                    parent = events::EventScene::parent(&scene, id);
                }
                true
            };
            let mut hit = None;
            if pointer.inside && !canvases.is_empty() {
                hit = self
                    .stage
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
                            let index = self.stage.index.get(&canvas);
                            let Some(world) = index.map(|&at| self.stage.world_of(at)) else {
                                continue;
                            };
                            if let Some(found) = self
                                .stage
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
            // An open list is over everything.
            let widgets = &self.stage.widgets;
            let over = pointer
                .inside
                .then(|| widgets.over_list(components, &self.stage.ui_layout, pointer.position));
            let over = over.flatten().map(|node| (node, 0.0));
            runtime.set_ui_hit(over.or(hit), canvases);
        }
        // Presses count once per sampled input, however many steps run.
        let fresh = input.is_some_and(|input| self.event_input_tick != Some(input.tick()));
        self.event_input_tick = input.map(|input| input.tick());
        // Menus go by the actions of the project, and by the arrows and
        // Enter whatever these are.
        let menu = self.stage.bindings.as_ref().map(|own| own.menu());
        let module = runtime.components().input_modules.values().next();
        let module = module.cloned().unwrap_or_default();
        let devices = &self.stage.devices;
        let key = |name: &str| stage::has_key(&devices.keys, name);
        let tapped = |name: &str| stage::has_key(&devices.keys_down, name);
        let along = |less: &str, more: &str| {
            let on = |name: &str| f32::from(u8::from(key(name) || tapped(name)));
            on(more) - on(less)
        };
        let actions = |name: &str| {
            let value = menu.or(input).and_then(|input| input.action(name).ok());
            let (mut value, mut pressed) =
                value.map_or((0.0, false), |value| (value.value, value.pressed && fresh));
            if menu.is_some() {
                if name == module.horizontal {
                    value += along("Left", "Right");
                }
                if name == module.vertical {
                    value += along("Up", "Down");
                }
                pressed |= name == module.submit && tapped("Enter");
            }
            Some((value.clamp(-1.0, 1.0), pressed))
        };
        // An open dropdown's list takes the next press.
        let pointer = *runtime.pointer();
        let pressed = runtime.press_waits();
        let mut swallowed = false;
        if let Some(components) = &self.stage.ui {
            if pressed && self.stage.widgets.open_dropdown.is_some() {
                swallowed = self.stage.widgets.dropdown_click(
                    components,
                    &self.stage.ui_layout,
                    pointer.position,
                );
            }
            let (widgets, layout) = (&mut self.stage.widgets, &self.stage.ui_layout);
            if widgets.open_dropdown.is_some() {
                let over = widgets.over_list(components, layout, pointer.position);
                let lines = over.map_or(0.0, |_| runtime.take_scroll());
                let held = (pointer.buttons[0] || pressed).then_some(pointer.position);
                widgets.scroll_list(components, layout, lines, held);
            }
        }
        let scene = StageEvents {
            stage: &self.stage,
            bounds: &self.event_bounds,
        };
        let dispatches = runtime.step(FIXED_DT as f32, &scene, raycast, handles, actions);
        let mut calls = Vec::new();
        if let Some(components) = &self.stage.ui {
            for dispatch in &dispatches {
                let press = matches!(
                    dispatch.data.kind,
                    events::EventKind::PointerDown | events::EventKind::PointerClick
                );
                if swallowed && press {
                    continue;
                }
                self.stage.widgets.event(
                    components,
                    &self.stage.ui_layout,
                    dispatch.node,
                    &dispatch.data,
                );
            }
            // Keys and gamepads: from control to control. A script that
            // takes the moves goes its own way.
            if let Some((node, direction)) = runtime.take_move() {
                let widgets = &mut self.stage.widgets;
                if widgets.focused.is_none()
                    && !widgets.nudge(components, &self.stage.ui_layout, node, direction)
                {
                    let layout = &self.stage.ui_layout;
                    if let Some(next) = widgets.next_control(components, layout, node, direction) {
                        runtime.request_select(Some(next));
                    }
                }
            }
            self.stage.widgets.selected = runtime.selected();
            // A press away from a focused field ends its editing.
            if pressed
                && self.stage.widgets.focused.is_some()
                && !dispatches.iter().any(|dispatch| {
                    Some(dispatch.node) == self.stage.widgets.focused
                        && dispatch.data.kind == events::EventKind::PointerDown
                })
            {
                self.stage.widgets.end_edit(components);
            }
            for call in self.stage.widgets.take_calls() {
                calls.push(behaviors::ScriptCall {
                    node: call.node,
                    function: call.function,
                    argument: match call.value {
                        ui_widgets::WidgetValue::None => behaviors::CallArgument::Id(call.source),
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
                        self.stage.animators.apply(&animators::AnimationRequest {
                            node: target,
                            action: animators::AnimationAction::Play(entry.argument.clone()),
                        });
                        animated = true;
                    }
                    TriggerAction::Destroy => {
                        if let Some(index) = self.stage.live(target) {
                            // Scripts hear about it in their own phase.
                            match &self.behaviors {
                                Some(behaviors) => behaviors.destroy_later(target),
                                None => self.stage.destroy(index)?,
                            }
                        }
                    }
                    TriggerAction::Select => runtime.request_select(Some(target)),
                }
            }
        }
        runtime.put_triggers(triggers);
        self.events = Some(runtime);
        if animated {
            self.stage.refresh_animated();
        }
        Ok(calls)
    }

    /// World matrices of the listed authored nodes, computed once (unknown
    /// nodes and objects out of the game are left out).
    pub fn node_worlds(&self, nodes: impl IntoIterator<Item = u32>) -> Vec<(u32, Mat4)> {
        let worlds = self.stage.shown();
        nodes
            .into_iter()
            .filter_map(|node| Some((node, *worlds.get(self.stage.live(node)?)?)))
            .collect()
    }

    /// Whether frames show objects on their way between two ticks
    /// ([`Self::frame`]). Off at first, as checks want it.
    pub fn set_smooth(&mut self, on: bool) {
        self.stage.smooth.on = on;
        self.stage.forget_shown();
        self.stage.remember();
        // Nothing is on its way yet.
        self.stage.remember();
    }

    /// A frame comes, `share` of a tick after the last one and `dt` seconds
    /// after the frame before: run `frame_update` of the scripts and work
    /// out where everything is seen.
    pub fn frame(&mut self, share: f32, dt: f32) -> Result<()> {
        self.frame_sampled(share, dt, None)
    }

    /// [`Self::frame`] with the actions as of this frame.
    pub fn frame_sampled(
        &mut self,
        share: f32,
        dt: f32,
        input: Option<&axiom_input::InputState>,
    ) -> Result<()> {
        self.stage.players.sample_frame();
        self.stage.begin_frame(share);
        let mut result = Ok(());
        let dt = dt * self.stage.time_scale;
        let (mut ran, over) = (false, self.won());
        if let (Some(behaviors), true) = (&mut self.behaviors, dt > 0.0 && !over) {
            if behaviors.has_frames() {
                ran = true;
                // Without smoothing the matrices of the tick are held.
                self.stage.held = None;
                result = behaviors.frame(&mut self.stage, dt, input);
            }
        }
        self.stage.devices.frame = Default::default();
        let moved = self.stage.end_frame();
        if ran || moved {
            // What is shown was worked out with the changes.
            let shown = self.stage.is_shown();
            self.stage.hold(None);
            self.stage.set_shown(shown);
        }
        result
    }

    /// What the host shows (its view and projection): characters outside of
    /// it are not made to move smoothly between the ticks. None: anything may
    /// be seen.
    pub fn set_view(&mut self, view_projection: Option<Mat4>) {
        self.stage.smooth.view = view_projection.filter(Mat4::is_finite);
    }

    /// How far scripts have moved the whole world since the start
    /// (`ctx.shift_world`): hosts move what they keep of it along.
    pub fn world_shift(&self) -> Vec3 {
        self.stage.shifted_total
    }

    /// Seconds of the game as the last frame shows it, for shaders.
    pub fn shown_time(&self) -> f64 {
        if !self.stage.smooth.on {
            return self.stage.time;
        }
        let behind =
            f64::from(1.0 - self.stage.smooth.share) * FIXED_DT * f64::from(self.stage.time_scale);
        (self.stage.time - behind).max(0.0)
    }

    /// The numbers scripts give all shaders of the project
    /// (`ctx.game_values`).
    pub fn fog(&self) -> axiom_core::fog::Fog {
        self.stage.fog
    }

    pub fn game_values(&self) -> [f32; 16] {
        self.stage.game_values
    }

    /// The current world matrix of an object in the game.
    pub fn node_world(&self, node: u32) -> Option<Mat4> {
        self.stage.shown().get(self.stage.live(node)?).copied()
    }

    /// [`Self::node_world`] for many objects: all are looked up once.
    pub fn places(&self) -> Places<'_> {
        Places {
            stage: &self.stage,
            matrices: self.stage.shown(),
        }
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
            up: matrix.y_axis.truncate().normalize_or(Vec3::Y).to_array(),
            ..*camera
        };
        if direction != Vec3::ZERO && followed.view_projection(1.0).is_ok() {
            *camera = followed;
        }
    }

    /// Another state of a controller: Animators led by it stay in the states
    /// of the same names, and their parameters keep what they have.
    pub fn replace_controller(
        &mut self,
        path: &str,
        graph: &std::sync::Arc<axiom_animation::controller::Controller>,
    ) {
        self.stage.animators.replace_controller(path, graph);
    }

    /// What the controller of an object does.
    pub fn machine_view(&self, node: u32) -> Option<animator_machine::MachineView> {
        self.stage.animators.machine_view(node)
    }

    pub fn set_animation_parameter(&mut self, node: u32, name: &str, value: f32) -> bool {
        self.stage.animators.set_parameter(node, name, value)
    }

    /// Another state of an animation clip: Animators that play it go on
    /// from where they are.
    pub fn replace_clip(
        &mut self,
        path: &str,
        clip: &std::sync::Arc<axiom_animation::model::ModelClip>,
    ) {
        self.stage.animators.replace_clip(path, clip);
        if let Some(behaviors) = &self.behaviors {
            behaviors.replace_clip(path, clip);
        }
    }

    /// Move an authored object while the game runs, like editing its
    /// Transform in Unity's Play mode: `local` is its new transform relative
    /// to its parent (the scene's local transform). A script's pose and a
    /// physics body follow (the body keeps its velocity); children follow
    /// their parent. Animation, NavMesh Agents and constraints that drive
    /// the object still override it, as in Unity.
    pub fn place_node(&mut self, node: u32, local: Mat4) -> Result<()> {
        stage::check_matrix(local)?;
        let index = *self
            .stage
            .index
            .get(&node)
            .ok_or_else(|| Error(format!("object {node} is not in the game")))?;
        let world = match self.stage.objects[index].parent {
            Some(parent) => self.stage.world_of(parent) * local,
            None => local,
        };
        self.stage.set_world(index, world)?;
        // The scene was edited: a restart begins here too.
        let object = &mut self.stage.objects[index];
        object.authored.local = object.local;
        object.authored.matrix = object.matrix;
        self.stage.hold(None);
        Ok(())
    }

    /// Resolve render transforms from live physics rather than rewriting the scene file.
    pub fn render_objects(&self) -> impl Iterator<Item = RenderObject<'_>> {
        let shown = self.shown_objects();
        let authored = (0..shown.len()).filter_map(move |at| shown.get(at));
        authored.chain(self.spawned_objects())
    }

    /// The objects of the scene by number, for hosts that look at them on
    /// several cores; [`Self::spawned_objects`] has the others.
    pub fn shown_objects(&self) -> ShownObjects<'_> {
        let looks = &self.stage.looks;
        ShownObjects {
            game: self,
            bodies: self
                .stage
                .world
                .components()
                .column::<Body3d>(BODY_COMPONENT)
                .expect("initialized physics"),
            worlds: self.stage.shown(),
            awake: self.stage.awake(),
            ticked: std::sync::OnceLock::new(),
            hidden: self.timeline_hidden(),
            fronts: looks.values().any(|look| look.front),
            bare: !self.stage.runtime_meshes.is_empty()
                || looks.values().any(|look| look.model.is_some()),
        }
    }

    /// Entities native code made without an object of the scene.
    pub fn spawned_objects(&self) -> impl Iterator<Item = RenderObject<'_>> {
        let bodies = self
            .stage
            .world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .expect("initialized physics");
        self.stage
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
                    place: None,
                    node: 0,
                    entity,
                    asset: visual.asset.as_deref(),
                    matrix,
                    tint: visual.tint,
                    mesh: None,
                    model: None,
                    material: None,
                    opacity: 1.0,
                    values: [0.0; 4],
                    glow: None,
                    front: false,
                })
            })
    }
}

/// See [`Game::shown_objects`].
pub struct ShownObjects<'a> {
    game: &'a Game,
    bodies: &'a axiom_runtime::Column<Body3d>,
    worlds: stage::Matrices,
    awake: std::sync::Arc<Vec<usize>>,
    /// Few ask where the simulation has them.
    ticked: std::sync::OnceLock<stage::Matrices>,
    hidden: BTreeSet<usize>,
    fronts: bool,
    /// Whether scripts gave objects without a mesh one.
    bare: bool,
}

impl<'a> ShownObjects<'a> {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.awake.len()
    }

    /// None: it does not show.
    pub fn get(&self, at: usize) -> Option<RenderObject<'a>> {
        let index = *self.awake.get(at)?;
        let stage = &self.game.stage;
        let object = &stage.objects[index];
        // Bones and other empty objects are most of a crowd.
        if object.asset.is_none()
            && !object.pickup
            && !object.render_proxy
            && !self.bare
            && self.bodies.get(object.entity).is_none()
        {
            return None;
        }
        let matrix = *self.worlds.get(index)?;
        let look = stage.looks.get(&object.node);
        if !stage.world.contains(object.entity)
            || look.is_some_and(|look| look.hidden)
            || self.hidden.contains(&index)
            || object.extra_of.is_some()
        {
            return None;
        }
        let mesh = stage.runtime_meshes.get(&object.node);
        let model = look.and_then(|look| look.model.as_deref());
        let body = self.bodies.get(object.entity);
        if body.is_none()
            && object.asset.is_none()
            && mesh.is_none()
            && model.is_none()
            && !object.pickup
            && !object.render_proxy
        {
            return None;
        }
        // A collider-only node renders as its collider box.
        let matrix = match body {
            Some(body)
                if object.asset.is_none()
                    && mesh.is_none()
                    && model.is_none()
                    && matches!(body.shape, ColliderShape::Box | ColliderShape::Sphere) =>
            {
                let boxed = Mat4::from_scale_rotation_translation(
                    Vec3::from_array(body.half_extents) * 2.0,
                    body.orientation(),
                    Vec3::from_array(body.position),
                );
                let ticked: &stage::Matrices = self.ticked.get_or_init(|| stage.matrices());
                match ticked[index] == matrix {
                    true => boxed,
                    false => matrix * ticked[index].inverse() * boxed,
                }
            }
            _ => matrix,
        };
        let mut tint = if self.game.native_mode {
            [1.0; 4]
        } else if object.entity == self.game.player {
            [0.08, 0.65, 0.9, 1.0]
        } else if object.pickup {
            [1.0, 0.82, 0.18, 1.0]
        } else if body.is_some_and(|body| body.inverse_mass == 0.0) {
            [0.15, 0.2, 0.28, 1.0]
        } else {
            [1.0; 4]
        };
        if let Some(color) = look.and_then(|look| look.color) {
            for (value, factor) in tint.iter_mut().zip(color) {
                *value *= factor;
            }
        }
        Some(RenderObject {
            node: object.node,
            place: Some(index),
            entity: object.entity,
            asset: object.asset.as_deref(),
            matrix,
            tint,
            mesh,
            model,
            material: look.and_then(|look| look.material.as_deref()),
            opacity: look.and_then(|look| look.opacity).unwrap_or(1.0),
            values: look.map_or([0.0; 4], |look| look.values),
            glow: look.and_then(|look| look.glow),
            front: self.fronts && stage.in_front(index),
        })
    }
}

#[cfg(test)]
mod animation_tests;
#[cfg(test)]
mod compound_tests;
#[cfg(test)]
mod script_mesh_tests;
#[cfg(all(test, feature = "modules"))]
mod script_module_tests;
#[cfg(test)]
mod script_tests;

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
            let object = game.stage.objects.iter().find(|o| o.node == node).unwrap();
            game.stage
                .world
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
        let cameras = BTreeMap::from([(1, (60.0, None))]);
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
    fn a_broken_body_is_stopped_and_named_and_the_game_goes_on() {
        let node = |id: u32, name: &str| Node {
            id,
            name: name.into(),
            parent: None,
            transform: Transform {
                translation: [id as f32 * 4.0, 5.0, 0.0],
                ..Transform::default()
            },
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, "Bad crate"), node(2, "Good crate")],
        })
        .unwrap();
        let falling = |node: u32| BodySpec {
            node,
            half_extents: [0.5; 3],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: true,
            physics: Default::default(),
            collider: Default::default(),
        };
        let bodies = vec![falling(1), falling(2)];
        let mut game = Game::new(&scene, &Rules::native(bodies)).unwrap();
        let speed = |game: &Game, node: u32| {
            let entity = game.stage.entities[&node];
            let bodies = game.world().components().column::<Body3d>(BODY_COMPONENT);
            bodies.unwrap().get(entity).unwrap().velocity[1]
        };
        for _ in 0..3 {
            let entity = game.stage.entities[&1];
            let bodies = game
                .stage
                .world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT);
            bodies.unwrap().get_mut(entity).unwrap().position[0] = f32::NAN;
            game.advance_world(Vec2::ZERO, None).unwrap();
        }
        assert_eq!(speed(&game, 1), 0.0);
        assert!(speed(&game, 2) < -0.4);
        let logs = game.drain_script_logs();
        assert_eq!(logs.len(), 1, "told once: {logs:?}");
        assert_eq!(logs[0].kind, behaviors::LogKind::Error);
        assert!(logs[0].text.contains("Bad crate"), "{logs:?}");
        assert!(game.drain_script_logs().is_empty());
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
        for (index, world) in game.stage.world_matrices().into_iter().enumerate() {
            assert_eq!(game.stage.world_of(index), world);
        }
    }

    #[test]
    fn camera_videos_show_from_play_to_stop_while_their_object_is_on() {
        let node = |id: u32| Node {
            id,
            name: format!("N{id}"),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1), node(2)],
        })
        .unwrap();
        let mut components = effects::EffectComponents::default();
        for (id, awake) in [(1, false), (2, true)] {
            let settings = serde_json::json!({"clip": "Video/a.gif", "play_on_awake": awake,
                "looping": false, "render_mode": "camera_near_plane"});
            components
                .set(id, effects::EffectKind::Video, Some(Some(settings)))
                .unwrap();
        }
        let script = ScriptSource {
            node: 1,
            path: "Scripts/Film.rhai".into(),
            source: "fn update(ctx) {
                if ctx.frame == 3 { ctx.play_video = true; }
                if ctx.frame == 6 { ctx.pause_video = true; }
                if ctx.frame == 9 { ctx.stop_video = true; }
                if ctx.frame == 12 { ctx.play_video = true; }
                if ctx.frame == 15 { ctx.active = false; }
            }"
            .into(),
            ..Default::default()
        };
        let lengths = BTreeMap::from([("Video/a.gif".to_owned(), 0.1)]);
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_media(&components, &lengths)?;
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        assert!(!game.shows_video(1) && !game.shows_video(9));
        let mut shown = String::new();
        for _ in 1..=18 {
            game.step(Input::default()).unwrap();
            shown.push(if game.shows_video(1) { '+' } else { '.' });
            // Played at the start: its last frame stays at the end.
            assert!(game.shows_video(2));
        }
        // Not before play, on pause too, not after stop, not when off.
        assert_eq!(shown, "..++++++...+++....");
        game.reset().unwrap();
        assert!(!game.shows_video(1) && game.shows_video(2));
    }

    #[test]
    fn text_meshes_and_ui_documents_live_with_their_objects() {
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
        let mut components = effects::EffectComponents::default();
        let mut set = |id, kind, value| components.set(id, kind, Some(Some(value))).unwrap();
        set(
            1,
            effects::EffectKind::TextMesh,
            serde_json::json!({"text": "Door"}),
        );
        set(
            2,
            effects::EffectKind::UiDocument,
            serde_json::json!({"source": "UI/Menu.uxml"}),
        );
        let script = ScriptSource {
            node: 1,
            path: "Scripts/Sign.rhai".into(),
            source: "fn update(ctx) { ctx.text = ctx.text + 1; \
                     if ctx.text == \"Door11\" { let menu = ctx.find(\"N2\"); menu.active = false; } }"
                .into(),
            ..Default::default()
        };
        let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_media(&components, &BTreeMap::new())?;
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        assert_eq!((game.text_mesh(1), game.text_mesh(2)), (Some("Door"), None));
        // An object without a mesh shows its document.
        assert!(game.shows_ui_document(2) && !game.shows_ui_document(9));
        game.step(Input::default()).unwrap();
        assert_eq!(game.text_mesh(1), Some("Door1"));
        game.step(Input::default()).unwrap();
        assert!(!game.shows_ui_document(2));
        game.reset().unwrap();
        assert_eq!(game.text_mesh(1), Some("Door"));
        assert!(game.shows_ui_document(2));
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
    fn agents_keep_the_centre_of_their_colliders() {
        use navigation::{NavComponents, NavMeshAgentSettings, NavSolid};
        let node = |id: u32, parent: Option<u32>, translation: [f32; 3]| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: None,
        };
        // 1 stands alone, 3 is a child of 2: both have their pivot at the
        // feet and a capsule one metre up and a little aside.
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, [-4.0, 0.0, 0.0]),
                node(2, None, [0.0, 0.0, 2.0]),
                node(3, Some(2), [-4.0, 0.0, 0.0]),
            ],
        })
        .unwrap();
        for (shape, half_extents) in [
            (ColliderShape::Capsule, [0.4, 0.9, 0.4]),
            (ColliderShape::Sphere, [0.4; 3]),
        ] {
            let body = |node| BodySpec {
                node,
                half_extents,
                shape,
                collider: ColliderExtra {
                    center: [0.0, 1.0, 0.3],
                    ..Default::default()
                },
                physics: Default::default(),
                collision: CollisionFilter::default(),
                dynamic: false,
            };
            let rules = Rules::physics_only(vec![body(1), body(3)]);
            let mut components = NavComponents::default();
            for id in [1, 3] {
                components
                    .agents
                    .insert(id, NavMeshAgentSettings::default());
            }
            let ground = NavSolid::Box {
                center: Vec3::new(0.0, -0.5, 0.0),
                axes: [Vec3::X * 8.0, Vec3::Y * 0.5, Vec3::Z * 8.0],
            };
            let script = |node: u32, z: f32| ScriptSource {
                node,
                path: "Scripts/walker.rhai".into(),
                source: format!("fn start(ctx) {{ ctx.destination = vec3(4.0, 0.0, {z:?}); }}"),
                ..Default::default()
            };
            let scripts = [script(1, 0.0), script(3, 2.0)];
            let mut game = Game::with_setup(&scene, &rules, |setup| {
                setup.set_behaviors(&scripts)?;
                setup.set_navigation(components.clone(), &[ground])
            })
            .unwrap();
            for _ in 0..90 {
                game.step(Input::default()).unwrap();
            }
            for id in [1, 3] {
                let world = game.node_world(id).unwrap();
                let at = world.w_axis.truncate();
                assert!(at.x > -3.5 && at.y.abs() < 1e-3, "{id} walks: {at}");
                let entity = game.entity_for_node(id).unwrap();
                let body: &Body3d = game
                    .world()
                    .components()
                    .column(BODY_COMPONENT)
                    .unwrap()
                    .get(entity)
                    .unwrap();
                // Turned to +X with the agent, not left at its feet.
                let centre = world.transform_point3(Vec3::new(0.0, 1.0, 0.3));
                assert!(
                    Vec3::from_array(body.position).distance(centre) < 1e-3,
                    "{shape:?} {id}: {:?}, not {centre}",
                    body.position
                );
            }
        }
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

    /// A window over a button keeps clicks from it, and from the world.
    #[test]
    fn what_is_drawn_on_top_takes_the_click() {
        use events::{EventComponentKind, PointerInput, ViewCamera};
        use serde_json::json;
        use ui::UiComponentKind as Kind;
        // A canvas, a button with a text, a picture over it, a mask with a
        // button beyond its edge, and a cube behind everything.
        let parents = [None, Some(1), Some(2), Some(1), Some(1), Some(5), None];
        let nodes = parents.iter().enumerate().map(|(at, parent)| Node {
            id: at as u32 + 1,
            name: format!("N{}", at + 1),
            parent: *parent,
            transform: Transform::default(),
            asset: None,
        });
        let scene = Scene::new(Document {
            version: 1,
            nodes: nodes.collect(),
        })
        .unwrap();
        // Where it is clicked, with these changes, and who hears of it.
        let click = |world: bool, x: f32, changes: &[(u32, Kind, serde_json::Value)]| {
            let mut ui = ui::UiComponents::default();
            let mut set = |id: u32, kind: Kind, value: serde_json::Value| {
                ui.set(id, kind, Some(Some(value))).unwrap();
            };
            let rect = |x: f32, w: f32| json!({"anchored_position": [x, 0], "size_delta": [w, 80]});
            set(1, Kind::Canvas, json!({}));
            if world {
                set(1, Kind::Canvas, json!({"render_mode": "world_space"}));
                set(1, Kind::RectTransform, json!({"size_delta": [800, 600]}));
            }
            set(2, Kind::RectTransform, rect(0.0, 200.0));
            set(2, Kind::Image, json!({}));
            set(2, Kind::Button, json!({}));
            set(3, Kind::RectTransform, rect(0.0, 200.0));
            set(3, Kind::Text, json!({"text": "Go"}));
            set(4, Kind::RectTransform, rect(50.0, 100.0));
            set(4, Kind::Image, json!({}));
            set(5, Kind::RectTransform, rect(300.0, 100.0));
            set(5, Kind::RectMask2d, json!({}));
            set(6, Kind::RectTransform, rect(0.0, 180.0));
            set(6, Kind::Image, json!({}));
            set(6, Kind::Button, json!({}));
            for (id, kind, value) in changes {
                set(*id, *kind, value.clone());
            }
            let mut events = events::EventComponents::default();
            for (id, kind) in [
                (7, EventComponentKind::EventSystem),
                (7, EventComponentKind::InputModule),
                (1, EventComponentKind::GraphicRaycaster),
            ] {
                events.set(id, kind, Some(None)).unwrap();
            }
            let script = |node: u32| ScriptSource {
                node,
                path: "S.rhai".into(),
                source: "fn on_pointer_click(ctx, event) { ctx.state.clicked = true; }".into(),
                ..Default::default()
            };
            let mut game = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
                setup.set_behaviors(&[script(2), script(6)])?;
                setup.set_ui(ui.clone())?;
                setup.set_events(events.clone(), BTreeMap::new(), BTreeMap::new())
            })
            .unwrap();
            for down in [false, true, false, false] {
                game.set_pointer(PointerInput {
                    position: [x, 300.0],
                    size: [800.0, 600.0],
                    inside: true,
                    buttons: [down, false, false],
                    // The canvas is as large as the view of this camera.
                    camera: world.then_some(ViewCamera {
                        eye: [0.0, 0.0, 300.0],
                        target: [0.0; 3],
                        fov_degrees: 90.0,
                        up: [0.0, 1.0, 0.0],
                        orthographic: None,
                    }),
                    ..PointerInput::default()
                });
                game.step(Input::default()).unwrap();
            }
            let heard = game.behaviors.as_ref().unwrap().instances.iter();
            let heard = heard.filter(|own| own.state.contains_key("clicked"));
            let heard: Vec<u32> = heard.map(|own| own.node).collect();
            (heard, game.event_status().unwrap().hovered)
        };
        let off = json!({"raycast_target": false});
        for world in [false, true] {
            // Through its text; not through the picture, which eats it.
            assert_eq!(click(world, 340.0, &[]), (vec![2], Some(3)), "{world}");
            assert_eq!(click(world, 450.0, &[]), (vec![], Some(4)), "{world}");
            // Pictures and whole groups let it through when told so.
            let lets = [(4, Kind::Image, off.clone())];
            assert_eq!(click(world, 450.0, &lets).0, [2], "{world}");
            let group = [(4, Kind::CanvasGroup, json!({"blocks_raycasts": false}))];
            assert_eq!(click(world, 450.0, &group).0, [2], "{world}");
            // A button that is drawn but takes nothing.
            let mute = [(2, Kind::Image, off.clone()), (3, Kind::Text, off.clone())];
            assert_eq!(click(world, 340.0, &mute), (vec![], None), "{world}");
            // Inside of the mask and beyond it.
            assert_eq!(click(world, 700.0, &[]).0, [6], "{world}");
            assert_eq!(click(world, 640.0, &[]), (vec![], None), "{world}");
        }
    }

    /// A first person game: the camera is inside the player's capsule.
    #[test]
    fn the_mouse_reaches_ui_and_objects_from_inside_the_player() {
        use events::{EventComponentKind, PointerInput, ViewCamera};
        use ui::UiComponentKind;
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
                node(1, None, [0.0, 1.0, 0.0]),
                node(2, Some(1), [0.0, 0.6, 0.0]),
                node(3, None, [0.0, 1.6, -4.0]),
                node(4, None, [0.0; 3]),
                node(5, Some(4), [0.0; 3]),
                node(6, None, [0.0; 3]),
            ],
        })
        .unwrap();
        let target = BodySpec {
            node: 3,
            half_extents: [1.5, 1.5, 0.5],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
            physics: Default::default(),
            collider: Default::default(),
        };
        let script = |node: u32, source: &str| ScriptSource {
            node,
            path: format!("Scripts/s{node}.rhai"),
            source: source.into(),
            ..Default::default()
        };
        let click =
            "fn on_pointer_click(ctx, event) { ctx.state.clicks = (ctx.state.clicks ?? 0) + 1; }";
        let scripts = [
            script(
                1,
                "fn update(ctx) { let hit = ctx.mouse_hit(); ctx.state.hit = if hit == () { -1 } else { hit.id };
                   ctx.state.all = ctx.raycast_all(ctx.position, vec3(0, 0, -1), 50).len; }",
            ),
            script(3, click),
            script(5, click),
        ];
        let mut ui = ui::UiComponents::default();
        ui.set(4, UiComponentKind::Canvas, Some(None)).unwrap();
        // A button 200 wide in the centre, before the object.
        let rect = serde_json::json!({"size_delta": [200, 80]});
        ui.set(5, UiComponentKind::RectTransform, Some(Some(rect)))
            .unwrap();
        let mut events = events::EventComponents::default();
        for (id, kind) in [
            (6, EventComponentKind::EventSystem),
            (6, EventComponentKind::InputModule),
            (4, EventComponentKind::GraphicRaycaster),
            (2, EventComponentKind::PhysicsRaycaster),
        ] {
            events.set(id, kind, Some(None)).unwrap();
        }
        let mut physics = crate::physics::PhysicsComponents::default();
        physics.character_controllers.insert(1, Default::default());
        let mut game = Game::with_setup(&scene, &Rules::physics_only(vec![target]), |setup| {
            setup.set_behaviors(&scripts)?;
            setup.set_ui(ui.clone())?;
            setup.set_physics(&physics, &BTreeMap::new(), Vec::new())?;
            setup.set_events(
                events.clone(),
                BTreeMap::from([(2, (60.0, None))]),
                BTreeMap::new(),
            )
        })
        .unwrap();
        let click_at = |game: &mut Game, x: f32| {
            for down in [false, true, false, false] {
                game.set_pointer(PointerInput {
                    position: [x, 300.0],
                    size: [800.0, 600.0],
                    inside: true,
                    buttons: [down, false, false],
                    camera: Some(ViewCamera {
                        eye: [0.0, 1.6, 0.0],
                        target: [0.0, 1.6, -1.0],
                        fov_degrees: 60.0,
                        up: [0.0, 1.0, 0.0],
                        orthographic: None,
                    }),
                    ..PointerInput::default()
                });
                game.step(Input::default()).unwrap();
            }
        };
        let state = |game: &Game, node: u32, key: &str| {
            let behaviors = game.behaviors.as_ref().unwrap();
            let script = behaviors
                .instances
                .iter()
                .find(|script| script.node == node);
            script.unwrap().state.get(key).and_then(|v| v.as_int().ok())
        };
        // The interface is before everything in the scene.
        click_at(&mut game, 400.0);
        assert_eq!(state(&game, 5, "clicks"), Some(1), "the button");
        assert_eq!(state(&game, 3, "clicks"), None);
        // Beside it: the object, not the player around the camera.
        click_at(&mut game, 540.0);
        assert_eq!(state(&game, 3, "clicks"), Some(1), "the object");
        assert_eq!(state(&game, 5, "clicks"), Some(1));
        assert_eq!(state(&game, 1, "hit"), Some(3));
        assert_eq!(state(&game, 1, "all"), Some(1));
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
            fields["offset"].clone().cast::<Vec3>(),
            Vec3::new(0.0, 2.0, 0.0)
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
                request(ParticleAction::Emit(40)),
                request(ParticleAction::Stop),
                request(ParticleAction::Play),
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
        let clip = |name: &str, z: f32| {
            std::sync::Arc::new(ModelClip {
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
                avatar: None,
                ..Default::default()
            })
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
        let with = |source: &str| {
            let script = ScriptSource {
                source: source.into(),
                ..script.clone()
            };
            Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
                setup.set_animators(&components, &clips)?;
                setup.set_behaviors(std::slice::from_ref(&script))
            })
            .unwrap()
        };
        // Within half a second: the hips are behind the clip until then.
        let mut game = with("fn update(ctx) { ctx.play_animation(\"Run\", 0.5); }");
        for (steps, share) in [(15, 0.5), (45, 1.0)] {
            for _ in 0..steps {
                game.step(Input::default()).unwrap();
            }
            let time = game.animator_status(1).unwrap().time;
            let hips = game.node_world(2).unwrap().w_axis.z;
            assert!((hips - 2.0 * time * share).abs() < 0.1, "{hips} at {time}");
        }
        for wrong in [
            "fn update(ctx) { ctx.play_animation = 5; }",
            "fn update(ctx) { ctx.play_animation(\"Run\", -1); }",
            "fn update(ctx) { ctx.play_animation(\"Run\", \"soon\"); }",
        ] {
            assert!(with(wrong).step(Input::default()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_failing_script_is_switched_off_and_the_game_goes_on() {
        use behaviors::LogKind;
        let node = |id: u32| {
            serde_json::json!({"id": id, "name": format!("N{id}"),
                "transform": axiom_scene::Transform::default()})
        };
        let scene = serde_json::json!({"version": 1, "nodes": [node(1), node(2), node(3)]});
        let scene = Scene::new(serde_json::from_value(scene).unwrap()).unwrap();
        let script = |node: u32, name: &str, source: &str| ScriptSource {
            node,
            path: format!("Scripts/{name}.rhai"),
            source: source.into(),
            ..Default::default()
        };
        let play = |scripts: &[ScriptSource], ticks: usize| {
            let rules = Rules::physics_only(Vec::new());
            let mut game =
                Game::with_setup(&scene, &rules, |setup| setup.set_behaviors(scripts)).unwrap();
            game.set_script_errors_stop(false);
            for _ in 0..ticks {
                game.step(Input::default()).unwrap();
            }
            game
        };
        let x = |game: &Game, node: u32| game.node_world(node).unwrap().w_axis.x;
        let faults = |game: &Game| {
            let logs = game.drain_script_logs();
            let faults: Vec<_> = logs
                .into_iter()
                .filter(|line| line.kind == LogKind::Fault)
                .map(|line| (line.path, line.line, line.text))
                .collect();
            faults
        };
        let walker = script(2, "Walker", "fn update(ctx) { ctx.x += 1.0; }");
        let broken = script(
            1,
            "Broken",
            "fn start(ctx) { ctx.every(0.01, \"tick\"); }\nfn tick(ctx) { ctx.y += 1.0; }\n\
             fn update(ctx) {\n ctx.x += 1.0;\n if ctx.x > 2.5 { missing(); }\n}",
        );
        let game = play(&[broken.clone(), walker.clone()], 10);
        assert_eq!((x(&game, 1), x(&game, 2)), (3.0, 10.0));
        let y = game.node_world(1).unwrap().w_axis.y;
        assert!(y <= 3.0, "its timer stopped too: {y}");
        let logged = faults(&game);
        assert_eq!(logged.len(), 1, "{logged:?}");
        assert_eq!(logged[0].0, "Scripts/Broken.rhai");
        assert_eq!(logged[0].1, Some(5));
        assert!(logged[0].2.starts_with("Function not found: missing"));
        // Without it the step fails, for tests and the check of a build.
        let rules = Rules::physics_only(Vec::new());
        let mut strict = Game::with_setup(&scene, &rules, |setup| {
            setup.set_behaviors(std::slice::from_ref(&broken))
        })
        .unwrap();
        let failed = (0..10).any(|_| strict.step(Input::default()).is_err());
        assert!(failed);
        // The script that has the mistake goes, not the one calling it;
        // when it still calls, it goes next.
        let gun = script(3, "Gun", "fn fire(ctx) { nothing(); }");
        let hero = script(
            1,
            "Hero",
            "fn update(ctx) { ctx.x += 1.0; if ctx.x > 1.5 { 3.invoke(\"fire\"); } }",
        );
        let game = play(&[hero, gun, walker.clone()], 10);
        let logged = faults(&game);
        let paths: Vec<&str> = logged.iter().map(|(path, _, _)| path.as_str()).collect();
        assert_eq!(paths, ["Scripts/Gun.rhai", "Scripts/Hero.rhai"]);
        assert_eq!((x(&game, 1), x(&game, 2)), (3.0, 10.0));
        // A caught error is no failure, and an endless loop is one.
        let careful = script(
            1,
            "Careful",
            "fn update(ctx) { try { 3.invoke(\"fire\"); } catch { } ctx.x += 1.0; }",
        );
        let gun = script(
            3,
            "Gun",
            "fn fire(ctx) { nothing(); }\nfn update(ctx) { loop { } }",
        );
        let mut game = play(&[careful, gun, walker], 10);
        assert_eq!((x(&game, 1), x(&game, 2)), (10.0, 10.0));
        assert_eq!(faults(&game).len(), 1);
        // Started again, it gets another chance.
        game.reset().unwrap();
        game.step(Input::default()).unwrap();
        assert_eq!(faults(&game).len(), 1);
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
