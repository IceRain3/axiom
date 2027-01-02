//! Versioned authoring snapshot. Asset bytes remain in an explicit host root.
#![forbid(unsafe_code)]

mod animators;
mod audio;
mod audio_effects;
mod cameras;
mod check;
mod clipboard;
mod colliders;
mod components;
mod covered;
mod data_assets;
mod deletion;
mod effects;
mod events;
mod extras;
mod glued;
mod lighting;
mod lights;
mod limited;
mod lost;
mod materials;
mod navigation;
mod overrides;
mod parenting;
mod particles;
mod physics;
mod play;
mod prefab;
mod resources;
mod scripts;
mod settings;
mod supply;
pub use animators::{
    clip_avatar, load_avatar, load_clip, load_controller, AnimatorSettings, Animators,
    MAX_ANIMATORS,
};
pub use audio::{
    check_audio_path, AudioSourceSettings, AudioSources, AUDIO_EXTENSIONS, MAX_AUDIO_SOURCES,
};
pub use audio_effects::{
    AudioEffectSettings, AudioEffects, ChorusFilter, DistortionFilter, EchoFilter, PassFilter,
    ReverbFilter, ReverbZone, AUDIO_EFFECT_KINDS, MAX_AUDIO_EFFECT_OBJECTS,
};
pub use axiom_assets::surfaces::is_material_file;
pub use axiom_game::constraints::{
    ConstraintComponents, ConstraintKind, ConstraintSettings, ConstraintSource, WorldUp,
};
pub use axiom_game::effects::{
    BillboardSettings, Blend as EffectBlend, EffectComponents, EffectKind, ForceFieldSettings,
    GridSettings, HaloSettings, LensFlareSettings, LineSettings, ProjectorSettings,
    SpriteMaskSettings, SpriteShapeSettings, TerrainSettings, TerrainSource, TrailSettings,
    VisualEffectSettings, VolumeSettings, WindZoneSettings,
};
pub use axiom_game::events::{
    EventComponentKind, EventComponents, EventKind, EventSystemSettings, EventTriggerSettings,
    InputModuleSettings, TriggerAction, TriggerEntry,
};
pub use axiom_game::meshes::{
    MeshComponents, MeshRendererSettings, ShadowCasting, SkinQuality, SkinnedMeshRendererSettings,
};
pub use axiom_game::navigation::{
    BakeSettings, NavComponentKind, NavComponents, NavMesh, NavMeshAgentSettings,
    NavMeshObstacleSettings, NavSolid, ObstacleShape, OffMeshLinkSettings,
};
pub use axiom_game::physics::{
    ArticulationSettings, ArticulationType, Axis, CharacterControllerSettings, ClothPin,
    ClothSettings, ColliderExtra, ConstantForceSettings, Friction, JointSettings,
    PhysicsComponents, PhysicsKind, WheelSettings,
};
pub use axiom_game::players::{
    Behavior as PlayerBehavior, JoinBehavior, PlayerComponentKind, PlayerComponents,
    PlayerInputManagerSettings, PlayerInputSettings, Scheme as PlayerScheme,
};
pub use axiom_game::ui::{
    CanvasScalerSettings, CanvasSettings, RectTransformSettings, RenderMode,
    ScaleMode as UiScaleMode, UiComponentKind, UiComponents, UiLayout, UiNode,
};
pub use axiom_input::keys::{KEY_NAMES, PAD_NAMES};
pub use axiom_physics::joint3d::Motion;
pub use cameras::{CameraClear, CameraRig, CameraSettings};
pub use check::{scene_files, CheckMessage, SceneCheck, MAX_CHECK_SECONDS};
pub use clipboard::{ClipCollider, ClipObject, ObjectClip, PasteTarget, CLIP_VERSION};
pub use colliders::on_rigidbody;
pub use data_assets::{check_data_path, DataAsset, DATA_EXTENSION, MAX_DATA_BYTES};
pub use deletion::DeletionImpact;
pub use extras::{Extra, Repeatable, MAX_EXTRAS_PER_OBJECT};
pub use glued::GluedPath;
pub use lighting::LightingSettings;
pub use lights::{LightKind, LightSettings, Lights, ResolvedLights};
pub use lost::Lost;
pub use overrides::{Override, OverrideKind, PrefabLink};
pub use particles::{ParticleSettings, ParticleShape, Particles, MAX_PARTICLES, MAX_SYSTEMS};
pub use play::Playable;
pub use prefab::{check_prefab_path, Prefab, PREFAB_EXTENSION, PREFAB_VERSION};
pub use resources::{cache_folder, saves_file, scene_file};
pub use scripts::{object_ref, ScriptComponent};
pub use settings::{
    default_actions, BuildSettings, CompiledInput, InputAction, ProjectSettings, WindowSettings,
    SETTINGS_FILE,
};

use axiom_animation::{Clip, Player};
use axiom_assets::{surfaces::MaterialLibrary, AssetStore, MaterialSettings};
use axiom_core::{Error, Result};
use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Game, GameSetup, Rules,
};
use axiom_input::ActionMap;
use axiom_render::{
    environment::EnvironmentSettings, lighting::LightRig, postprocess::PostSettings,
};
use axiom_scene::{Document, Scene};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path};
use std::sync::Arc;

/// The biggest scene file: several times what a scene with the most objects
/// and a few components on each takes.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visual {
    pub materials: BTreeMap<String, MaterialSettings>,
    pub lighting: LightRig,
    pub post: PostSettings,
    pub environment: EnvironmentSettings,
    pub shadows: bool,
    pub local_enabled: bool,
    pub normal_mapping: bool,
    #[serde(default, skip_serializing_if = "axiom_core::fog::Fog::is_default")]
    pub fog: axiom_core::fog::Fog,
    /// Samples of each pixel at the edges; None: 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antialiasing: Option<u32>,
}

/// Smooth edges of scenes that say nothing.
pub const ANTIALIASING: u32 = 4;

impl Visual {
    pub fn samples(&self) -> u32 {
        self.antialiasing.unwrap_or(ANTIALIASING)
    }

    pub fn validate(&self, assets: &BTreeMap<String, bool>) -> Result<()> {
        self.lighting.validate()?;
        self.post.validate()?;
        self.environment.validate()?;
        if self.materials.len() != assets.len() {
            return Err(Error("visual state does not match loaded assets".into()));
        }
        for (path, material) in &self.materials {
            let normal = assets
                .get(path)
                .ok_or_else(|| Error(format!("unknown loaded asset: {path}")))?;
            material.validate(*normal)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub angle: f32,
    pub elevation: f32,
    pub distance: f32,
    pub culling: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            angle: 0.7,
            elevation: 0.48,
            distance: 19.0,
            culling: true,
        }
    }
}

impl View {
    fn validate(&self) -> Result<()> {
        if !(-1e6..=1e6).contains(&self.angle)
            || !(0.08..=1.45).contains(&self.elevation)
            || !(2.0..=100.0).contains(&self.distance)
        {
            return Err(Error("invalid project camera".into()));
        }
        Ok(())
    }
}

/// The version scene files are written in. In version 1 the sizes of texts
/// were those of whole lines.
pub const PROJECT_VERSION: u32 = 2;

fn present<S: serde::Serializer>(_: &u32, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_u32(PROJECT_VERSION)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(serialize_with = "present")]
    pub version: u32,
    pub scene: Document,
    pub high_id: u32,
    /// Explicit non-mesh authoring nodes, absent in legacy snapshots.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub empty_nodes: BTreeSet<u32>,
    /// Hidden nodes holding further components of objects that have several
    /// of a kind (see [`Repeatable`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extras: BTreeMap<u32, Extra>,
    #[serde(default, skip_serializing_if = "CameraRig::is_empty")]
    pub cameras: CameraRig,
    #[serde(default, skip_serializing_if = "Lights::is_empty")]
    pub lights: Lights,
    #[serde(default, skip_serializing_if = "AudioSources::is_empty")]
    pub audio: AudioSources,
    /// Audio Listener, Reverb Zone and audio filters by object.
    #[serde(default, skip_serializing_if = "AudioEffects::is_empty")]
    pub audio_effects: AudioEffects,
    #[serde(default, skip_serializing_if = "Particles::is_empty")]
    pub particles: Particles,
    /// Halo, Lens Flare, Line/Trail Renderer, Projector and Visual Effect
    /// components by object.
    #[serde(default, skip_serializing_if = "EffectComponents::is_empty")]
    pub effects: EffectComponents,
    /// Event System, Standalone Input Module, Physics/Graphic Raycasters
    /// and Event Triggers by object.
    #[serde(default, skip_serializing_if = "EventComponents::is_empty")]
    pub events: EventComponents,
    /// Player Inputs and the Player Input Manager by object.
    #[serde(default, skip_serializing_if = "PlayerComponents::is_empty")]
    pub players: PlayerComponents,
    /// Canvases, Rect Transforms and layout components by object.
    #[serde(default, skip_serializing_if = "UiComponents::is_empty")]
    pub ui: UiComponents,
    /// Mesh Renderer / Skinned Mesh Renderer settings and removed
    /// renderers by object (meshes are the nodes' assets).
    #[serde(default, skip_serializing_if = "MeshComponents::is_empty")]
    pub meshes: MeshComponents,
    /// NavMesh Agents, NavMesh Obstacles and Off Mesh Links by object.
    #[serde(default, skip_serializing_if = "NavComponents::is_empty")]
    pub navigation: NavComponents,
    /// Aim, Look At, Parent, Position, Rotation and Scale Constraints.
    #[serde(default, skip_serializing_if = "ConstraintComponents::is_empty")]
    pub constraints: ConstraintComponents,
    /// Joints, Articulation Bodies, Constant Forces, Character
    /// Controllers, Wheel Colliders and Cloth by object.
    #[serde(default, skip_serializing_if = "PhysicsComponents::is_empty")]
    pub physics: PhysicsComponents,
    #[serde(default, skip_serializing_if = "Animators::is_empty")]
    pub animators: Animators,
    /// Prefab instance roots and their `.aprefab` files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prefabs: BTreeMap<u32, String>,
    /// How each of them belongs to its file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prefab_links: BTreeMap<u32, PrefabLink>,
    /// Objects an editor put there to show the others, like the canvas under
    /// a lone button: tools do not list them. Never saved.
    #[serde(skip)]
    pub scaffold: BTreeSet<u32>,
    /// Objects switched off at the start (with their children).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub inactive: BTreeSet<u32>,
    /// Tags of objects (`ctx.find_tag`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<u32, String>,
    /// Prefab instances waiting out of the game; only in a project made by
    /// [`Project::for_play`], never saved.
    #[serde(skip)]
    pub pools: Vec<axiom_game::Pool>,
    /// Prefabs scripts name and how many of each the game prepares in the
    /// background once it runs; as `pools`, only in a project to play.
    #[serde(skip)]
    pub stock: Vec<(String, usize)>,
    /// Script components by object, in Inspector order.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "scripts::deserialize_scripts"
    )]
    pub scripts: BTreeMap<u32, Vec<ScriptComponent>>,
    #[serde(default, skip_serializing_if = "MaterialLibrary::is_empty")]
    pub surfaces: MaterialLibrary,
    pub visual: Visual,
    pub view: View,
    #[serde(default)]
    pub rules: Option<Rules>,
    #[serde(default)]
    pub animation: Option<Clip>,
    /// Persistent WASM plugin data blocks by plugin id: `{"schema": n,
    /// "value": ...}`. Kept verbatim when the plugin is not installed, so a
    /// project never loses another tool's data. Hosts exchange it with the
    /// engine through `wasm.data_import` / `wasm.data_export`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_data: BTreeMap<String, serde_json::Value>,
}

const MAX_PLUGIN_DATA_BLOCKS: usize = 256;

fn validate_plugin_data(blocks: &BTreeMap<String, serde_json::Value>) -> Result<()> {
    if blocks.len() > MAX_PLUGIN_DATA_BLOCKS {
        return Err(Error("too many plugin data blocks".into()));
    }
    for (id, block) in blocks {
        let valid_id = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        let valid_block = block.as_object().is_some_and(|object| {
            object.len() == 2
                && object.contains_key("value")
                && object
                    .get("schema")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|schema| schema > 0 && schema <= u32::MAX as u64)
        });
        if !valid_id || !valid_block {
            return Err(Error(format!(
                "invalid plugin data block {id:?}; expected {{\"schema\": positive integer, \"value\": any}}"
            )));
        }
    }
    Ok(())
}

impl Project {
    /// Construct a project from a scene and native rules, using decoded
    /// asset manifests as the initial material settings.
    /// A new scene with nothing in it: the sky lights it from all around and
    /// is seen in shiny things.
    pub fn new_scene(root: &Path) -> Result<Self> {
        let mut project = Self::from_scene(root, &Scene::new(Document::default())?, None, None)?;
        project.visual.environment.enabled = true;
        Ok(project)
    }

    pub fn from_scene(
        root: &Path,
        scene: &Scene,
        rules: Option<Rules>,
        animation: Option<Clip>,
    ) -> Result<Self> {
        let mut store = AssetStore::default();
        let mut materials = BTreeMap::new();
        for (node, _) in scene.iter() {
            if let Some(path) = &node.asset {
                if !materials.contains_key(path) {
                    let id = store.load(root, Path::new(path))?;
                    let asset = store.get(id)?;
                    materials.insert(
                        path.clone(),
                        MaterialSettings::from_manifest(&asset.material),
                    );
                }
            }
        }
        let high_id = scene
            .document()
            .nodes
            .iter()
            .map(|node| node.id)
            .max()
            .unwrap_or(0);
        let project = Self {
            version: PROJECT_VERSION,
            scene: scene.document().clone(),
            high_id,
            empty_nodes: BTreeSet::new(),
            extras: BTreeMap::new(),
            cameras: CameraRig::default(),
            lights: Lights::default(),
            audio: AudioSources::default(),
            audio_effects: AudioEffects::default(),
            particles: Particles::default(),
            effects: EffectComponents::default(),
            events: EventComponents::default(),
            players: PlayerComponents::default(),
            ui: UiComponents::default(),
            meshes: MeshComponents::default(),
            navigation: NavComponents::default(),
            constraints: ConstraintComponents::default(),
            physics: PhysicsComponents::default(),
            animators: Animators::default(),
            prefabs: BTreeMap::new(),
            prefab_links: BTreeMap::new(),
            scaffold: BTreeSet::new(),
            inactive: BTreeSet::new(),
            tags: BTreeMap::new(),
            pools: Vec::new(),
            stock: Vec::new(),
            scripts: BTreeMap::new(),
            surfaces: MaterialLibrary::default(),
            visual: Visual {
                materials,
                ..Default::default()
            },
            view: View::default(),
            rules,
            animation,
            plugin_data: BTreeMap::new(),
        };
        project.validated_scene()?;
        Ok(project)
    }

    /// The objects by id, for work on many of them.
    pub(crate) fn nodes_by_id(&self) -> std::collections::HashMap<u32, &axiom_scene::Node> {
        let nodes = self.scene.nodes.iter();
        nodes.map(|node| (node.id, node)).collect()
    }

    /// Validate structural references before any asset loading. Game and
    /// animation definitions must instantiate against the authored scene.
    pub fn validated_scene(&self) -> Result<Scene> {
        self.checked_scene(true)
    }

    /// [`Self::validated_scene`]; without `game` nobody tries whether a game
    /// can be made of it, as whoever asks makes one at once.
    fn checked_scene(&self, game: bool) -> Result<Scene> {
        if !(1..=PROJECT_VERSION).contains(&self.version) {
            return Err(Error(format!(
                "the scene is of version {}, this engine reads up to version {PROJECT_VERSION}",
                self.version
            )));
        }
        validate_plugin_data(&self.plugin_data)?;
        self.view.validate()?;
        self.visual.lighting.validate()?;
        self.visual.post.validate()?;
        self.visual.environment.validate()?;
        self.visual.fog.validate()?;
        if !axiom_game::app::smooth(&self.visual.samples()) {
            return Err(Error(format!(
                "antialiasing is 0, 2, 4 or 8 samples, not {}",
                self.visual.samples()
            )));
        }
        for (path, material) in &self.visual.materials {
            if path.is_empty()
                || path.len() > 256
                || path.contains(['\\', ':', '\0'])
                || Path::new(path)
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_)))
            {
                return Err(Error(
                    "project asset must be a relative manifest path".into(),
                ));
            }
            // Normal-map availability is checked against decoded assets later.
            material.validate(true)?;
        }
        let scene = Scene::new(self.scene.clone())?;
        let known: std::collections::HashSet<u32> =
            self.scene.nodes.iter().map(|node| node.id).collect();
        for node in &self.scene.nodes {
            if node.id > self.high_id {
                return Err(Error("invalid project node ID high-water mark".into()));
            }
            if node
                .asset
                .as_ref()
                .is_some_and(|path| !self.visual.materials.contains_key(path))
            {
                return Err(Error(
                    "project scene references missing material settings".into(),
                ));
            }
        }
        let meshless: std::collections::HashSet<u32> = self
            .scene
            .nodes
            .iter()
            .filter(|node| node.asset.is_none())
            .map(|node| node.id)
            .collect();
        if !self.empty_nodes.iter().all(|id| meshless.contains(id)) {
            return Err(Error("empty node must exist and have no mesh asset".into()));
        }
        self.validate_extras()?;
        self.cameras.validate(&scene)?;
        self.lights.validate(&scene)?;
        self.audio.validate(self)?;
        self.audio_effects.validate(self)?;
        self.particles.validate(self)?;
        self.effects.validate(|id| known.contains(&id))?;
        self.events.validate(
            |id| known.contains(&id),
            |id| self.cameras.components.contains_key(&id),
        )?;
        self.players.validate(|id| known.contains(&id))?;
        self.ui.validate(|id| known.contains(&id))?;
        self.meshes.validate(|id| known.contains(&id))?;
        let filters = &self.meshes.empty_filters;
        if filters
            .iter()
            .any(|id| known.contains(id) && !meshless.contains(id))
        {
            return Err(Error(
                "a Mesh Filter without a mesh is on an object with one".into(),
            ));
        }
        self.navigation.validate(|id| known.contains(&id))?;
        self.constraints.validate(|id| known.contains(&id))?;
        self.validate_physics()?;
        self.animators.validate(self)?;
        self.validate_prefab_links()?;
        self.validate_switches()?;
        self.validate_script_bindings()?;
        self.validate_surfaces()?;
        if let Some(rules) = self.rules.as_ref().filter(|_| game) {
            Game::with_setup(&scene, rules, |setup| {
                if let Some(clip) = &self.animation {
                    setup.set_animation(clip.clone())?;
                }
                Ok(())
            })?;
        } else if let Some(clip) = self.animation.as_ref().filter(|_| game) {
            Player::new(clip.clone(), &scene)?;
        }
        Ok(scene)
    }

    /// Whether a game can show every image of its effects and particles.
    pub fn validate_images(&self) -> Result<()> {
        let particles = self.particles.components.values();
        self.effects
            .validate_images(axiom_game::particles::images(particles))
    }

    /// Read the pictures of the materials, several at once, and keep them for
    /// whoever needs them next: see [`axiom_assets::surfaces::MaterialLibrary::read_pictures`].
    pub fn read_pictures(&self, root: &Path) -> Vec<Arc<axiom_assets::Picture>> {
        self.surfaces.read_pictures(root)
    }

    /// Resolve and decode every referenced manifest under a host-selected root.
    /// The returned map describes actual normal-texture availability.
    /// This performs synchronous file I/O and is not a frame-loop operation.
    /// The models of the objects. Whoever has them spares all others from
    /// reading them again.
    pub(crate) fn held_assets(&self, root: &Path) -> Result<Vec<Arc<axiom_assets::Asset>>> {
        let mut store = AssetStore::default();
        self.visual
            .materials
            .keys()
            .map(|path| {
                store
                    .load(root, Path::new(path))
                    .and_then(|id| store.get(id))
                    .map_err(|error| match error.0.contains(path.as_str()) {
                        true => error,
                        false => Error(format!("{path}: {}", error.0)),
                    })
            })
            .collect()
    }

    /// The shapes the meshes of the objects have, with their weights.
    #[allow(clippy::type_complexity)]
    fn known_shapes(
        &self,
        root: &Path,
        held: &[Arc<axiom_assets::Asset>],
    ) -> Result<BTreeMap<u32, Arc<[(String, f32)]>>> {
        let mut known: BTreeMap<&str, Arc<[(String, f32)]>> = BTreeMap::new();
        for (path, asset) in self.visual.materials.keys().zip(held) {
            if let Some(file) = &asset.material.shapes {
                let shapes = axiom_assets::shapes::MeshShapes::shared(root, file)?;
                let shapes = shapes.shapes.iter();
                known.insert(
                    path,
                    shapes.map(|own| (own.name.clone(), own.weight)).collect(),
                );
            }
        }
        let nodes = self.scene.nodes.iter();
        let own =
            nodes.filter_map(|node| Some((node.id, known.get(node.asset.as_deref()?)?.clone())));
        Ok(own.collect())
    }

    pub fn validate_assets(&self, root: &Path) -> Result<BTreeMap<String, bool>> {
        self.validated_scene()?;
        self.checked_assets(root)
    }

    fn checked_assets(&self, root: &Path) -> Result<BTreeMap<String, bool>> {
        self.load_script_sources(root)?;
        let mut store = AssetStore::default();
        let mut assets = BTreeMap::new();
        for path in self.visual.materials.keys() {
            let id = store.load(root, Path::new(path))?;
            let asset = store.get(id)?;
            assets.insert(path.clone(), asset.normal_texture.is_some());
        }
        self.visual.validate(&assets)?;
        self.validate_surface_assets(root)?;
        for clip in self.audio.clips() {
            Self::audio_asset_path(root, clip)?;
        }
        self.load_animation_clips(root)?;
        self.load_avatars(root)?;
        self.animators.with_graphs(root)?;
        Ok(assets)
    }

    /// Like [`Self::start_portable_game`], driven by the project's input
    /// actions: hosts feed control `i` from the key `input.slots[i]`.
    pub fn start_project_game(&self, root: &Path, input: &CompiledInput) -> Result<GameRuntime> {
        match self.rules.as_ref().map(|rules| rules.version) {
            // Legacy rules (v1/v2) move their player with move_x/move_z.
            None | Some(1 | 2 | 4) => {
                let mut game = self.start_game_with(root, input.map.clone(), |_| Ok(()))?;
                game.name_controls(input.slots.clone())?;
                Ok(game)
            }
            Some(_) => Err(Error(
                "native game rules require a custom linked player".into(),
            )),
        }
    }

    /// The generic player and editor preview support rule-free scenes and
    /// serialized rules v1/v2/v4. Explicit native games require a linked host.
    pub fn start_portable_game(&self, root: &Path) -> Result<GameRuntime> {
        match self.rules.as_ref().map(|rules| rules.version) {
            None | Some(1 | 2 | 4) => self.start_game(root),
            Some(_) => Err(Error(
                "native game rules require a custom linked player".into(),
            )),
        }
    }

    /// Start a native playable game from this project after asset validation.
    /// No desktop or GPU is needed. The default movement map is host-local.
    pub fn start_game(&self, root: &Path) -> Result<GameRuntime> {
        self.start_game_with(root, movement_map(), |_| Ok(()))
    }

    /// Compose trusted native extensions into a saved project's actual game
    /// before its reset checkpoint, with an explicit input action map.
    pub fn start_game_with(
        &self,
        root: &Path,
        map: ActionMap,
        configure: impl for<'w> Fn(&mut GameSetup<'w>) -> Result<()>,
    ) -> Result<GameRuntime> {
        self.start_game_with_plugins(root, map, configure, |_| Ok(()))
    }

    /// Compose a saved project and additional native lifecycle plugins.
    pub fn start_game_with_plugins(
        &self,
        root: &Path,
        map: ActionMap,
        configure: impl for<'w> Fn(&mut GameSetup<'w>) -> Result<()>,
        plugins: impl FnOnce(&mut axiom_core::Engine) -> Result<()>,
    ) -> Result<GameRuntime> {
        let parts = supply::Parts::new(root, self);
        parts.hold_first()?;
        play::let_go();
        let supplier: std::sync::Arc<dyn axiom_game::growth::Supplier> = Arc::new(parts);
        self.configured(root, |scene, rules, setup_scene| {
            GameRuntime::with_plugins(
                scene,
                rules,
                map,
                |setup| {
                    setup_scene(setup)?;
                    setup.set_supplier(supplier.clone());
                    setup.set_stock(self.stock.clone());
                    configure(setup)?;
                    // Additional assets declared by trusted game code still
                    // have to resolve under the project root before Start
                    // hooks.
                    let mut store = AssetStore::default();
                    for path in setup.spawn_asset_paths() {
                        if !self.visual.materials.contains_key(path) {
                            store.load(root, Path::new(path))?;
                        }
                    }
                    Ok(())
                },
                plugins,
            )
        })
    }

    /// Read what a game of this project needs and lend `make` the scene,
    /// the rules and what puts the components into a game.
    pub(crate) fn configured<R>(
        &self,
        root: &Path,
        make: impl FnOnce(&Scene, &Rules, &dyn Fn(&mut GameSetup<'_>) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        self.configured_valid(root, false, make)
    }

    /// [`Self::configured`]; `valid`: such objects were looked over before.
    pub(crate) fn configured_valid<R>(
        &self,
        root: &Path,
        valid: bool,
        make: impl FnOnce(&Scene, &Rules, &dyn Fn(&mut GameSetup<'_>) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        // A missing rules document means a regular scene with no built-in
        // objective, player or physics bodies, not an invalid game.
        if let Some(fit) = self.for_game() {
            return fit.configured_valid(root, valid, make);
        }
        let default_rules = Rules::native(Vec::new());
        let rules = self.rules.as_ref().unwrap_or(&default_rules);
        // Kept until the game is made: what needs a file again has it.
        let clips = self.load_animation_clips(root)?;
        let avatars = self.load_avatars(root)?;
        let held = self.held_assets(root)?;
        let animators = self.animators.ready(root, self, &held)?;
        let shapes = self.known_shapes(root, &held)?;
        let scene = self.checked_scene(false)?;
        if !valid {
            self.checked_assets(root)?;
        }
        let sources = self.load_script_sources(root)?;
        let modules = resources::load_modules(root, &sources)?;
        make(&scene, rules, &|setup| {
            if matches!(rules.version, 3 | 4) {
                for path in self.visual.materials.keys() {
                    setup.allow_spawn_asset(path)?;
                }
            }
            if self.rules.is_none() || rules.version == 4 {
                for node in &self.scene.nodes {
                    if node.asset.is_none() && !self.empty_nodes.contains(&node.id) {
                        setup.render_static_proxy(node.id)?;
                    }
                }
            }
            if let Some(clip) = &self.animation {
                setup.set_animation(clip.clone())?;
            }
            if !self.animators.is_empty() {
                setup.set_players_of_clips(&animators, &self.animators.legacy, &clips, &avatars)?;
            }
            setup.set_limited(self.limited());
            setup.set_extras(self.extra_owners())?;
            setup.set_pools(self.pools.clone())?;
            setup.set_objects(self.inactive.clone(), self.tags.clone())?;
            setup.set_fog(self.visual.fog)?;
            setup.set_antialiasing(self.visual.samples())?;
            let around = self.visual.environment;
            setup.set_reflections(around.reflections.number())?;
            let mut looks = self.looks();
            for (node, known) in &shapes {
                let set = self.meshes.shapes.get(node).cloned();
                looks.entry(*node).or_default().shapes = Some(axiom_game::ShapesLook {
                    known: known.clone(),
                    set: set.unwrap_or_default(),
                });
            }
            setup.set_looks(looks)?;
            setup.set_behaviors(&sources)?;
            setup.set_modules(&modules)?;
            if !self.players.is_empty() {
                setup.set_players(self.players.clone())?;
            }
            setup.set_ui(self.game_ui())?;
            setup.set_ui_files(root);
            setup.set_constraints(self.game_constraints())?;
            setup.set_media(&self.effects, &self.video_lengths(root))?;
            setup.set_collider_meshes(self.collider_meshes(root)?)?;
            if !self.physics.is_empty() {
                setup.set_physics(
                    &self.game_physics(),
                    &self.cloth_meshes(root)?,
                    self.effects
                        .wind_zones
                        .iter()
                        .map(|(&id, wind)| (id, *wind))
                        .collect(),
                )?;
            }
            if !self.navigation.is_empty() {
                let bounds = self.mesh_bounds(root)?;
                let sources = self.nav_sources(
                    |path| bounds.get(path).copied(),
                    |id| self.terrain_heights(root, id),
                )?;
                let inactive = self.inactive_objects();
                let solids: Vec<_> = sources
                    .iter()
                    .filter(|(node, _)| !inactive.contains(node))
                    .map(|(_, solid)| solid.clone())
                    .collect();
                setup.set_nav_sources(sources);
                setup.set_navigation(self.navigation.clone(), &solids)?;
                setup.set_obstacle_owners(&self.obstacle_owners());
            }
            if !self.events.is_empty() {
                setup.set_events(
                    self.events.clone(),
                    self.cameras
                        .components
                        .iter()
                        .map(|(&id, camera)| (id, (camera.fov_degrees, camera.orthographic)))
                        .collect(),
                    self.graphic_bounds(root)?,
                )?;
            }

            Ok(())
        })
    }

    /// Resolve the saved main camera, retaining the legacy view when none is set.
    pub fn game_camera(&self) -> Result<axiom_render::scene3d::Camera3d> {
        if let Some(id) = self.cameras.main {
            self.cameras.resolve(&Scene::new(self.scene.clone())?, id)
        } else {
            Ok(self.legacy_camera())
        }
    }

    fn legacy_camera(&self) -> axiom_render::scene3d::Camera3d {
        axiom_render::scene3d::Camera3d {
            eye: [
                self.view.angle.cos() * self.view.elevation.cos() * self.view.distance,
                self.view.elevation.sin() * self.view.distance,
                self.view.angle.sin() * self.view.elevation.cos() * self.view.distance,
            ],
            ..Default::default()
        }
    }

    /// Durations (seconds) of the clips the Video Players name; clips that
    /// do not open are left out (the player then never ends).
    pub fn video_lengths(&self, root: &Path) -> BTreeMap<String, f32> {
        self.effects
            .video_players
            .values()
            .filter(|video| !video.clip.is_empty())
            .filter_map(|video| {
                let path = axiom_assets::resolve_file(root, Path::new(&video.clip)).ok()?;
                let clip = axiom_assets::video::VideoClip::open(&path).ok()?;
                Some((video.clip.clone(), clip.info().duration))
            })
            .collect()
    }

    /// The colour behind the scene seen through the main camera (None: its
    /// sky; the default sky in scenes without a main camera).
    pub fn background(&self) -> Option<[f32; 3]> {
        match self
            .cameras
            .main
            .and_then(|id| self.cameras.components.get(&id))
        {
            Some(camera) if camera.clear != CameraClear::Skybox => Some(camera.background),
            _ => None,
        }
    }

    /// The parent of every object that has one.
    pub fn parents(&self) -> BTreeMap<u32, u32> {
        self.scene
            .nodes
            .iter()
            .filter_map(|node| Some((node.id, node.parent?)))
            .collect()
    }

    #[cfg(feature = "desktop")]
    pub fn desktop_settings(&self) -> axiom_game::desktop::DesktopSettings {
        use axiom_render::shadows::ShadowSettings;
        let lights = self.resolved_lights().unwrap_or_else(|_| ResolvedLights {
            rig: self.visual.lighting.clone(),
            local_enabled: self.visual.local_enabled,
            shadows: ShadowSettings {
                enabled: self.visual.shadows,
                ..Default::default()
            },
            ignored: Vec::new(),
        });
        axiom_game::desktop::DesktopSettings {
            camera: self.game_camera().unwrap_or_else(|_| self.legacy_camera()),
            hidden_nodes: self.empty_nodes.clone(),
            culling: self.view.culling,
            materials: self.visual.materials.clone(),
            surfaces: self.surfaces.clone(),
            lighting: lights.rig,
            local_enabled: lights.local_enabled,
            post: self.visual.post,
            environment: self.visual.environment,
            fog: self.visual.fog,
            antialiasing: self.visual.samples(),
            shadows: lights.shadows,
            normal_mapping: self.visual.normal_mapping,
            controls: Default::default(),
            window: Default::default(),
            particles: self.particles.components.clone(),
            effects: self.effects.clone(),
            meshes: self.meshes.clone(),
            parents: self.parents(),
            view_camera: self.cameras.main,
            background: self.background(),
            lights: self.scene_lights(),
            #[cfg(feature = "audio")]
            sounds: self.scene_sounds(),
            part: Some(|content| Some(content.downcast_ref::<Project>()?.desktop_settings())),
        }
    }

    /// Open a saved project in a standalone desktop player. The game,
    /// animation, input and rendering use the existing native subsystems.
    /// Desktop settings for a game started with
    /// [`Self::start_project_game`]: the project's keys, title and window.
    #[cfg(feature = "desktop")]
    pub fn project_desktop_settings(
        &self,
        settings: &ProjectSettings,
        input: &CompiledInput,
    ) -> Result<axiom_game::desktop::DesktopSettings> {
        Ok(axiom_game::desktop::DesktopSettings {
            controls: axiom_game::desktop::DesktopControls::from_slots(&input.slots)?,
            window: axiom_game::desktop::DesktopWindow {
                title: Some(settings.product_name.clone()),
                size: [settings.window.width, settings.window.height],
                fullscreen: settings.window.fullscreen,
            },
            ..self.desktop_settings()
        })
    }

    #[cfg(feature = "desktop")]
    pub fn play_desktop(&self, root: &Path) -> Result<()> {
        let runtime = self.start_game(root)?;
        axiom_game::desktop::DesktopGame::new(root, runtime, self.desktop_settings())?.run()
    }

    /// The desktop game with the scene's Audio Sources on the default output
    /// device. Without a device the game runs silent and the reason is
    /// returned beside it. The files are read in the background; one that
    /// cannot be is silent and told about.
    #[cfg(feature = "desktop-audio")]
    pub fn with_scene_audio(
        &self,
        root: &Path,
        game: axiom_game::desktop::DesktopGame,
    ) -> (axiom_game::desktop::DesktopGame, Option<Error>) {
        // Objects that join later may be the first to sound.
        let silent = self.audio.is_empty();
        if silent && self.scripts.is_empty() {
            return (game, None);
        }
        let (names, sources) = self.scene_sounds();
        let listener = self.scene_audio_listener();
        let device =
            axiom_game::audio::DeviceSceneAudio::open_unread(root, &names, sources, listener);
        match device {
            Ok(audio) => (game.with_scene_audio(audio), None),
            Err(_) if silent => (game, None),
            Err(error) => (game, Some(error)),
        }
    }

    /// [`Self::with_scene_audio`] for a scene that follows another one: it
    /// goes on with the device that is open.
    #[cfg(feature = "desktop-audio")]
    pub fn with_sounds(
        &self,
        game: axiom_game::desktop::DesktopGame,
    ) -> axiom_game::desktop::DesktopGame {
        if self.audio.is_empty() && self.scripts.is_empty() {
            return game;
        }
        let (paths, sources) = self.scene_sounds();
        game.with_sounds(axiom_game::desktop::SceneSounds {
            paths,
            sources,
            listener: self.scene_audio_listener(),
        })
    }

    /// Launch with an explicitly selected audio definition, using the same game.
    #[cfg(feature = "desktop-audio")]
    pub fn play_desktop_with_audio(
        &self,
        root: &Path,
        definition: &axiom_game::audio::AudioDefinition,
    ) -> Result<()> {
        let runtime = self.start_game(root)?;
        axiom_game::desktop::DesktopGame::new(root, runtime, self.desktop_settings())?
            .with_audio(root, definition)?
            .run()
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error(format!(
                "a scene file takes at most {} MiB",
                MAX_BYTES >> 20
            )));
        }
        let mut project: Self =
            serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        if project.version == 1 {
            let texts = project.ui.texts.values_mut();
            texts.for_each(|text| text.line_sized = true);
            project.version = PROJECT_VERSION;
        }
        project.validated_scene()?;
        Ok(project)
    }

    /// What of an old file can only be changed with the files of the project
    /// at hand: the sizes of texts by their fonts. It looks the same.
    pub fn renewed(mut self, root: &Path) -> Self {
        axiom_game::ui_text::renew(root, &mut self.ui);
        self
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        let named = |error| Error(format!("{}: {error}", path.display()));
        std::fs::File::open(path)
            .map_err(named)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(named)?;
        Self::from_json(&bytes)
    }

    /// Explicit non-overwriting host save. A failed disk write can leave a
    /// partial new file; no existing project or asset is replaced.
    fn encode(&self, assets: &BTreeMap<String, bool>) -> Result<Vec<u8>> {
        self.validated_scene()?;
        self.visual.validate(assets)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error(format!(
                "a scene file takes at most {} MiB, this one would take {}: split the scene",
                MAX_BYTES >> 20,
                bytes.len() >> 20
            )));
        }
        Ok(bytes)
    }

    pub fn save_new(&self, path: &Path, assets: &BTreeMap<String, bool>) -> Result<()> {
        let bytes = self.encode(assets)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| Error(error.to_string()))?;
        file.write_all(&bytes)
            .map_err(|error| Error(error.to_string()))
    }

    /// Save over `path` (or create it). The bytes go to a temporary file
    /// next to it first and replace the old file in one rename, so a failed
    /// save never leaves a half-written scene. A link at `path` is refused.
    pub fn save(&self, path: &Path, assets: &BTreeMap<String, bool>) -> Result<()> {
        let error = |error: std::io::Error| Error(error.to_string());
        if std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_file()) {
            return Err(Error("the save target is not a regular file".into()));
        }
        let bytes = self.encode(assets)?;
        let name = path
            .file_name()
            .ok_or_else(|| Error("missing project filename".into()))?;
        let mut temporary_name = std::ffi::OsString::from(".");
        temporary_name.push(name);
        temporary_name.push(".saving");
        let temporary = path.with_file_name(temporary_name);
        let written = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temporary)
                .map_err(error)?;
            file.write_all(&bytes).map_err(error)?;
            file.sync_all().map_err(error)?;
            drop(file);
            std::fs::rename(&temporary, path).map_err(error)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(scene: Scene) -> Project {
        let materials = scene
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.asset.as_ref())
            .map(|path| (path.clone(), MaterialSettings::default()))
            .collect();
        let high_id = scene
            .document()
            .nodes
            .iter()
            .map(|node| node.id)
            .max()
            .unwrap_or(0);
        Project {
            version: 1,
            scene: scene.document().clone(),
            high_id,
            empty_nodes: BTreeSet::new(),
            extras: BTreeMap::new(),
            cameras: CameraRig::default(),
            lights: Lights::default(),
            audio: AudioSources::default(),
            audio_effects: AudioEffects::default(),
            particles: Particles::default(),
            effects: EffectComponents::default(),
            events: EventComponents::default(),
            players: PlayerComponents::default(),
            ui: UiComponents::default(),
            meshes: MeshComponents::default(),
            navigation: NavComponents::default(),
            constraints: ConstraintComponents::default(),
            physics: PhysicsComponents::default(),
            animators: Animators::default(),
            prefabs: BTreeMap::new(),
            prefab_links: BTreeMap::new(),
            scaffold: BTreeSet::new(),
            inactive: BTreeSet::new(),
            tags: BTreeMap::new(),
            pools: Vec::new(),
            stock: Vec::new(),
            scripts: BTreeMap::new(),
            surfaces: MaterialLibrary::default(),
            visual: Visual {
                materials,
                ..Default::default()
            },
            view: View::default(),
            rules: None,
            animation: None,
            plugin_data: BTreeMap::new(),
        }
    }

    #[test]
    fn constructs_project_with_manifest_defaults() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::from_scene(&root, &scene, Some(rules), None).unwrap();
        assert_eq!(project.scene, *scene.document());
        assert_eq!(project.visual.materials.len(), 2);
        assert!(project.validate_assets(&root).is_ok());
        let mut game = project.start_game(&root).unwrap();
        assert_eq!(game.game().target(), 2);
        game.shutdown().unwrap();
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn standalone_settings_preserve_authored_visual_state() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let mut project = fixture(scene);
        project.visual.post.enabled = true;
        project.visual.environment.enabled = true;
        project.visual.shadows = true;
        project.visual.local_enabled = true;
        project.visual.normal_mapping = false;
        project.view.culling = false;
        let settings = project.desktop_settings();
        assert_eq!(settings.materials, project.visual.materials);
        assert_eq!(settings.lighting, project.visual.lighting);
        assert_eq!(settings.post, project.visual.post);
        assert_eq!(settings.environment, project.visual.environment);
        assert!(settings.shadows.enabled && settings.local_enabled);
        assert!(!settings.normal_mapping && !settings.culling);
        settings.validate().unwrap();
    }

    #[test]
    fn project_roundtrip_preserves_visuals_and_node_id_watermark() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/materials.json")).unwrap();
        let mut project = fixture(scene);
        project.high_id = 20;
        project.visual.post.enabled = true;
        project.visual.environment.enabled = true;
        project.visual.environment.intensity = 2.0;
        project
            .visual
            .materials
            .get_mut("materials/pbr-0-0.json")
            .unwrap()
            .tint = [0.1, 0.3, 1.0, 1.0];
        let bytes = serde_json::to_vec(&project).unwrap();
        let reopened = Project::from_json(&bytes).unwrap();
        assert_eq!(reopened.scene, project.scene);
        assert_eq!(reopened.visual, project.visual);
        assert_eq!(reopened.view, project.view);
        assert_eq!(reopened.high_id, 20);
    }

    #[test]
    fn project_rejects_bad_references_camera_and_materials() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/materials.json")).unwrap();
        let mut project = fixture(scene);
        project.view.distance = 0.0;
        assert!(project.validated_scene().is_err());
        project.view = View::default();
        project.high_id = 0;
        assert!(project.validated_scene().is_err());
        project.high_id = 9;
        project
            .visual
            .materials
            .insert("../escape.json".into(), MaterialSettings::default());
        assert!(project.validated_scene().is_err());
        project.visual.materials.remove("../escape.json");
        project.visual.materials.remove("materials/pbr-0-0.json");
        assert!(project.validated_scene().is_err());
    }

    #[test]
    fn game_and_animation_definitions_survive_roundtrip_and_validate_bindings() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let mut project = fixture(scene);
        project.rules =
            Some(serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap());
        let mut reopened = Project::from_json(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert!(reopened.rules.as_ref().unwrap().script.is_some());
        reopened.rules.as_mut().unwrap().player = 999;
        assert!(reopened.validated_scene().is_err());

        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        let mut project = fixture(scene);
        project.animation = Some(
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap(),
        );
        let mut reopened = Project::from_json(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert_eq!(reopened.animation, project.animation);
        reopened.animation.as_mut().unwrap().tracks[0].node = 999;
        assert!(reopened.validated_scene().is_err());
    }

    #[test]
    fn starts_playable_project_without_desktop() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let mut project = fixture(scene);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut neutral = project.start_game(&root).unwrap();
        assert!(neutral.game().native_mode());
        assert!(!neutral.game().won());
        neutral.shutdown().unwrap();
        project.rules =
            Some(serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap());
        let mut runtime = project.start_game(&root).unwrap();
        runtime.set_control(1, 1.0).unwrap();
        for _ in 0..30 {
            runtime.advance(0.1).unwrap();
        }
        assert!(runtime.game().won());
        runtime.shutdown().unwrap();
    }

    #[test]
    fn deleting_sample_obstacle_preserves_rules_and_removes_only_its_body() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let (candidate, impact) = project.stage_delete(7).unwrap();
        assert_eq!(impact.bodies, 1);
        assert!(!impact.requires_confirmation());
        assert_eq!(candidate.high_id, project.high_id);
        assert_eq!(candidate.visual, project.visual);
        let before = project.rules.as_ref().unwrap();
        let after = candidate.rules.as_ref().unwrap();
        assert_eq!(after.bodies.len() + 1, before.bodies.len());
        assert_eq!(after.player, before.player);
        assert_eq!(
            serde_json::to_value(&after.script).unwrap(),
            serde_json::to_value(&before.script).unwrap()
        );
        let mut runtime = candidate.start_portable_game(&root).unwrap();
        assert!(runtime.game().entity_for_node(7).is_none());
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        runtime.shutdown().unwrap();
    }

    #[test]
    fn deleting_sample_goal_or_player_reports_gameplay_changes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let (candidate, impact) = project.stage_delete(3).unwrap();
        assert!(impact.requires_confirmation());
        assert_eq!(impact.script_rules, ["orb_1"]);
        let program = candidate.rules.as_ref().unwrap().script.as_ref().unwrap();
        assert_eq!(program.target, 3);
        assert_eq!(program.rules.len(), 3);
        let (candidate, impact) = project.stage_delete(1).unwrap();
        assert!(impact.player_removed && impact.physics_only);
        let rules = candidate.rules.as_ref().unwrap();
        assert_eq!(rules.version, 4);
        assert_eq!(rules.player, 0);
        assert_eq!(
            rules.bodies.len() + 1,
            project.rules.as_ref().unwrap().bodies.len()
        );
        assert!(rules.script.is_none());
        let mut runtime = candidate.start_portable_game(&root).unwrap();
        assert!(runtime.game().player_entity().is_none());
        assert!(!runtime.game().won());
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        runtime.shutdown().unwrap();
        let reopened = Project::from_json(&serde_json::to_vec(&candidate).unwrap()).unwrap();
        assert_eq!(reopened.rules.unwrap().version, 4);
    }

    #[test]
    fn deleting_animated_nodes_removes_tracks_without_changing_other_nodes() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/animation.json")).unwrap();
        let mut project = fixture(scene);
        let mut clip =
            Clip::from_json(include_bytes!("../../../testdata/animations/demo.json")).unwrap();
        let target = clip.tracks[0].node;
        clip.tracks.retain(|track| track.node == target);
        project.animation = Some(clip);
        let (candidate, impact) = project.stage_delete(target).unwrap();
        assert_eq!(impact.animation_tracks, 1);
        assert!(candidate.animation.is_none());
        assert!(!impact.requires_confirmation());
        assert!(project.animation.is_some());
    }

    #[test]
    fn external_scripts_run_on_shared_runtime_and_reset() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run-scripted.ascene")).unwrap();
        assert!(!project.has_legacy_gameplay());
        let mut runtime = project.start_portable_game(&root).unwrap();
        let before = runtime.game().node_position(1).unwrap();
        runtime.set_control(1, 1.0).unwrap();
        for _ in 0..10 {
            runtime.advance(axiom_game::FIXED_DT).unwrap();
        }
        assert!(runtime.game().node_position(1).unwrap()[0] > before[0]);
        assert!(runtime.game().behavior_status().is_some());
        assert!(runtime.encode_session().is_err());
        runtime.reset().unwrap();
        assert_eq!(runtime.game().node_position(1), Some(before));
        runtime.shutdown().unwrap();
        let (candidate, _) = project.stage_delete(3).unwrap();
        assert!(!candidate.scripts.contains_key(&3));
        assert!(candidate.scripts.contains_key(&4));
        let legacy = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let converted = legacy.stage_script_conversion().unwrap();
        assert_eq!(
            converted.rules.as_ref().unwrap().bodies,
            legacy.rules.as_ref().unwrap().bodies
        );
        assert!(!converted.has_legacy_gameplay());
    }

    #[test]
    fn rule_free_empty_scene_runs_and_resets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = fixture(Scene::new(Document::default()).unwrap());
        let mut runtime = project.start_portable_game(&root).unwrap();
        assert!(runtime.game().native_mode());
        assert!(runtime.game().player_entity().is_none());
        assert!(!runtime.game().won());
        assert_eq!(runtime.game().render_objects().count(), 0);
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        assert_eq!(runtime.game().world().tick(), 1);
        runtime.reset().unwrap();
        assert_eq!(runtime.game().world().tick(), 0);
        runtime.shutdown().unwrap();
        assert!(project.rules.is_none());
    }

    #[test]
    fn rule_free_scene_renders_meshes_and_legacy_proxies_but_not_empty_nodes() {
        use axiom_assets::builtin::Primitive;
        use axiom_scene::{Node, Transform};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: (1..=4)
                .map(|id| Node {
                    id,
                    name: format!("Object {id}"),
                    parent: None,
                    transform: Transform {
                        translation: [id as f32, 2.0, 8.0],
                        ..Default::default()
                    },
                    asset: (id == 1).then(|| Primitive::Cube.path().to_owned()),
                })
                .collect(),
        })
        .unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        project.empty_nodes.extend([3, 4]);
        project
            .cameras
            .components
            .insert(4, CameraSettings::default());
        project.cameras.main = Some(4);
        let mut runtime = project.start_portable_game(&root).unwrap();
        runtime.advance(axiom_game::FIXED_DT).unwrap();
        assert_eq!(
            runtime
                .game()
                .render_objects()
                .map(|object| object.node)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(runtime.game().node_position(1), Some([1.0, 2.0, 8.0]));
        assert_eq!(project.game_camera().unwrap().eye, [4.0, 2.0, 8.0]);
        runtime.reset().unwrap();
        assert_eq!(runtime.game().render_objects().count(), 2);
        runtime.shutdown().unwrap();
        assert_eq!(project.scene, *scene.document());
        assert!(project.rules.is_none());
        project.rules = Some(Rules::native(Vec::new()));
        assert!(project.start_portable_game(&root).is_err());
    }

    #[test]
    fn rejects_game_animation_that_targets_physics() {
        use axiom_animation::{Interpolation, Keyframe, Track};
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let mut project = fixture(scene);
        let rules: Rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        let node = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == rules.player)
            .unwrap();
        let transform = node.transform;
        project.animation = Some(Clip {
            version: 1,
            name: "Invalid body animation".into(),
            duration: 1.0,
            tracks: vec![Track {
                node: rules.player,
                interpolation: Interpolation::Linear,
                keys: vec![
                    Keyframe {
                        time: 0.0,
                        transform,
                    },
                    Keyframe {
                        time: 1.0,
                        transform,
                    },
                ],
            }],
        });
        assert!(project.validated_scene().is_ok());
        project.rules = Some(rules);
        assert!(project.validated_scene().is_err());
        assert!(Project::from_json(&serde_json::to_vec(&project).unwrap()).is_err());
    }

    #[test]
    fn native_project_validates_host_declared_spawn_assets_before_start() {
        let scene = Scene::new(Document::default()).unwrap();
        let mut project = fixture(scene);
        project.rules = Some(Rules::native(vec![]));
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let result = project.start_game_with_plugins(
            &root,
            ActionMap::default(),
            |setup| setup.allow_spawn_asset("missing.json"),
            |_| panic!("invalid asset must fail before plugin composition"),
        );
        assert!(result.is_err());
        let mut runtime = project
            .start_game_with(&root, ActionMap::default(), |setup| {
                setup.allow_spawn_asset("demo-alt.json")
            })
            .unwrap();
        assert_eq!(
            runtime.game().asset_paths().collect::<Vec<_>>(),
            ["demo-alt.json"]
        );
        runtime.shutdown().unwrap();
    }

    #[test]
    fn validates_real_assets_without_a_gpu() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/materials.json")).unwrap();
        let mut project = fixture(scene);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let assets = project.validate_assets(&root).unwrap();
        assert_eq!(assets.len(), project.visual.materials.len());
        assert!(project.validate_assets(&root.join("missing")).is_err());
        project
            .visual
            .materials
            .insert("missing.json".into(), MaterialSettings::default());
        assert!(project.validate_assets(&root).is_err());
    }

    #[test]
    fn save_new_checks_real_normal_availability_and_never_overwrites() {
        let scene =
            Scene::from_json(include_bytes!("../../../testdata/scenes/materials.json")).unwrap();
        let mut project = fixture(scene);
        let assets = project
            .visual
            .materials
            .keys()
            .map(|path| (path.clone(), false))
            .collect();
        let directory = std::env::temp_dir().join(format!("axiom-project-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("demo.axiom.json");
        project
            .visual
            .materials
            .get_mut("materials/pbr-0-0.json")
            .unwrap()
            .normal_strength = 1.0;
        assert!(project.save_new(&path, &assets).is_err());
        assert!(!path.exists());
        project
            .visual
            .materials
            .get_mut("materials/pbr-0-0.json")
            .unwrap()
            .normal_strength = 0.0;
        project.save_new(&path, &assets).unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(project.save_new(&path, &assets).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(Project::load(&path).unwrap().scene, project.scene);
        // save replaces the file atomically; an invalid project leaves it.
        project.view.culling = !project.view.culling;
        project.save(&path, &assets).unwrap();
        assert_eq!(
            Project::load(&path).unwrap().view.culling,
            project.view.culling
        );
        let saved = std::fs::read(&path).unwrap();
        project
            .visual
            .materials
            .get_mut("materials/pbr-0-0.json")
            .unwrap()
            .normal_strength = 1.0;
        assert!(project.save(&path, &assets).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        assert_eq!(
            std::fs::read_dir(&directory).unwrap().count(),
            1,
            "no temporary left"
        );
        assert!(
            project.save(&directory, &assets).is_err(),
            "a folder is not a file"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod plugin_data_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plugin_data_round_trips_and_is_validated() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let mut project = tests_fixture(scene);
        assert!(!serde_json::to_string(&project)
            .unwrap()
            .contains("plugin_data"));
        project.plugin_data.insert(
            "state_graph".into(),
            json!({"schema": 2, "value": {"states": []}}),
        );
        project.plugin_data.insert(
            "not_installed".into(),
            json!({"schema": 1, "value": [1, 2, 3]}),
        );
        project.validated_scene().unwrap();
        let text = serde_json::to_vec(&project).unwrap();
        let reopened: Project = serde_json::from_slice(&text).unwrap();
        assert_eq!(reopened.plugin_data, project.plugin_data);
        for bad in [
            json!({"schema": 0, "value": 1}),
            json!({"schema": 1}),
            json!({"schema": 1, "value": 1, "extra": 2}),
            json!([1]),
        ] {
            let mut broken = project.clone();
            broken.plugin_data.insert("x".into(), bad.clone());
            assert!(broken.validated_scene().is_err(), "{bad}");
        }
        let mut broken = project.clone();
        broken
            .plugin_data
            .insert("Bad Id".into(), json!({"schema": 1, "value": 1}));
        assert!(broken.validated_scene().is_err());
    }

    fn tests_fixture(scene: Scene) -> Project {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        Project::from_scene(&root, &scene, None, None).unwrap()
    }

    #[test]
    fn new_scenes_reflect_their_sky() {
        let project = Project::new_scene(Path::new(".")).unwrap();
        let around = project.visual.environment;
        assert!(around.enabled);
        let sky = axiom_render::environment::EnvironmentSource::Sky;
        assert_eq!(around.source, sky);
    }
}
