//! Optional desktop player for the shared native game runtime.
#[cfg(feature = "gamepad")]
mod gamepad;
mod screen;
use crate::growth::Growth;
use crate::{create_renderer, runtime::GameRuntime};
use axiom_animation::{
    skin::{SkinDefinition, SkinPlayer},
    Clip,
};
use axiom_assets::packed::Meaning;
use axiom_assets::{surfaces::MaterialLibrary, Asset, AssetStore, MaterialSettings, Picture};
use axiom_core::{ApplicationState, Error, Result};
use axiom_render::shader::{surface_shader, CustomShader};
use axiom_render::{
    environment::EnvironmentSettings,
    gpu3d::{wgpu, Renderer3d},
    lighting::LightRig,
    postprocess::PostSettings,
    scene3d::{Camera3d, Instance3d},
    shadows::ShadowSettings,
};
#[cfg(feature = "gamepad")]
pub use gamepad::{GamepadControls, GamepadDevices};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
pub use winit::event::MouseButton;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct Batch {
    asset: Option<Arc<Asset>>,
    settings: MaterialSettings,
    shader: Option<CustomShader>,
    handle: u32,
    /// The batch whose mesh and look it has, if the card can share them.
    like: Option<String>,
    skin: Option<SkinPlayer>,
    skin_stamp: Option<(u64, u64)>,
}

impl Batch {
    fn upload(&mut self, renderer: &mut Renderer3d) -> Result<()> {
        let Some(asset) = &self.asset else {
            return Ok(());
        };
        self.handle = renderer.upload_asset(asset)?;
        renderer.set_material(self.handle, self.settings)?;
        if let Some(shader) = &self.shader {
            pollster::block_on(renderer.set_surface_shader(self.handle, shader))?;
        }
        Ok(())
    }

    /// [`Self::upload`]; a copy for a mesh with bones takes the pictures and
    /// triangles of the batch it is like, when the card moves the bones.
    fn upload_beside(
        &mut self,
        renderer: &mut Renderer3d,
        others: &BTreeMap<String, Batch>,
    ) -> Result<()> {
        let like = self.like.as_ref().and_then(|key| others.get(key));
        match like.filter(|like| like.handle != 0 && renderer.can_skin()) {
            Some(like) => {
                self.handle = renderer.create_dressed_mesh(like.handle, like.handle)?;
                Ok(())
            }
            None => self.upload(renderer),
        }
    }

    /// Its pictures, and what they are.
    fn pictures(&self) -> Vec<(Arc<Picture>, Meaning)> {
        let own = self.asset.iter().flat_map(|asset| {
            let normal = asset.normal_texture.iter().cloned();
            let maps = asset
                .maps
                .iter()
                .map(|(it, colors)| (it.clone(), colors.into()));
            std::iter::once((asset.texture.clone(), Meaning::Colors))
                .chain(normal.map(|it| (it, Meaning::Normals)))
                .chain(maps)
        });
        own.collect()
    }

    /// The same mesh and look for an object that needs vertices or a
    /// texture of its own.
    fn copy(&self) -> Self {
        Self {
            asset: self.asset.clone(),
            settings: self.settings,
            shader: self.shader.clone(),
            handle: 0,
            like: None,
            skin: None,
            skin_stamp: None,
        }
    }
}

/// The render batch of an object whose material shows a video.
/// Which batch draws an object: its own copy of the mesh (skinned, cloth,
/// video) or that of its asset and material. Also whether it is skinned.
fn batch_key(
    batches: &BTreeMap<String, Batch>,
    surfaces: &axiom_assets::surfaces::MaterialLibrary,
    node: u32,
    asset: Option<&str>,
) -> (Option<String>, String, bool) {
    let skin = format!("#skin/{node}");
    if batches.contains_key(&skin) {
        return (asset.map(str::to_owned), skin, true);
    }
    let own = [format!("#cloth/{node}"), video_key(node)];
    let key = own
        .into_iter()
        .find(|key| batches.contains_key(key.as_str()))
        .unwrap_or_else(|| surfaces.key(asset.unwrap_or(""), node).into_owned());
    (asset.map(str::to_owned), key, false)
}

/// How an object is drawn as long as no batch comes or goes.
#[derive(Clone, Copy)]
struct Shown {
    /// The number of its batch and what that looks like.
    batch: Option<(usize, crate::mesh_painter::Look)>,
    /// None: its renderer is off.
    draw: Option<crate::meshes::RendererDraw>,
    /// One without a mesh of its own is hidden until it gets one.
    hidden: bool,
}

/// Objects that are one piece of work for a core.
const GATHERED: usize = 1024;

/// Instances with the numbers of their batches, and the objects that need
/// more than that.
type Gathered = (Vec<(usize, Instance3d)>, Vec<usize>);

fn instance_of(
    object: &crate::RenderObject<'_>,
    draw: crate::meshes::RendererDraw,
    look: [f32; 4],
) -> Instance3d {
    use axiom_render::scene3d::{faded, shadow_alpha, IN_FRONT};
    let mut tint = object.tint;
    for (value, material) in tint.iter_mut().zip(look) {
        *value *= material;
    }
    tint[3] = shadow_alpha(draw.cast, draw.receive, draw.shadows_only);
    tint[3] = faded(tint[3], object.opacity);
    if object.front {
        tint[3] += IN_FRONT;
    }
    Instance3d {
        model: object.matrix.to_cols_array_2d(),
        color: tint,
        values: object.values,
        glow: Instance3d::glowing(object.glow),
    }
}

fn place_of(asset: Option<&str>) -> (usize, usize) {
    asset.map_or((0, 0), |asset| (asset.as_ptr() as usize, asset.len()))
}

struct Slot {
    node: u32,
    asset: Option<String>,
    /// Where the game has that name.
    at: (usize, usize),
    shown: Shown,
    given: Option<FromScript>,
}

/// What an object with a mesh or material of a script is drawn with, as long
/// as it has the same ones.
struct FromScript {
    model: Option<Arc<str>>,
    material: Option<Arc<str>>,
    /// How many looks went away until then.
    forgotten: u64,
    batch: usize,
    tint: [f32; 4],
}

impl FromScript {
    fn is_of(&self, object: &crate::RenderObject<'_>, forgotten: u64) -> bool {
        self.forgotten == forgotten
            && self.model.as_deref() == object.model
            && self.material.as_deref() == object.material
    }
}

/// How an object is drawn, found without its files and components.
enum Quick {
    Drawn(usize, Instance3d),
    Unseen,
    /// It takes a closer look.
    Unknown,
}

fn quick(
    known: &[Option<Slot>],
    object: &crate::RenderObject<'_>,
    forgotten: u64,
    hidden: &BTreeSet<u32>,
) -> Quick {
    // A level of a LOD Group that is not shown: the others go on as they do.
    if hidden.contains(&object.node) {
        return Quick::Unseen;
    }
    let slot = object.place.and_then(|at| known.get(at)?.as_ref());
    let Some(slot) = slot.filter(|slot| slot.is_of(object.node, object.asset)) else {
        return Quick::Unknown;
    };
    let (shown, own) = (slot.shown, object.mesh.is_some() || object.model.is_some());
    let given = slot.given.as_ref();
    let given = given.filter(|given| object.mesh.is_none() && given.is_of(object, forgotten));
    if let (Some(given), Some(draw)) = (given, shown.draw) {
        return Quick::Drawn(given.batch, instance_of(object, draw, given.tint));
    }
    if own {
        return Quick::Unknown;
    }
    match (shown.batch, shown.draw) {
        _ if shown.hidden => Quick::Unseen,
        (_, None) => Quick::Unseen,
        (Some((batch, look)), Some(draw)) if object.material.is_none() => {
            Quick::Drawn(batch, instance_of(object, draw, look.1))
        }
        _ => Quick::Unknown,
    }
}

impl Slot {
    fn is_of(&self, node: u32, asset: Option<&str>) -> bool {
        // The game keeps the name where it is for as long as the object is.
        self.node == node && (self.at == place_of(asset) || self.asset.as_deref() == asset)
    }
}

/// The batches by number and how the objects are drawn in them: found once
/// and not every frame.
#[derive(Default)]
struct Slots {
    /// False: batches, renderers or meshes with bones came or went.
    ready: bool,
    /// By [`crate::RenderObject::place`].
    objects: Vec<Option<Slot>>,
    /// Of each mesh with bones the uploaded one, and whether it waits off
    /// screen.
    skins: Vec<Option<(u32, bool)>>,
    keys: Vec<String>,
    looks: Vec<crate::mesh_painter::Look>,
    /// What each batch draws in this frame.
    instances: Vec<Vec<Instance3d>>,
    /// Room for what the cores find.
    rest: Vec<Gathered>,
    /// The numbers of the meshes scripts gave, after those of the batches.
    given: HashMap<u32, usize>,
    /// Their names: the same for all that have them.
    names: BTreeSet<Arc<str>>,
}

impl Slots {
    fn renew(
        &mut self,
        batches: &BTreeMap<String, Batch>,
        skins: &[(String, crate::skinning::SkinnedMesh)],
        meshes: &crate::meshes::MeshComponents,
    ) {
        self.ready = true;
        self.objects.clear();
        self.keys = batches.keys().cloned().collect();
        let look = |batch: &Batch| (batch.handle, batch.settings.tint);
        self.looks = batches.values().map(look).collect();
        self.given.clear();
        self.instances.resize_with(self.keys.len(), Vec::new);
        let skin = |(key, mesh): &(String, crate::skinning::SkinnedMesh)| {
            let waits = !meshes.skin(mesh.node).update_when_offscreen;
            Some((batches.get(key)?.handle, waits))
        };
        self.skins = skins.iter().map(skin).collect();
    }

    fn batch(&self, key: &str) -> Option<(usize, crate::mesh_painter::Look)> {
        let at = self
            .keys
            .binary_search_by(|own| own.as_str().cmp(key))
            .ok()?;
        Some((at, self.looks[at]))
    }

    fn keep(&mut self, at: usize, node: u32, asset: Option<&str>, shown: Shown) {
        if self.objects.len() <= at {
            self.objects.resize_with(at + 1, || None);
        }
        self.objects[at] = Some(Slot {
            node,
            asset: asset.map(str::to_owned),
            at: place_of(asset),
            shown,
            given: None,
        });
    }

    /// Remember what an object is drawn with that has it from a script.
    fn keep_given(
        &mut self,
        object: &crate::RenderObject<'_>,
        look: crate::mesh_painter::Look,
        forgotten: u64,
    ) {
        let names = &mut self.names;
        let [model, material] = [object.model, object.material].map(|name| {
            let name = name?;
            if !names.contains(name) {
                names.insert(name.into());
            }
            names.get(name).cloned()
        });
        let slot = object
            .place
            .and_then(|at| self.objects.get_mut(at)?.as_mut());
        let Some(slot) = slot.filter(|slot| slot.is_of(object.node, object.asset)) else {
            return;
        };
        let batch = *self.given.entry(look.0).or_insert_with(|| {
            self.looks.push(look);
            self.instances.push(Vec::new());
            self.looks.len() - 1
        });
        slot.given = Some(FromScript {
            model,
            material,
            forgotten,
            batch,
            tint: look.1,
        });
    }
}

fn video_key(node: u32) -> String {
    format!("#video/{node}")
}

/// Whether a key with these held types its letter: Control and Command make
/// it an order, Alt Gr, which is Control and Alt together, does not.
fn types_text(held: winit::keyboard::ModifiersState) -> bool {
    !held.super_key() && (!held.control_key() || held.alt_key())
}

/// Map physical desktop buttons onto the host's normalized input slots.
/// Different physical buttons use different slots; ActionMap combines slots.
#[derive(Clone)]
pub struct DesktopControls {
    pub keyboard: Vec<(KeyCode, u16)>,
    pub mouse: Vec<(MouseButton, u16)>,
}

impl Default for DesktopControls {
    fn default() -> Self {
        Self {
            keyboard: vec![
                (KeyCode::KeyA, 0),
                (KeyCode::KeyD, 1),
                (KeyCode::KeyW, 2),
                (KeyCode::KeyS, 3),
            ],
            mouse: Vec::new(),
        }
    }
}

/// The winit key of a portable key name (`axiom_input::keys`).
pub fn key_code(name: &str) -> Option<KeyCode> {
    let letter = |c: char| {
        Some(match c {
            'A' => KeyCode::KeyA,
            'B' => KeyCode::KeyB,
            'C' => KeyCode::KeyC,
            'D' => KeyCode::KeyD,
            'E' => KeyCode::KeyE,
            'F' => KeyCode::KeyF,
            'G' => KeyCode::KeyG,
            'H' => KeyCode::KeyH,
            'I' => KeyCode::KeyI,
            'J' => KeyCode::KeyJ,
            'K' => KeyCode::KeyK,
            'L' => KeyCode::KeyL,
            'M' => KeyCode::KeyM,
            'N' => KeyCode::KeyN,
            'O' => KeyCode::KeyO,
            'P' => KeyCode::KeyP,
            'Q' => KeyCode::KeyQ,
            'R' => KeyCode::KeyR,
            'S' => KeyCode::KeyS,
            'T' => KeyCode::KeyT,
            'U' => KeyCode::KeyU,
            'V' => KeyCode::KeyV,
            'W' => KeyCode::KeyW,
            'X' => KeyCode::KeyX,
            'Y' => KeyCode::KeyY,
            'Z' => KeyCode::KeyZ,
            '0' => KeyCode::Digit0,
            '1' => KeyCode::Digit1,
            '2' => KeyCode::Digit2,
            '3' => KeyCode::Digit3,
            '4' => KeyCode::Digit4,
            '5' => KeyCode::Digit5,
            '6' => KeyCode::Digit6,
            '7' => KeyCode::Digit7,
            '8' => KeyCode::Digit8,
            '9' => KeyCode::Digit9,
            '`' => KeyCode::Backquote,
            '-' => KeyCode::Minus,
            '=' => KeyCode::Equal,
            '[' => KeyCode::BracketLeft,
            ']' => KeyCode::BracketRight,
            '\\' => KeyCode::Backslash,
            ';' => KeyCode::Semicolon,
            '\'' => KeyCode::Quote,
            ',' => KeyCode::Comma,
            '.' => KeyCode::Period,
            '/' => KeyCode::Slash,
            _ => return None,
        })
    };
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return letter(c);
    }
    Some(match name {
        "Space" => KeyCode::Space,
        "Enter" => KeyCode::Enter,
        "Tab" => KeyCode::Tab,
        "Backspace" => KeyCode::Backspace,
        "Shift" => KeyCode::ShiftLeft,
        "Ctrl" => KeyCode::ControlLeft,
        "Alt" => KeyCode::AltLeft,
        "Up" => KeyCode::ArrowUp,
        "Down" => KeyCode::ArrowDown,
        "Left" => KeyCode::ArrowLeft,
        "Right" => KeyCode::ArrowRight,
        "F1" => KeyCode::F1,
        "F2" => KeyCode::F2,
        "F3" => KeyCode::F3,
        "F4" => KeyCode::F4,
        "F5" => KeyCode::F5,
        "F6" => KeyCode::F6,
        "F7" => KeyCode::F7,
        "F8" => KeyCode::F8,
        "F9" => KeyCode::F9,
        "F10" => KeyCode::F10,
        "F11" => KeyCode::F11,
        "F12" => KeyCode::F12,
        "CapsLock" => KeyCode::CapsLock,
        "RightShift" => KeyCode::ShiftRight,
        "RightCtrl" => KeyCode::ControlRight,
        "RightAlt" => KeyCode::AltRight,
        "Numpad0" => KeyCode::Numpad0,
        "Numpad1" => KeyCode::Numpad1,
        "Numpad2" => KeyCode::Numpad2,
        "Numpad3" => KeyCode::Numpad3,
        "Numpad4" => KeyCode::Numpad4,
        "Numpad5" => KeyCode::Numpad5,
        "Numpad6" => KeyCode::Numpad6,
        "Numpad7" => KeyCode::Numpad7,
        "Numpad8" => KeyCode::Numpad8,
        "Numpad9" => KeyCode::Numpad9,
        "NumpadAdd" => KeyCode::NumpadAdd,
        "NumpadSubtract" => KeyCode::NumpadSubtract,
        "NumpadMultiply" => KeyCode::NumpadMultiply,
        "NumpadDivide" => KeyCode::NumpadDivide,
        "NumpadDecimal" => KeyCode::NumpadDecimal,
        "NumpadEnter" => KeyCode::NumpadEnter,
        _ => return None,
    })
}

impl DesktopControls {
    /// Controls for slot names (`slots[i]` drives control `i`), as compiled
    /// from project input settings.
    pub fn from_slots(slots: &[String]) -> Result<Self> {
        let mut controls = Self {
            keyboard: Vec::new(),
            mouse: Vec::new(),
        };
        for (slot, name) in slots.iter().enumerate() {
            let slot = u16::try_from(slot).map_err(|_| Error("too many input controls".into()))?;
            match name.as_str() {
                "MouseLeft" => controls.mouse.push((MouseButton::Left, slot)),
                "MouseRight" => controls.mouse.push((MouseButton::Right, slot)),
                "MouseMiddle" => controls.mouse.push((MouseButton::Middle, slot)),
                "Mouse4" => controls.mouse.push((MouseButton::Back, slot)),
                "Mouse5" => controls.mouse.push((MouseButton::Forward, slot)),
                // The runtime makes presses of the turns of the wheel.
                "WheelUp" | "WheelDown" => {}
                // Gamepads are devices of their own (see GamepadDevices).
                name if axiom_input::keys::is_pad_name(name) => {}
                _ => controls.keyboard.push((
                    key_code(name).ok_or_else(|| Error(format!("unknown key {name}")))?,
                    slot,
                )),
            }
        }
        controls.validate()?;
        Ok(controls)
    }

    pub fn validate(&self) -> Result<()> {
        let mut used = [false; axiom_input::MAX_CONTROLS];
        for (index, &(key, slot)) in self.keyboard.iter().enumerate() {
            if key == KeyCode::Escape
                || self.keyboard[..index]
                    .iter()
                    .any(|&(other, _)| other == key)
                || !reserve(&mut used, slot)
            {
                return Err(Error(
                    "invalid or duplicate desktop keyboard binding".into(),
                ));
            }
        }
        for (index, &(button, slot)) in self.mouse.iter().enumerate() {
            if self.mouse[..index]
                .iter()
                .any(|&(other, _)| other == button)
                || !reserve(&mut used, slot)
            {
                return Err(Error("invalid or duplicate desktop mouse binding".into()));
            }
        }
        Ok(())
    }

    fn key(&self, key: KeyCode) -> Option<u16> {
        self.keyboard
            .iter()
            .find_map(|&(code, slot)| (code == key).then_some(slot))
    }

    fn button(&self, button: MouseButton) -> Option<u16> {
        self.mouse
            .iter()
            .find_map(|&(code, slot)| (code == button).then_some(slot))
    }
}

fn reserve(used: &mut [bool], slot: u16) -> bool {
    let Some(value) = used.get_mut(usize::from(slot)) else {
        return false;
    };
    if *value {
        return false;
    }
    *value = true;
    true
}

/// Renderer and input state supplied by a native game host, not by an editor.
#[derive(Clone)]
pub struct DesktopSettings {
    pub camera: Camera3d,
    /// Authored editor-only nodes that must never produce a render batch.
    pub hidden_nodes: BTreeSet<u32>,
    pub culling: bool,
    pub materials: BTreeMap<String, MaterialSettings>,
    pub surfaces: MaterialLibrary,
    pub lighting: LightRig,
    pub local_enabled: bool,
    pub post: PostSettings,
    pub environment: EnvironmentSettings,
    /// Until the game says another one.
    pub fog: axiom_core::fog::Fog,
    /// Samples of each pixel at the edges, unless the player chose others.
    pub antialiasing: u32,
    pub shadows: ShadowSettings,
    pub normal_mapping: bool,
    pub controls: DesktopControls,
    pub window: DesktopWindow,
    /// Particle Systems by object id.
    pub particles: BTreeMap<u32, crate::particles::ParticleSettings>,
    /// Halos, lens flares, lines, trails, projectors and Visual Effects.
    pub effects: crate::effects::EffectComponents,
    /// Mesh Renderer / Skinned Mesh Renderer settings.
    pub meshes: crate::meshes::MeshComponents,
    /// Parent of each object with a parent (a Tilemap's Grid).
    pub parents: BTreeMap<u32, u32>,
    /// The camera object the game is seen through (Flare Layer, Skybox).
    pub view_camera: Option<u32>,
    /// The colour behind the scene (None: the camera's sky).
    pub background: Option<[f32; 3]>,
    /// The scene's light objects; with any, they light the game where they
    /// are instead of `lighting`.
    pub lights: Vec<crate::lights::SceneLight>,
    /// The scene's sounds: paths of clips, and sources that name them by
    /// their place there.
    #[cfg(feature = "audio")]
    pub sounds: (Vec<String>, Vec<crate::audio::SceneSource>),
    /// Reads the settings of objects that join the running game from what
    /// they were built from.
    pub part: Option<PartSettings>,
}

/// See [`DesktopSettings::part`].
pub type PartSettings = fn(&crate::growth::Content) -> Option<DesktopSettings>;

/// What the window shows of new objects, read off the frame.
struct Prepared {
    settings: DesktopSettings,
    batches: BTreeMap<String, Batch>,
    skins: Vec<(String, crate::skinning::SkinnedMesh)>,
}

/// The player window. With a title the window shows only it (a shipped
/// game); without one it shows the engine's status line.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWindow {
    pub title: Option<String>,
    pub size: [u32; 2],
    pub fullscreen: bool,
}

impl Default for DesktopWindow {
    fn default() -> Self {
        Self {
            title: None,
            size: [1280, 720],
            fullscreen: false,
        }
    }
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            camera: Camera3d {
                eye: [10.0, 17.0, 19.0],
                target: [0.0; 3],
                fov_degrees: 44.0,
                ..Default::default()
            },
            hidden_nodes: BTreeSet::new(),
            culling: true,
            materials: BTreeMap::new(),
            surfaces: MaterialLibrary::default(),
            lighting: LightRig::default(),
            local_enabled: false,
            post: PostSettings::default(),
            environment: EnvironmentSettings::default(),
            fog: Default::default(),
            antialiasing: 0,
            shadows: ShadowSettings::default(),
            normal_mapping: true,
            controls: DesktopControls::default(),
            window: DesktopWindow::default(),
            particles: BTreeMap::new(),
            effects: Default::default(),
            meshes: Default::default(),
            parents: BTreeMap::new(),
            view_camera: None,
            background: Some(axiom_render::scene3d::DEFAULT_BACKGROUND),
            lights: Vec::new(),
            #[cfg(feature = "audio")]
            sounds: Default::default(),
            part: None,
        }
    }
}

impl DesktopSettings {
    /// Add those of objects that joined.
    fn join(&mut self, other: &Self) {
        self.hidden_nodes.extend(&other.hidden_nodes);
        for (path, material) in &other.materials {
            self.materials.entry(path.clone()).or_insert(*material);
        }
        for (name, material) in &other.surfaces.materials {
            self.surfaces
                .materials
                .entry(name.clone())
                .or_insert_with(|| material.clone());
        }
        let assignments = other.surfaces.assignments.iter();
        self.surfaces
            .assignments
            .extend(assignments.map(|(node, name)| (*node, name.clone())));
        let particles = other.particles.iter();
        self.particles
            .extend(particles.map(|(node, settings)| (*node, settings.clone())));
        for id in other.effects.objects() {
            self.effects.copy_object(&other.effects, id, id);
        }
        for id in other.meshes.objects() {
            self.meshes.copy_object(&other.meshes, id, id);
        }
        self.parents.extend(&other.parents);
        self.lights.extend(other.lights.iter().cloned());
    }

    fn part_with(&mut self, gone: &BTreeSet<u32>) {
        let stays = |id: &u32| !gone.contains(id);
        self.hidden_nodes.retain(stays);
        self.surfaces.assignments.retain(|id, _| stays(id));
        self.particles.retain(|id, _| stays(id));
        self.effects.retain(|id| stays(&id));
        self.meshes.retain(|id| stays(&id));
        self.parents.retain(|id, _| stays(id));
        self.lights.retain(|light| stays(&light.node));
    }

    pub fn validate(&self) -> Result<()> {
        self.controls.validate()?;
        if self
            .window
            .size
            .iter()
            .any(|&side| !(64..=16384).contains(&side))
        {
            return Err(Error("invalid desktop window size".into()));
        }
        self.surfaces.validate()?;
        self.camera.view_projection(1.0)?;
        self.lighting.validate()?;
        self.post.validate()?;
        self.environment.validate()?;
        self.fog.validate()?;
        self.shadows.validate()?;
        for settings in self.particles.values() {
            settings.validate()?;
        }
        self.effects.validate(|_| true)?;
        Ok(())
    }

    fn apply(&self, renderer: &mut Renderer3d) -> Result<()> {
        renderer.set_culling(self.culling);
        renderer.set_normal_mapping(self.normal_mapping);
        renderer.set_lighting(self.lighting.directional)?;
        renderer.set_suns(&self.lighting.more)?;
        renderer.set_local_lights(if self.local_enabled {
            &self.lighting.local
        } else {
            &[]
        })?;
        renderer.set_post_settings(self.post)?;
        renderer.set_environment(self.environment)?;
        renderer.set_fog(self.fog)?;
        renderer.set_shadows(self.shadows)
    }
}

/// Host-provided native presentation, evaluated against the current game.
/// Neither callback changes simulation state or needs editor services.
#[derive(Default, Clone, Copy)]
pub struct Presentation {
    pub camera: Option<fn(&crate::Game, &mut Camera3d) -> Result<()>>,
    pub title: Option<fn(&crate::Game) -> String>,
}

/// The rest of a scene that was got ready, for the thread of the window.
pub type SceneReady = Box<dyn FnOnce() -> Result<DesktopGame> + Send>;

/// Gets another scene file ready by its name in the project, on a thread of
/// its own while the game goes on.
pub type SceneLoader = Arc<dyn Fn(&str) -> Result<SceneReady> + Send + Sync>;

/// What the Audio Sources of a scene are made of.
#[cfg(feature = "device-audio")]
pub struct SceneSounds {
    pub paths: Vec<String>,
    pub sources: Vec<crate::audio::SceneSource>,
    pub listener: crate::audio::SceneListener,
}

/// A scene on its way.
struct Coming {
    name: String,
    ready: std::sync::mpsc::Receiver<Result<SceneReady>>,
    /// Once it is read: the scene and its pictures that the card lacks and
    /// that it has.
    here: Option<Box<Arrived>>,
}

struct Arrived {
    game: DesktopGame,
    /// Its pictures and meshes, once the card has them: another thread gives
    /// them to it, while this scene goes on. The card's interface is closed
    /// as long as a frame is being shown, and would keep a tick waiting.
    given: Option<std::sync::mpsc::Receiver<Result<Given>>>,
}

/// What the card has of a scene that is on its way.
struct Given {
    pictures: Vec<axiom_render::gpu3d::HeldPicture>,
    meshes: Vec<axiom_render::gpu3d::HeldMesh>,
    skins: Vec<axiom_render::gpu3d::HeldSkin>,
    effects: axiom_render::gpu3d::HeldEffects,
    looks: Looks,
}

/// Pictures of effects and the interface with its letters, on the card.
struct Looks {
    textures: crate::effects::EffectTextures,
    canvas: crate::ui_canvas::CanvasPainter,
    errors: Vec<String>,
}

/// A scene that is read and started, with its meshes and pictures decoded:
/// all that needs neither the window nor the graphics card.
pub struct LoadedGame {
    root: std::path::PathBuf,
    runtime: GameRuntime,
    settings: DesktopSettings,
    batches: BTreeMap<String, Batch>,
    skins: Vec<(String, crate::skinning::SkinnedMesh)>,
    particles: crate::particles::SceneParticles,
    effects: crate::effects::SceneEffects,
}

pub struct DesktopGame {
    runtime: GameRuntime,
    settings: DesktopSettings,
    presentation: Presentation,
    batches: BTreeMap<String, Batch>,
    /// The batch each object was drawn with, for the asset it had then.
    /// The view and projection of the last frame.
    view: Option<glam::Mat4>,
    slots: Slots,
    /// That there are too many lamps with shadows.
    lamps_told: bool,
    suns: crate::lights::SunWatch,
    batch_keys: std::collections::HashMap<u32, (Option<String>, String, bool)>,
    /// Skinned objects: batch key and deformation; the game tick they
    /// were last deformed at.
    skins: Vec<(String, crate::skinning::SkinnedMesh)>,
    skin_stamp: Option<(u64, u64)>,
    /// Kept until the first frame binds them.
    held_skins: Vec<axiom_render::gpu3d::HeldSkin>,
    /// Cloth stamps already uploaded, by object.
    cloth_stamps: BTreeMap<u32, u64>,
    particles: crate::particles::SceneParticles,
    effects: crate::effects::SceneEffects,
    effect_textures: crate::effects::EffectTextures,
    effect_steps: Vec<axiom_render::effects::VisualEffectDraw>,
    /// Video Player clips and frames.
    videos: crate::video_render::VideoFrames,
    /// UI Documents drawn over the game.
    ui: crate::ui_render::UiDocuments,
    /// Canvas (uGUI) objects drawn over (or in) the game.
    canvas: crate::ui_canvas::CanvasPainter,
    texts: crate::text_mesh::TextMeshPainter,
    /// Meshes scripts made, and their instances of this frame.
    meshes: crate::mesh_painter::MeshPainter,
    mesh_instances: BTreeMap<u32, Vec<Instance3d>>,
    library: Arc<axiom_assets::surfaces::MaterialLibrary>,
    /// Project folder (projector images are loaded from it).
    root: std::path::PathBuf,
    /// The mouse over the window and the camera of the last frame, for
    /// the Event System.
    pointer: crate::events::PointerInput,
    last_camera: Option<Camera3d>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    /// The lights and shadows the renderer has.
    lit: Option<(LightRig, ShadowSettings)>,
    /// The cursor as the window shows it.
    cursor: crate::Cursor,
    /// The clipboard, once something was copied or pasted.
    clipboard: Option<arboard::Clipboard>,
    modifiers: winit::keyboard::ModifiersState,
    /// Starts another scene (`ctx.load_scene`).
    loader: Option<SceneLoader>,
    coming: Option<Coming>,
    /// Where `ctx.save` values are kept.
    saves: Option<std::path::PathBuf>,
    save_files: Option<Arc<crate::saves::SaveFiles>>,
    /// What the player chose, as far as the window and the file know.
    chosen: crate::app::AppChoices,
    pace: crate::app::Pace,
    guard: screen::SyncGuard,
    /// When the monitor was last asked for its rate.
    monitor_seen: Option<Instant>,
    stall: screen::StallWatch,
    remedy: Option<screen::Remedy>,
    /// Graphics APIs whose screen took no frames.
    failed: wgpu::Backends,
    input_at: Option<Instant>,
    /// Whether the window has the focus.
    active: bool,
    log: Option<screen::FrameLog>,
    proxy: Option<EventLoopProxy<FrameReady>>,
    /// Since when the shaders of a new scene are compiled: its game begins
    /// when they are there.
    loading: Option<Instant>,
    /// No picture of this scene has been drawn yet.
    fresh: bool,
    /// What the opening took, until it is told.
    steps: Option<Steps>,
    /// When a frame was last drawn: effects go on by the time since.
    shown_at: Instant,
    /// Since when no picture could be drawn, and what was told of it.
    dark: Option<(Instant, String)>,
    /// A script ended the game.
    quit: bool,
    last: Instant,
    error: Option<Error>,
    #[cfg(feature = "gamepad")]
    gamepad: Option<gamepad::GamepadInput>,
    /// Project gamepads, one input device each.
    #[cfg(feature = "gamepad")]
    gamepads: Option<gamepad::GamepadDevices>,
    #[cfg(feature = "gamepad")]
    focused: bool,
    #[cfg(feature = "device-audio")]
    audio: Option<crate::audio::DeviceGameAudio>,
    #[cfg(feature = "device-audio")]
    audio_synced: Option<(u64, u64)>,
    #[cfg(feature = "device-audio")]
    scene_audio: Option<crate::audio::DeviceSceneAudio>,
    /// What this scene sounds like, for the device of the one before.
    #[cfg(feature = "device-audio")]
    sounds: Option<SceneSounds>,
}

/// How long a game goes on without a picture.
const MOST_DARK: Duration = Duration::from_secs(10);

/// A game goes on after this long when the screen gives no frame.
const LONGEST_BEAT: Duration = Duration::from_millis(50);

/// A game begins after this long also without all of its shaders.
const LONGEST_LOADING: Duration = Duration::from_secs(20);

/// What a window shows until there is a picture, linear.
const OPENING_COLOR: [f64; 3] = [0.011, 0.012, 0.016];

/// The thread that waits for the screen has a frame.
struct FrameReady;

/// The camera of this frame: the main camera object where the game has it
/// now, then the host's own changes.
fn frame_camera(
    settings: &DesktopSettings,
    presentation: &Presentation,
    game: &crate::Game,
) -> Result<Camera3d> {
    let mut camera = settings.camera;
    let start = camera;
    if let Some(node) = settings.view_camera {
        game.follow_camera(node, &mut camera);
        if let Some(look) = game.look(node).and_then(|look| look.camera) {
            look.give(&mut camera);
        }
    }
    if let Some(update) = presentation.camera {
        update(game, &mut camera)?;
    }
    // A picture from the start is better than none.
    Ok(if camera.view_projection(1.0).is_ok() {
        camera
    } else {
        start
    })
}

impl DesktopGame {
    /// Decode assets and validate settings before opening any GPU or window.
    pub fn new(root: &Path, runtime: GameRuntime, settings: DesktopSettings) -> Result<Self> {
        Self::load(root, runtime, settings).map(Self::from_loaded)
    }

    /// The part of [`Self::new`] that takes long and may be on any thread.
    pub fn load(
        root: &Path,
        mut runtime: GameRuntime,
        settings: DesktopSettings,
    ) -> Result<LoadedGame> {
        // A mistake in one script does not end a person's game.
        runtime.set_script_errors_stop(false);
        runtime.set_real_time(true);
        runtime.set_smooth(true);
        let result = Self::prepare(root, runtime.game(), &settings);
        let mut particles = crate::particles::SceneParticles::default();
        let mut effects = crate::effects::SceneEffects::default();
        let (batches, mut skins) = match result.and_then(|prepared| {
            particles.sync(&settings.particles)?;
            effects.sync(&settings.effects)?;
            effects.set_parents(settings.parents.clone());
            effects.set_view_camera(settings.view_camera);
            Ok(prepared)
        }) {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = runtime.shutdown();
                return Err(error);
            }
        };
        // Skinned Mesh Renderer quality: bones per vertex.
        for (_, mesh) in &mut skins {
            mesh.set_max_influences(settings.meshes.skin(mesh.node).quality.bones());
        }
        // Objects that join later are read off the frame.
        if let Some(part) = settings.part {
            let folder = root.to_owned();
            runtime.set_preparer(Arc::new(move |game, content| {
                let mut settings =
                    part(content).ok_or_else(|| Error("unknown new objects".into()))?;
                let (batches, mut skins) = Self::prepare(&folder, game, &settings)?;
                for (_, mesh) in &mut skins {
                    mesh.set_max_influences(settings.meshes.skin(mesh.node).quality.bones());
                }
                settings.part = None;
                Ok(Box::new(Prepared {
                    settings,
                    batches,
                    skins,
                }))
            }));
        }
        Ok(LoadedGame {
            root: root.to_owned(),
            runtime,
            settings,
            batches,
            skins,
            particles,
            effects,
        })
    }

    /// The rest of [`Self::new`].
    pub fn from_loaded(loaded: LoadedGame) -> Self {
        let LoadedGame {
            root,
            mut runtime,
            settings,
            batches,
            skins,
            particles,
            effects,
        } = loaded;
        let root = &root;
        let mut videos = crate::video_render::VideoFrames::default();
        let mut ui = crate::ui_render::UiDocuments::default();
        for error in videos
            .sync(None, root, &settings.effects)
            .into_iter()
            .chain(ui.load(root, &settings.effects))
        {
            eprintln!("{error}");
        }
        let mut canvas = crate::ui_canvas::CanvasPainter::default();
        canvas.set_root(root);
        let mut texts = crate::text_mesh::TextMeshPainter::default();
        texts.set_root(root);
        // What the scene has too many of was told when it was read.
        let lights = runtime.game().live_lights(&settings.lights);
        let suns = crate::lights::SunWatch::after(&lights);
        // Every run rolls other random numbers.
        runtime.set_random_seed(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |time| time.as_nanos() as u64),
        );
        Self {
            videos,
            ui,
            canvas,
            texts,
            meshes: Default::default(),
            mesh_instances: BTreeMap::new(),
            library: Arc::new(settings.surfaces.clone()),
            runtime,
            settings,
            presentation: Presentation::default(),
            batches,
            batch_keys: Default::default(),
            slots: Default::default(),
            lamps_told: false,
            suns,
            view: None,
            skins,
            skin_stamp: None,
            cloth_stamps: BTreeMap::new(),
            particles,
            effects,
            effect_textures: Default::default(),
            effect_steps: Vec::new(),
            root: root.to_path_buf(),
            pointer: Default::default(),
            last_camera: None,
            window: None,
            held_skins: Vec::new(),
            renderer: None,
            lit: None,
            cursor: crate::Cursor::default(),
            clipboard: None,
            modifiers: Default::default(),
            loader: None,
            coming: None,
            saves: None,
            save_files: None,
            chosen: Default::default(),
            pace: Default::default(),
            guard: Default::default(),
            monitor_seen: None,
            stall: Default::default(),
            remedy: None,
            failed: wgpu::Backends::empty(),
            input_at: None,
            active: true,
            log: None,
            proxy: None,
            loading: None,
            fresh: false,
            steps: None,
            shown_at: Instant::now(),
            dark: None,
            quit: false,
            last: Instant::now(),
            error: None,
            #[cfg(feature = "gamepad")]
            gamepad: None,
            #[cfg(feature = "gamepad")]
            gamepads: None,
            #[cfg(feature = "gamepad")]
            focused: false,
            #[cfg(feature = "device-audio")]
            audio: None,
            #[cfg(feature = "device-audio")]
            audio_synced: None,
            #[cfg(feature = "device-audio")]
            scene_audio: None,
            #[cfg(feature = "device-audio")]
            sounds: None,
        }
    }

    /// Select game-specific camera and window title providers before running.
    pub fn with_presentation(mut self, presentation: Presentation) -> Self {
        self.presentation = presentation;
        self
    }

    #[allow(clippy::type_complexity)]
    fn prepare(
        root: &Path,
        game: &crate::Game,
        settings: &DesktopSettings,
    ) -> Result<(
        BTreeMap<String, Batch>,
        Vec<(String, crate::skinning::SkinnedMesh)>,
    )> {
        settings.validate()?;
        let mut store = AssetStore::default();
        let mut batches = BTreeMap::new();
        batches.insert(
            String::new(),
            Batch {
                asset: None,
                settings: MaterialSettings::default(),
                shader: None,
                handle: 0,
                like: None,
                skin: None,
                skin_stamp: None,
            },
        );
        for path in game.asset_paths() {
            if !batches.contains_key(path) {
                let id = store.load(root, Path::new(path))?;
                let asset = store.get(id)?;
                let material = settings
                    .materials
                    .get(path)
                    .copied()
                    .unwrap_or_else(|| MaterialSettings::from_manifest(&asset.material));
                material.validate(asset.normal_texture.is_some())?;
                batches.insert(
                    path.into(),
                    Batch {
                        asset: Some(asset),
                        settings: material,
                        shader: None,
                        handle: 0,
                        like: None,
                        skin: None,
                        skin_stamp: None,
                    },
                );
            }
        }
        for (node, path) in game.mesh_objects() {
            if let Some(material) = settings.surfaces.for_node(node) {
                let key = settings.surfaces.key(path, node).into_owned();
                if batches.contains_key(&key) {
                    continue;
                }
                let base = batches
                    .get(path)
                    .and_then(|batch| batch.asset.as_ref())
                    .ok_or_else(|| Error("missing surface mesh".into()))?;
                let resolved = material.resolve(root, base)?;
                batches.insert(
                    key,
                    Batch {
                        asset: Some(Arc::new(resolved.asset)),
                        settings: material.settings(),
                        shader: surface_shader(root, material)?,
                        handle: 0,
                        like: None,
                        skin: None,
                        skin_stamp: None,
                    },
                );
            }
        }
        // Each skinned object draws its own deformed copy of the mesh, with
        // the material assigned to it.
        let hierarchy: Vec<(u32, Option<u32>, String)> = game
            .hierarchy()
            .map(|(id, parent, name)| (id, parent, name.to_owned()))
            .collect();
        let nodes: Vec<crate::skinning::SkinNode<'_>> = hierarchy
            .iter()
            .map(|(id, parent, name)| crate::skinning::SkinNode {
                id: *id,
                parent: *parent,
                name,
            })
            .collect();
        let tree = crate::skinning::BoneTree::new(&nodes);
        let mut skins = Vec::new();
        let mut files = crate::skinning::SkinFiles::default();
        for (node, path) in game.mesh_objects() {
            let Some(batch) = batches.get(settings.surfaces.key(path, node).as_ref()) else {
                continue;
            };
            let Some(asset) = &batch.asset else {
                continue;
            };
            let Some(mesh) =
                crate::skinning::SkinnedMesh::bind_in(root, &tree, node, asset, &mut files)?
            else {
                continue;
            };
            let key = format!("#skin/{node}");
            let skinned = Batch {
                like: Some(settings.surfaces.key(path, node).into_owned()),
                ..batch.copy()
            };
            batches.insert(key.clone(), skinned);
            skins.push((key, mesh));
        }
        // Each Cloth object draws its own simulated copy of the mesh.
        let cloths: BTreeMap<u32, bool> = game
            .physics()
            .into_iter()
            .flat_map(|physics| physics.cloths())
            .map(|cloth| (cloth.node, cloth.both_sides()))
            .collect();
        for (node, path) in game.mesh_objects() {
            let Some(&both_sides) = cloths.get(&node) else {
                continue;
            };
            let Some(batch) = batches.get(settings.surfaces.key(path, node).as_ref()) else {
                continue;
            };
            let mut cloth = batch.copy();
            if both_sides {
                cloth.settings.sides = axiom_assets::Sides::Both;
            }
            batches.insert(format!("#cloth/{node}"), cloth);
        }
        // A Video Player on an object's material draws a copy of its mesh
        // whose texture is the video.
        for (node, path) in game.mesh_objects() {
            let material = settings
                .effects
                .video_players
                .get(&node)
                .is_some_and(|video| {
                    video.render_mode == crate::effects::VideoRenderMode::MaterialOverride
                });
            if !material {
                continue;
            }
            let Some(batch) = batches
                .get(settings.surfaces.key(path, node).as_ref())
                .filter(|batch| batch.asset.is_some())
            else {
                continue;
            };
            let video = Batch {
                shader: None,
                ..batch.copy()
            };
            batches.insert(video_key(node), video);
        }
        Ok((batches, skins))
    }

    /// Attach explicit audio content before starting the desktop loop.
    /// The CPAL stream owns its mixer; it is dropped with the desktop host.
    #[cfg(feature = "device-audio")]
    pub fn with_audio(
        mut self,
        root: &Path,
        definition: &crate::audio::AudioDefinition,
    ) -> Result<Self> {
        match definition.open_device(root, self.runtime.game()) {
            Ok(audio) => {
                self.audio = Some(audio);
                self.audio_synced = None;
                Ok(self)
            }
            Err(error) => {
                let _ = self.runtime.shutdown();
                Err(error)
            }
        }
    }

    /// Play the scene's Audio Sources (listener: the rendered camera).
    #[cfg(feature = "device-audio")]
    /// The sound of a scene that comes after another one: it goes on with the
    /// device that is open.
    #[cfg(feature = "device-audio")]
    pub fn with_sounds(mut self, sounds: SceneSounds) -> Self {
        self.sounds = Some(sounds);
        self
    }

    #[cfg(feature = "device-audio")]
    pub fn with_scene_audio(mut self, audio: crate::audio::DeviceSceneAudio) -> Self {
        self.scene_audio = Some(audio);
        self
    }

    #[cfg(feature = "device-audio")]
    fn sync_audio(&mut self) -> Result<()> {
        if let Some(audio) = &mut self.audio {
            audio.check_device()?;
            let game = self.runtime.game();
            let stamp = (game.reset_epoch(), game.world().tick());
            if self.audio_synced != Some(stamp) && audio.try_sync(game)?.is_some() {
                self.audio_synced = Some(stamp);
            }
        }
        Ok(())
    }

    /// Install a native skin for an asset batch. The rig and mesh share model
    /// space; all instances of this batch share a pose. Call before run().
    pub fn with_skin(
        mut self,
        asset_path: &str,
        rig: &axiom_scene::Scene,
        clip: Clip,
        definition: SkinDefinition,
    ) -> Result<Self> {
        let result = (|| {
            if self.batches.keys().any(|key| {
                key.split_once('\0')
                    .is_some_and(|(path, _)| path == asset_path)
            }) {
                return Err(Error(
                    "skin and custom surface variants are not supported together yet".into(),
                ));
            }
            let batch = self
                .batches
                .get_mut(asset_path)
                .ok_or_else(|| Error("unknown desktop skin asset".into()))?;
            let asset = batch
                .asset
                .as_ref()
                .ok_or_else(|| Error("skin requires an authored mesh".into()))?;
            batch.skin = Some(SkinPlayer::new(&asset.mesh, rig, clip, definition)?);
            batch.skin_stamp = None;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.runtime.shutdown();
            return Err(error);
        }
        Ok(self)
    }

    /// Open an optional physical controller adapter. The supplied action map
    /// must bind its slots (gamepad_movement_map for the default mapping).
    /// Read the project's gamepad controls (`PadSouth`, …) from up to four
    /// gamepads, each its own device. Without a gamepad system the game
    /// runs on (the reason is returned).
    #[cfg(feature = "gamepad")]
    pub fn with_gamepads(mut self, slots: &[String]) -> (Self, Option<Error>) {
        match gamepad::GamepadDevices::new(slots) {
            Ok(pads) => {
                self.gamepads = pads;
                (self, None)
            }
            Err(error) => (self, Some(error)),
        }
    }

    #[cfg(feature = "gamepad")]
    pub fn with_gamepad(mut self, controls: GamepadControls) -> Result<Self> {
        match gamepad::GamepadInput::new(controls, &self.settings.controls) {
            Ok(input) => {
                self.gamepad = Some(input);
                Ok(self)
            }
            Err(error) => {
                let _ = self.runtime.shutdown();
                Err(error)
            }
        }
    }

    /// Replace an authored asset batch with a directly imported skinned
    /// glTF primitive, retaining game node placement and independent physics.
    #[cfg(feature = "gltf-skin")]
    pub fn with_imported_skin(
        mut self,
        asset_path: &str,
        imported: axiom_animation::gltf_skin::ImportedSkin,
    ) -> Result<Self> {
        let result = (|| {
            let batch = self
                .batches
                .get_mut(asset_path)
                .filter(|batch| batch.asset.is_some())
                .ok_or_else(|| Error("unknown authored skin asset".into()))?;
            let player = imported.player()?;
            let settings = MaterialSettings::from_manifest(&imported.asset.material);
            settings.validate(imported.asset.normal_texture.is_some())?;
            batch.asset = Some(Arc::new(imported.asset));
            batch.settings = settings;
            batch.skin = Some(player);
            batch.skin_stamp = None;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = self.runtime.shutdown();
            return Err(error);
        }
        Ok(self)
    }

    /// Run the native desktop event loop on the calling thread.
    pub fn run(self) -> Result<()> {
        run_host(Host {
            start: Instant::now(),
            opening: None,
            game: Some(self),
            proxy: None,
            error: None,
        })
    }

    /// A renderer for the window with the scene's assets uploaded.
    fn create_renderer(&mut self, window: &Arc<Window>) -> Result<Renderer3d> {
        let mut renderer = if self.failed.is_empty() {
            create_renderer(window.clone())?
        } else {
            pollster::block_on(Renderer3d::new_without(window.clone(), self.failed))?
        };
        if let Some(proxy) = self.proxy.clone() {
            wait_apart(&mut renderer, proxy)?;
        }
        self.dress(renderer, None)
    }

    /// The scene's assets in a renderer that has none.
    fn dress(&mut self, mut renderer: Renderer3d, looks: Option<Looks>) -> Result<Renderer3d> {
        self.settings.apply(&mut renderer)?;
        // What the renderer before this one had.
        self.lit = None;
        self.effect_textures = Default::default();
        let given = looks.is_some();
        if let Some(looks) = looks {
            self.effect_textures = looks.textures;
            self.canvas = looks.canvas;
            looks.errors.iter().for_each(|error| eprintln!("{error}"));
        }
        for error in self.effect_textures.sync(
            &mut renderer,
            &self.root,
            self.effects.components(),
            self.particles.images(),
        ) {
            eprintln!("{error}");
        }
        self.videos.unload(&mut renderer);
        self.ui.unload(&mut renderer);
        if !given {
            self.canvas.unload(&mut renderer);
        }
        self.texts.unload(&mut renderer);
        // It belongs to the renderer before this one.
        self.meshes = Default::default();
        // New copies of the deformed meshes start in their authored shape.
        self.skin_stamp = None;
        self.cloth_stamps.clear();
        for (_, mesh) in &mut self.skins {
            mesh.reset();
        }
        self.slots.ready = false;
        let (copies, whole): (Vec<_>, Vec<_>) = std::mem::take(&mut self.batches)
            .into_iter()
            .partition(|(_, batch)| batch.like.is_some());
        for (key, mut batch) in whole.into_iter().chain(copies) {
            batch.upload_beside(&mut renderer, &self.batches)?;
            self.batches.insert(key, batch);
        }
        renderer.set_vsync(self.chosen.vsync.unwrap_or(true));
        renderer.set_texture_quality(self.chosen.textures());
        renderer.set_samples(self.samples());
        renderer.set_reflections(
            self.chosen
                .reflections
                .map(axiom_render::environment::Reflections::level),
        );
        renderer.warm();
        self.loading = Some(Instant::now());
        self.guard.restart();
        self.monitor_seen = None;
        Ok(renderer)
    }

    fn samples(&self) -> u32 {
        let chosen = self.chosen.antialiasing;
        chosen.unwrap_or(self.settings.antialiasing)
    }

    /// Show objects that joined the game and let go of those that left.
    fn grow(&mut self) -> Result<()> {
        let news = self.runtime.game().drain_growth();
        if news.is_empty() {
            return Ok(());
        }
        for change in news {
            match change {
                Growth::Joined(_, ready) => {
                    let Some(ready) = ready.and_then(|ready| ready.downcast::<Prepared>().ok())
                    else {
                        continue;
                    };
                    self.settings.join(&ready.settings);
                    let (copies, whole): (Vec<_>, Vec<_>) = ready
                        .batches
                        .into_iter()
                        .partition(|(_, batch)| batch.like.is_some());
                    for (key, mut batch) in whole.into_iter().chain(copies) {
                        if self.batches.contains_key(&key) {
                            continue;
                        }
                        if let Some(renderer) = &mut self.renderer {
                            batch.upload_beside(renderer, &self.batches)?;
                        }
                        self.batches.insert(key, batch);
                    }
                    self.skins.extend(ready.skins);
                    #[cfg(feature = "device-audio")]
                    if let Some(audio) = &mut self.scene_audio {
                        let (paths, sources) = ready.settings.sounds;
                        audio.grow(&paths, sources)?;
                    }
                }
                // Nothing one sees or hears.
                Growth::Body(_) => {}
                Growth::Changed {
                    node,
                    content,
                    ready,
                    sound,
                } => {
                    let Some(settings) = self.settings.part.and_then(|part| part(&content)) else {
                        continue;
                    };
                    self.settings.part_with(&BTreeSet::from([node]));
                    self.settings.join(&settings);
                    self.batch_keys.remove(&node);
                    // Cloth and videos draw a mesh of their own.
                    for key in [format!("#cloth/{node}"), video_key(node)] {
                        if let (Some(old), Some(renderer)) =
                            (self.batches.remove(&key), &mut self.renderer)
                        {
                            if old.asset.is_some() {
                                self.meshes.forget(renderer, old.handle)?;
                                renderer.unload_asset(old.handle)?;
                            }
                        }
                    }
                    self.cloth_stamps.remove(&node);
                    let ready = ready.and_then(|ready| ready.downcast::<Prepared>().ok());
                    for (key, mut batch) in ready.into_iter().flat_map(|ready| ready.batches) {
                        if !key.starts_with("#cloth/") && !key.starts_with("#video/") {
                            continue;
                        }
                        if let Some(renderer) = &mut self.renderer {
                            batch.upload(renderer)?;
                        }
                        self.batches.insert(key, batch);
                    }
                    #[cfg(feature = "device-audio")]
                    if let Some(audio) = self.scene_audio.as_mut().filter(|_| sound) {
                        audio.part_with(|id| id == node)?;
                        let (paths, sources) = settings.sounds;
                        audio.grow(&paths, sources)?;
                    }
                    #[cfg(not(feature = "device-audio"))]
                    let _ = sound;
                }
                Growth::Left(gone) => {
                    self.settings.part_with(&gone);
                    self.skins.retain(|(_, mesh)| !gone.contains(&mesh.node));
                    self.batch_keys.retain(|node, _| !gone.contains(node));
                    self.cloth_stamps.retain(|node, _| !gone.contains(node));
                    #[cfg(feature = "device-audio")]
                    if let Some(audio) = &mut self.scene_audio {
                        audio.part_with(|node| gone.contains(&node))?;
                    }
                    self.drop_batches()?;
                }
            }
        }
        self.slots.ready = false;
        // They wait for the next deformation in their new places.
        self.skin_stamp = None;
        self.library = Arc::new(self.settings.surfaces.clone());
        self.particles.sync(&self.settings.particles)?;
        self.effects.sync(&self.settings.effects)?;
        self.effects.set_parents(self.settings.parents.clone());
        let mut errors =
            self.videos
                .sync(self.renderer.as_mut(), &self.root, &self.settings.effects);
        errors.extend(self.ui.load(&self.root, &self.settings.effects));
        if let Some(renderer) = &mut self.renderer {
            errors.extend(self.effect_textures.sync(
                renderer,
                &self.root,
                self.effects.components(),
                self.particles.images(),
            ));
        }
        for error in errors {
            eprintln!("{error}");
        }
        Ok(())
    }

    /// Unload what no object of the game shows any more.
    fn drop_batches(&mut self) -> Result<()> {
        let game = self.runtime.game();
        let mut used: BTreeSet<String> = game.asset_paths().map(str::to_owned).collect();
        used.insert(String::new());
        for (node, path) in game.mesh_objects() {
            used.insert(self.settings.surfaces.key(path, node).into_owned());
            used.extend([
                format!("#skin/{node}"),
                format!("#cloth/{node}"),
                video_key(node),
            ]);
        }
        let gone: Vec<String> = self
            .batches
            .keys()
            .filter(|key| !used.contains(*key))
            .cloned()
            .collect();
        for key in gone {
            let batch = self.batches.remove(&key);
            if let (Some(batch), Some(renderer)) = (batch, &mut self.renderer) {
                if batch.asset.is_some() {
                    self.meshes.forget(renderer, batch.handle)?;
                    renderer.unload_asset(batch.handle)?;
                }
            }
        }
        Ok(())
    }

    /// The event loop begins with this game.
    fn enter(&mut self, proxy: Option<EventLoopProxy<FrameReady>>) {
        self.proxy = proxy;
        if self.log.is_none() {
            self.log = screen::FrameLog::from_env();
        }
    }

    /// Start other scenes with `loader` when scripts ask for them.
    pub fn with_scene_loader(mut self, loader: SceneLoader) -> Self {
        self.loader = Some(loader);
        self
    }

    /// Keep the values scripts save in this file.
    pub fn with_saves(mut self, path: std::path::PathBuf) -> Self {
        let (files, saved) = crate::saves::SaveFiles::open(path.clone());
        self.runtime.set_saved(saved);
        self.save_files = Some(Arc::new(files));
        self.chosen = crate::app::AppChoices::load(&path);
        self.runtime.set_app_choices(self.chosen.clone());
        self.saves = Some(path);
        self
    }

    /// What scripts asked of the window: console lines, the cursor, saved
    /// values, another scene.
    fn serve_scripts(&mut self) -> Result<()> {
        use crate::behaviors::LogKind;
        for line in self.runtime.game().drain_script_logs() {
            let kind = match line.kind {
                LogKind::Info => "",
                LogKind::Warning => "warning: ",
                LogKind::Error => "error: ",
                LogKind::Fault => "error, the script is switched off: ",
            };
            let path = match line.path.as_str() {
                "" => String::new(),
                path => format!("{path}: "),
            };
            eprintln!("{path}{kind}{}", line.text);
        }
        if let Some(files) = &self.save_files {
            files.store(self.runtime.game().take_save_changes());
            self.runtime.game().settle_saves(files.take_written());
            for error in files.take_errors() {
                eprintln!("{error}");
            }
        }
        let cursor = self.runtime.game().cursor();
        if let Some(window) = self.window.as_ref().filter(|_| cursor != self.cursor) {
            use winit::window::CursorGrabMode;
            window.set_cursor_visible(cursor.visible);
            let grabbed = if cursor.locked {
                window
                    .set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
            } else {
                window.set_cursor_grab(CursorGrabMode::None)
            };
            if let Err(error) = grabbed {
                eprintln!("the cursor cannot be locked: {error}");
            }
            self.cursor = cursor;
        }
        for request in self.runtime.game().drain_host_requests() {
            match request {
                crate::HostRequest::Quit => self.quit = true,
                crate::HostRequest::LoadScene(path) => {
                    if let Err(error) = self.load_scene(path.clone()) {
                        eprintln!("load_scene {path}: {error}");
                        self.runtime.game().scene_not_loaded();
                    }
                }
            }
        }
        self.follow_scene();
        Ok(())
    }

    /// Do what scripts chose of the window and keep it for the next start.
    fn serve_choices(&mut self) {
        if let Some(window) = &self.window {
            let size = window.inner_size();
            let full = window.fullscreen().is_some();
            self.runtime.set_window([size.width, size.height], full);
        }
        if *self.runtime.game().app_choices() == self.chosen {
            return;
        }
        let new = self.runtime.game().app_choices().clone();
        let old = std::mem::replace(&mut self.chosen, new);
        let new = &self.chosen;
        if let Some(window) = &self.window {
            let full = new.fullscreen.unwrap_or(self.settings.window.fullscreen);
            let turned = full != window.fullscreen().is_some();
            if turned {
                window.set_fullscreen(full.then_some(winit::window::Fullscreen::Borderless(None)));
            }
            // The size waits until the window has one.
            if let (false, Some([width, height])) = (full, new.window_size) {
                if turned || old.window_size != new.window_size {
                    let size = winit::dpi::PhysicalSize::new(width, height);
                    let _ = window.request_inner_size(size);
                }
            }
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_texture_quality(new.textures());
            let own = self.settings.antialiasing;
            renderer.set_samples(new.antialiasing.unwrap_or(own));
            renderer.set_reflections(
                new.reflections
                    .map(axiom_render::environment::Reflections::level),
            );
        }
        if let (Some(renderer), true) = (&mut self.renderer, old.vsync != new.vsync) {
            renderer.set_vsync(new.vsync.unwrap_or(true));
            self.guard.restart();
            self.monitor_seen = None;
        }
        if let Some(saves) = &self.saves {
            if let Err(error) = crate::save_file(&crate::app::AppChoices::file(saves), new) {
                eprintln!("the settings could not be saved: {error}");
            }
        }
    }

    /// Get another scene ready while this one goes on.
    fn load_scene(&mut self, name: String) -> Result<()> {
        let loader = self
            .loader
            .clone()
            .ok_or_else(|| Error("this host plays one scene".into()))?;
        let (tell, ready) = std::sync::mpsc::channel();
        let wanted = name.clone();
        std::thread::Builder::new()
            .name("axiom-scene".into())
            .spawn(move || {
                // Nobody listens when yet another scene was asked for.
                let _ = tell.send(loader(&wanted));
            })
            .map_err(|error| Error(format!("the scene needs a thread: {error}")))?;
        self.coming = Some(Coming {
            name,
            ready,
            here: None,
        });
        Ok(())
    }

    /// Go on to the scene that was asked for, once it is ready.
    fn follow_scene(&mut self) {
        let Some(mut coming) = self.coming.take() else {
            return;
        };
        match self.receive(&mut coming) {
            Ok(false) => self.coming = Some(coming),
            Ok(true) => {}
            Err(error) => {
                eprintln!("load_scene {}: {error}", coming.name);
                self.runtime.game().scene_not_loaded();
            }
        }
    }

    /// One frame's part of the way to another scene; true once it is on.
    fn receive(&mut self, coming: &mut Coming) -> Result<bool> {
        use std::sync::mpsc::TryRecvError;
        if coming.here.is_none() {
            let ready = match coming.ready.try_recv() {
                Ok(ready) => ready?,
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => {
                    return Err(Error("the scene could not be read".into()))
                }
            };
            let mut game = ready()?;
            let given = match &self.renderer {
                Some(renderer) => Some(Self::give(&mut game, renderer)?),
                None => None,
            };
            coming.here = Some(Box::new(Arrived { game, given }));
        }
        let here = coming.here.as_mut().expect("the scene is here");
        // Held until the scene has them.
        let given = match here.given.as_ref().map(|given| given.try_recv()) {
            None => None,
            Some(Ok(given)) => Some(given?),
            Some(Err(TryRecvError::Empty)) => return Ok(false),
            Some(Err(TryRecvError::Disconnected)) => {
                return Err(Error("the pictures could not be given to the card".into()))
            }
        };
        let here = coming.here.take().expect("the scene is here");
        self.enter_scene(here.game, given)?;
        Ok(true)
    }

    /// Have a thread give the card what a scene needs.
    fn give(
        game: &mut DesktopGame,
        renderer: &Renderer3d,
    ) -> Result<std::sync::mpsc::Receiver<Result<Given>>> {
        let pictures: Vec<_> = game.batches.values().flat_map(Batch::pictures).collect();
        // Copies take the triangles of the batch they are like, if the card
        // can share them.
        let shares = renderer.can_skin();
        let whole = |batch: &&Batch| !(shares && batch.like.is_some());
        let meshes = game.batches.values().filter(whole);
        let meshes: Vec<_> = meshes.filter_map(|batch| batch.asset.clone()).collect();
        let mut skins = BTreeMap::new();
        for (_, mesh) in game.skins.iter().filter(|_| shares) {
            let unposed = mesh.unposed();
            skins.entry(unposed.id()).or_insert(unposed);
        }
        let root = game.root.clone();
        let effects = game.effects.components().clone();
        let particles: Vec<String> = game.particles.images().map(str::to_owned).collect();
        let size = renderer.size();
        let interface = game.runtime.interface_at(size.map(|side| side as f32));
        let mut uploader = renderer.uploader();
        let (tell, given) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("axiom-upload".into())
            .spawn(move || {
                let mut give = || -> Result<Given> {
                    let pictures = pictures.iter();
                    let pictures =
                        pictures.map(|(picture, meaning)| uploader.picture(picture, *meaning));
                    let pictures = pictures.collect::<Result<_>>()?;
                    let meshes = meshes.iter().map(|mesh| uploader.mesh(mesh));
                    let meshes = meshes.collect::<Result<_>>()?;
                    let skins = skins.values().map(|unposed| {
                        unposed.with(|vertices, binding| uploader.skin(vertices, binding))
                    });
                    let skins = skins.collect::<Result<_>>()?;
                    let mut textures = crate::effects::EffectTextures::default();
                    let particles = particles.iter().map(String::as_str);
                    let errors = textures.sync(&mut uploader, &root, &effects, particles);
                    let mut canvas = crate::ui_canvas::CanvasPainter::default();
                    canvas.set_root(&root);
                    if let Some(interface) = &interface {
                        let world = |id: u32| interface.worlds.get(&id).copied();
                        canvas.read_ahead(
                            &mut uploader,
                            &crate::ui_canvas::CanvasScene {
                                components: &interface.components,
                                layout: &interface.layout,
                                widgets: &interface.widgets,
                                world: &world,
                                stamp: None,
                                touched: &|_| None,
                            },
                        )?;
                    }
                    Ok(Given {
                        pictures,
                        meshes,
                        skins,
                        effects: uploader.take_effects(),
                        looks: Looks {
                            textures,
                            canvas,
                            errors,
                        },
                    })
                };
                // Nobody listens when the game has ended.
                let _ = tell.send(give());
            })
            .map_err(|error| Error(format!("the pictures need a thread: {error}")))?;
        Ok(given)
    }

    /// Continue with another scene in the same window.
    fn enter_scene(&mut self, mut next: DesktopGame, given: Option<Given>) -> Result<()> {
        next.runtime
            .restore_script_memory(self.runtime.game().script_memory());
        next.loader = self.loader.clone();
        next.saves = self.saves.clone();
        next.save_files = self.save_files.clone();
        next.chosen = self.chosen.clone();
        next.runtime.set_app_choices(self.chosen.clone());
        next.presentation = self.presentation;
        next.pointer = self.pointer;
        next.quit = self.quit;
        next.cursor = self.cursor;
        next.window = self.window.take();
        next.proxy = self.proxy.clone();
        next.log = self.log.take();
        next.failed = self.failed;
        next.input_at = self.input_at;
        next.active = self.active;
        #[cfg(feature = "gamepad")]
        {
            next.focused = self.focused;
            // To look for gamepads anew would stop the frames.
            if next.gamepads.is_none() {
                next.gamepads = self.gamepads.take();
            }
        }
        #[cfg(feature = "device-audio")]
        if let Some(sounds) = next.sounds.take() {
            let SceneSounds {
                paths,
                sources,
                listener,
            } = sounds;
            let open = self.scene_audio.take().filter(|audio| !audio.failed());
            let audio = match open {
                Some(open) => open.go_on_unread(&next.root, &paths, sources, listener),
                None => crate::audio::DeviceSceneAudio::open_unread(
                    &next.root, &paths, sources, listener,
                ),
            };
            match audio {
                Ok(audio) => next.scene_audio = Some(audio),
                Err(_) if paths.is_empty() => {}
                Err(error) => eprintln!("AXIOM: playing without sound: {error}"),
            }
        }
        // The renderer goes on with its compiled shaders.
        if let Some(mut renderer) = self.renderer.take() {
            renderer.start_over()?;
            // Meshes find what was given as long as it is held.
            let _held;
            let looks = match given {
                Some(given) => {
                    let (pictures, meshes) = (given.pictures.iter(), given.meshes.iter());
                    pictures.for_each(|picture| renderer.adopt_picture(picture));
                    meshes.for_each(|mesh| renderer.adopt_mesh(mesh));
                    given
                        .skins
                        .iter()
                        .for_each(|skin| renderer.adopt_skin(skin));
                    renderer.adopt_effects(given.effects);
                    _held = (given.pictures, given.meshes);
                    next.held_skins = given.skins;
                    Some(given.looks)
                }
                None => None,
            };
            next.renderer = Some(next.dress(renderer, looks)?);
        }
        next.last = Instant::now();
        next.shown_at = next.last;
        let old = std::mem::replace(self, next);
        let DesktopGame {
            mut runtime,
            settings,
            batches,
            skins,
            particles,
            effects,
            ..
        } = old;
        // Thousands of objects are let go of while the new scene is shown.
        let gone = move || {
            if let Err(error) = runtime.shutdown() {
                eprintln!("AXIOM: the scene before ended with an error: {error}");
            }
            drop((runtime, settings, batches, skins, particles, effects));
        };
        std::thread::Builder::new()
            .name("axiom-farewell".into())
            .spawn(gone)
            .map(|_| ())
            .map_err(|error| Error(format!("the scene before needs a thread: {error}")))
    }

    /// The game up to now, whether or not there is a frame to draw.
    fn beat(&mut self, seen: bool) -> Result<()> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        #[cfg(feature = "gamepad")]
        if let Some(gamepad) = &mut self.gamepad {
            gamepad.poll(&mut self.runtime, self.focused)?;
        }
        #[cfg(feature = "gamepad")]
        if let Some(gamepads) = &mut self.gamepads {
            gamepads.poll(&mut self.runtime, self.focused)?;
        }
        if let Some(window) = &self.window {
            let size = window.inner_size();
            self.pointer.size = [size.width as f32, size.height as f32];
        }
        self.pointer.camera = self.last_camera.map(|camera| crate::events::ViewCamera {
            eye: camera.eye,
            target: camera.target,
            fov_degrees: camera.fov_degrees,
            up: camera.up,
            orthographic: camera.orthographic,
        });
        self.runtime.set_pointer(self.pointer);
        self.pointer.scroll = 0.0;
        self.pointer.motion = [0.0; 2];
        self.pointer.pressed = [false; 3];
        self.pointer.released = [false; 3];
        if seen {
            self.runtime.advance(elapsed)?;
        } else {
            self.runtime.advance_unseen(elapsed)?;
        }
        self.serve_choices();
        self.serve_scripts()?;
        self.grow()?;
        self.place_caret();
        for error in self
            .canvas
            .take_errors()
            .into_iter()
            .chain(self.texts.take_errors())
        {
            eprintln!("{error}");
        }
        #[cfg(feature = "device-audio")]
        self.sync_audio()?;
        #[cfg(feature = "device-audio")]
        self.hear();
        Ok(())
    }

    /// What the scene sounds like where the camera is.
    #[cfg(feature = "device-audio")]
    fn hear(&mut self) {
        let camera = self.last_camera.unwrap_or(self.settings.camera);
        let Some(audio) = &mut self.scene_audio else {
            return;
        };
        audio.set_paused(self.runtime.state() == ApplicationState::Paused);
        let listener = crate::audio::camera_listener(camera.eye, camera.target);
        // A lost device mutes the game; it never stops it.
        if !audio.failed() && audio.update(self.runtime.game(), listener).is_err() {
            self.scene_audio = None;
        } else {
            for error in audio.take_errors() {
                eprintln!("sound: {error}");
            }
        }
    }

    /// Go on without a frame: the screen takes none, or the window is not
    /// to be seen.
    fn go_on(&mut self) -> Result<()> {
        let tick = self.runtime.tick();
        let start = Instant::now();
        self.beat(false)?;
        self.note(screen::FrameTimes {
            // Another scene counts from its start.
            ticks: self.runtime.tick().saturating_sub(tick),
            tick: start.elapsed(),
            ..Default::default()
        });
        self.watch_screen()
    }

    fn note(&mut self, mut times: screen::FrameTimes) {
        let Some(renderer) = self.renderer.as_ref().filter(|_| self.log.is_some()) else {
            return;
        };
        let screen = renderer.screen_times();
        let waits = renderer.frame_waits(Instant::now());
        times.acquire = match waits {
            Some(waits) if !times.drawn => waits,
            _ => screen.acquire,
        };
        times.present = screen.present;
        if let Some(log) = &mut self.log {
            log.write(&times);
        }
    }

    /// See whether frames come and do something about it when they do not.
    fn watch_screen(&mut self) -> Result<()> {
        let (Some(renderer), Some(window)) = (&mut self.renderer, self.window.clone()) else {
            return Ok(());
        };
        let now = Instant::now();
        let waits = renderer.frame_waits(now);
        if self.stall.tell(waits) {
            let times = renderer.screen_times();
            eprintln!(
                "the screen takes no frames ({:.1} s; the last one was waited for {:.0} ms and shown in {:.0} ms); the game goes on",
                waits.unwrap_or_default().as_secs_f64(),
                times.acquire.as_secs_f64() * 1000.0,
                times.present.as_secs_f64() * 1000.0,
            );
        }
        let seen = self.active && window.is_minimized() != Some(true);
        if self.remedy.is_none() {
            self.remedy = self.stall.look(now, waits, seen, self.input_at);
        }
        match self.remedy {
            // The old surface has to be let go of first.
            Some(screen::Remedy::Reopen) => match renderer.reopen_screen(&window) {
                Ok(false) => {}
                Ok(true) => {
                    self.remedy = None;
                    eprintln!("the window was opened anew for the graphics card");
                    self.ask_frame()?;
                }
                Err(error) => {
                    eprintln!("the window could not be opened anew: {error}");
                    self.remedy = Some(screen::Remedy::OtherApi);
                }
            },
            Some(screen::Remedy::OtherApi) => {
                self.remedy = None;
                let context = renderer.context();
                let failed = self.failed | context.backend();
                eprintln!(
                    "no frames through {:?}; trying another graphics API",
                    context.backend()
                );
                let before = std::mem::replace(&mut self.failed, failed);
                self.renderer = None;
                let renderer = match self.create_renderer(&window) {
                    Ok(renderer) => renderer,
                    Err(error) => {
                        eprintln!("there is no other: {error}");
                        self.failed = before;
                        self.create_renderer(&window)?
                    }
                };
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.ask_frame()?;
            }
            None => {}
        }
        Ok(())
    }

    /// Ask the screen for the next frame, no sooner than the player and the
    /// monitor want one.
    fn ask_frame(&mut self) -> Result<()> {
        let now = Instant::now();
        let limits = [self.chosen.fps_limit.map(f64::from), self.guard.limit()];
        let limit = limits.into_iter().flatten().reduce(f64::min);
        let wait = self.pace.wait_at(now, limit);
        match &mut self.renderer {
            Some(renderer) => renderer.ask_frame(now + wait),
            None => Ok(()),
        }
    }

    /// Vertical sync that does not wait is made up for.
    fn guard_sync(&mut self) {
        let Some(window) = self
            .window
            .as_ref()
            .filter(|_| self.chosen.vsync.unwrap_or(true))
        else {
            return;
        };
        let now = Instant::now();
        let old = |seen: Instant| now.duration_since(seen) >= Duration::from_secs(1);
        if self.monitor_seen.is_none_or(old) {
            self.monitor_seen = Some(now);
            let monitor = window.current_monitor();
            let rate = monitor.and_then(|monitor| monitor.refresh_rate_millihertz());
            self.guard.set_monitor(rate.and_then(screen::true_rate));
        }
        if self.guard.shown(now) {
            eprintln!(
                "vertical sync does not hold frames back here; they are kept at {:.2} a second",
                self.guard.limit().unwrap_or_default()
            );
        }
    }

    /// A frame is here: the newest input, the game up to now, its picture.
    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        let ready = renderer.frame_ready();
        if matches!(ready, Ok(false)) {
            return Ok(());
        }
        let now = Instant::now();
        if let Some(since) = self.loading {
            if renderer.compiling() && now.duration_since(since) < LONGEST_LOADING {
                return Ok(());
            }
            self.loading = None;
            self.last = now;
            self.shown_at = now;
            self.fresh = true;
        }
        let acquire = renderer.screen_times().acquire;
        self.stall.came(now, acquire);
        let tick = self.runtime.tick();
        self.beat(true)?;
        let ticks = now.elapsed();
        let ticked = self.runtime.tick().saturating_sub(tick);
        let elapsed = now.duration_since(self.shown_at).as_secs_f64();
        self.shown_at = now;
        let start = Instant::now();
        match ready.and_then(|_| self.show(elapsed)) {
            Ok(()) => {
                self.dark = None;
                self.guard_sync();
                if std::mem::take(&mut self.fresh) {
                    if let Some(renderer) = &mut self.renderer {
                        renderer.compile_rest();
                    }
                    if let Some(steps) = self.steps.take() {
                        steps.tell("first picture");
                    }
                }
            }
            // One picture that fails does not end the game: the next may be
            // right. Nothing but failures for long is no game any more.
            Err(error) => {
                let (since, told) = self.dark.get_or_insert((now, String::new()));
                if now.duration_since(*since) > MOST_DARK {
                    return Err(error);
                }
                let text = error.to_string();
                if *told != text {
                    eprintln!("the picture could not be drawn: {text}");
                    *told = text;
                }
                if let Some(renderer) = &mut self.renderer {
                    renderer.drop_frame();
                }
            }
        }
        self.note(screen::FrameTimes {
            ticks: ticked,
            tick: ticks,
            submit: start.elapsed(),
            drawn: true,
            ..Default::default()
        });
        self.watch_screen()?;
        self.ask_frame()
    }

    /// Draw the game as it is after its ticks.
    fn show(&mut self, elapsed: f64) -> Result<()> {
        let renderer = self.renderer.as_mut().expect("checked renderer");
        let game = self.runtime.game();
        if !self.videos.is_empty() {
            let changed = self
                .videos
                .advance(|id| game.video_playback(id).map(|clock| clock.time));
            for id in changed {
                let (Some(batch), Some(frame)) =
                    (self.batches.get_mut(&video_key(id)), self.videos.frame(id))
                else {
                    continue;
                };
                if !renderer.update_base_texture(batch.handle, frame)? {
                    // The first frame: a texture of the video's size.
                    if let Some(asset) = &batch.asset {
                        let copy = Asset {
                            mesh: asset.mesh.clone(),
                            texture: frame.clone().into(),
                            normal_texture: None,
                            maps: Default::default(),
                            material: asset.material.clone(),
                        };
                        renderer.replace_asset(batch.handle, &copy)?;
                        renderer.set_material(batch.handle, batch.settings)?;
                    }
                }
            }
            self.videos.upload_planes(renderer)?;
        }
        let stamp = (game.reset_epoch(), game.world().tick());
        if !self.slots.ready {
            let meshes = &self.settings.meshes;
            self.slots.renew(&self.batches, &self.skins, meshes);
        }
        for instances in &mut self.slots.instances {
            instances.clear();
        }
        for batch in self.batches.values_mut() {
            if let Some(skin) = &mut batch.skin {
                if batch.skin_stamp != Some(stamp) {
                    let time = (stamp.1 as f64 * crate::FIXED_DT)
                        .rem_euclid(f64::from(skin.duration()))
                        as f32;
                    skin.seek(time)?;
                    renderer.update_mesh_vertices(batch.handle, skin.vertices())?;
                    batch.skin_stamp = Some(stamp);
                }
            }
        }
        // Bones are on their way between two ticks too.
        if !self.skins.is_empty() && (renderer.can_skin() || self.skin_stamp != Some(stamp)) {
            // Off-screen skinned meshes wait unless their renderer asks
            // for updates (with room for the animation to move them).
            let view = self.last_camera.and_then(|camera| {
                let size = renderer.size();
                camera
                    .view_projection(size[0].max(1) as f32 / size[1].max(1) as f32)
                    .ok()
            });
            let places = game.places();
            let mut character = crate::skinning::Character::default();
            for ((_, mesh), slot) in self.skins.iter_mut().zip(&self.slots.skins) {
                let Some((handle, waits)) = *slot else {
                    continue;
                };
                // Nobody sees it under a model a script gave the object.
                let given = game.look(mesh.node).and_then(|look| look.model.as_deref());
                if given.is_some_and(|model| self.meshes.wears(model)) {
                    continue;
                }
                if let (true, Some(view), Some(world)) = (waits, view, places.world(mesh.node)) {
                    let (min, max) = mesh.bind_bounds();
                    let grow = (max - min).max_element() * 0.5;
                    if !crate::meshes::maybe_visible(
                        view,
                        world,
                        min - glam::Vec3::splat(grow),
                        max + glam::Vec3::splat(grow),
                    ) {
                        continue;
                    }
                }
                mesh.set_shapes(game.shapes(mesh.node));
                mesh.show_of(&mut character, renderer, handle, |id| places.world(id))?;
            }
            self.skin_stamp = Some(stamp);
        }
        self.held_skins.clear();
        // Cloth meshes take the simulated vertices when they change.
        if let Some(physics) = game.physics() {
            for cloth in physics.cloths() {
                if self.cloth_stamps.get(&cloth.node) == Some(&cloth.stamp) {
                    continue;
                }
                if let Some(batch) = self.batches.get(&format!("#cloth/{}", cloth.node)) {
                    let vertices: Vec<axiom_assets::Vertex> = cloth
                        .vertices()
                        .iter()
                        .map(|v| axiom_assets::Vertex {
                            position: v.position,
                            normal: v.normal,
                            uv: v.uv,
                        })
                        .collect();
                    renderer.update_mesh_vertices(batch.handle, &vertices)?;
                    self.cloth_stamps.insert(cloth.node, cloth.stamp);
                }
            }
        }
        // LOD Groups hide the levels not shown from the camera (as of the
        // last frame).
        let lod_hidden = if self.effects.components().lod_groups.is_empty() {
            BTreeSet::new()
        } else {
            let view = self.last_camera.unwrap_or(self.settings.camera);
            let groups: Vec<u32> = self
                .effects
                .components()
                .lod_groups
                .keys()
                .copied()
                .collect();
            let worlds: BTreeMap<u32, glam::Mat4> = game.node_worlds(groups).into_iter().collect();
            self.effects
                .lod_hidden(&view, |id| worlds.get(&id).copied())
        };
        self.mesh_instances.clear();
        for error in self.meshes.finish(renderer)? {
            eprintln!("{error}");
        }
        let ready =
            self.meshes
                .prepare(renderer, &self.root, &self.library, game.wanted_materials());
        let objects = game.shown_objects();
        // Those that look as their batch does, which most do, are looked at
        // on all cores; the rest in turn.
        let slots = &mut self.slots;
        let known = &slots.objects;
        let forgotten = self.meshes.forgotten;
        slots
            .rest
            .resize_with(objects.len().div_ceil(GATHERED), Default::default);
        let gather = |(piece, (plain, rest)): (usize, &mut Gathered)| {
            plain.clear();
            rest.clear();
            let from = piece * GATHERED;
            for at in from..(from + GATHERED).min(objects.len()) {
                let Some(object) = objects.get(at) else {
                    continue;
                };
                match quick(known, &object, forgotten, &lod_hidden) {
                    Quick::Drawn(batch, instance) => plain.push((batch, instance)),
                    Quick::Unseen => {}
                    Quick::Unknown => rest.push(at),
                }
            }
        };
        match slots.rest.len() > 1 {
            true => slots.rest.par_iter_mut().enumerate().for_each(gather),
            false => slots.rest.iter_mut().enumerate().for_each(gather),
        }
        for (plain, _) in &slots.rest {
            for (batch, instance) in plain {
                slots.instances[*batch].push(*instance);
            }
        }
        let rest = std::mem::take(&mut slots.rest);
        let left = rest.iter().flat_map(|(_, rest)| rest);
        let left = left.filter_map(|at| objects.get(*at));
        for object in left.chain(game.spawned_objects()) {
            if lod_hidden.contains(&object.node) {
                continue;
            }
            // Found once per object, not every frame.
            let kept = object
                .place
                .and_then(|at| self.slots.objects.get(at)?.as_ref())
                .filter(|slot| slot.is_of(object.node, object.asset));
            let shown = match kept {
                Some(slot) => slot.shown,
                None => {
                    let keys = &mut self.batch_keys;
                    let known = keys
                        .get(&object.node)
                        .is_some_and(|(asset, ..)| asset.as_deref() == object.asset);
                    if !known {
                        let surfaces = &self.settings.surfaces;
                        let found = batch_key(&self.batches, surfaces, object.node, object.asset);
                        keys.insert(object.node, found);
                    }
                    let (_, key, skinned) = &keys[&object.node];
                    let hidden = self.settings.hidden_nodes.contains(&object.node);
                    // Mesh Renderer / Skinned Mesh Renderer: drawn, shadows.
                    let draw = if object.asset.is_some() && object.node != 0 {
                        self.settings.meshes.draw(object.node, *skinned)
                    } else {
                        Some(crate::meshes::RendererDraw::DEFAULT)
                    };
                    let shown = Shown {
                        batch: self.slots.batch(key),
                        draw,
                        hidden,
                    };
                    if let Some(at) = object.place {
                        self.slots.keep(at, object.node, object.asset, shown);
                    }
                    shown
                }
            };
            // An empty object is hidden, unless a script gave it a mesh.
            if shown.hidden && object.mesh.is_none() && object.model.is_none() {
                continue;
            }
            let Some(draw) = shown.draw else {
                continue;
            };
            let (batch, look) = shown
                .batch
                .ok_or_else(|| Error("missing render batch".into()))?;
            let instance = |look: [f32; 4]| instance_of(&object, draw, look);
            let mut own = look;
            let changed = object.model.is_some() || object.material.is_some();
            if changed {
                let wearer = crate::mesh_painter::Wearer {
                    node: object.node,
                    model: object.model,
                    material: object.material,
                    bones: self.settings.meshes.skin(object.node).quality.bones(),
                    game,
                };
                own = self
                    .meshes
                    .worn(renderer, &self.root, &self.library, &wearer, own)?;
            }
            let Some(mesh) = object.mesh else {
                if changed && own.0 != look.0 {
                    let instances = self.mesh_instances.entry(own.0).or_default();
                    instances.push(instance(own.1));
                    if self.meshes.settled(object.model, object.material) {
                        self.slots.keep_given(&object, own, self.meshes.forgotten);
                    }
                } else {
                    self.slots.instances[batch].push(instance(own.1));
                }
                continue;
            };
            let looks = self
                .meshes
                .draw(renderer, &self.root, &self.library, mesh, own)?;
            for &(handle, look) in looks {
                let instances = self.mesh_instances.entry(handle).or_default();
                instances.push(instance(look));
            }
        }
        self.slots.rest = rest;
        let camera = frame_camera(&self.settings, &self.presentation, game)?;
        let front = self
            .settings
            .view_camera
            .and_then(|node| game.look(node)?.camera?.front_fov);
        renderer.set_front_view(Some(front.unwrap_or(camera.fov_degrees)));
        self.last_camera = Some(camera);
        let size = renderer.size();
        let view = camera.view_projection(size[0].max(1) as f32 / size[1].max(1) as f32);
        self.view = view.ok();
        // Lights shine from where their objects are now.
        if !self.settings.lights.is_empty() {
            let size = renderer.size();
            let view_aspect = size[0].max(1) as f32 / size[1].max(1) as f32;
            let live = game.live_lights(&self.settings.lights);
            if let Some(told) = self.suns.look(&live) {
                eprintln!("{told}");
            }
            let lit = crate::lights::view_light_rig(
                &live,
                glam::Vec3::from_array(camera.eye),
                camera.view_projection(view_aspect).ok(),
            );
            let lit = (lit.0, self.chosen.shadows(lit.1));
            if self.lit.as_ref() != Some(&lit) {
                renderer.set_lighting(lit.0.directional)?;
                renderer.set_suns(&lit.0.more)?;
                renderer.set_local_lights(&lit.0.local)?;
                renderer.set_shadows(lit.1)?;
                self.lit = Some(lit);
            }
        } else {
            renderer.set_shadows(self.chosen.shadows(self.settings.shadows))?;
        }
        // Particles follow game time (still while paused) and restart
        // with the game.
        self.particles.follow_epoch(game.reset_epoch());
        self.particles.follow_shift(game.world_shift());
        self.particles.follow_objects(|id| game.incarnation(id));
        for request in game.drain_particle_requests() {
            self.particles.apply(request);
        }
        let dt = if self.runtime.state() == ApplicationState::Paused {
            0.0
        } else {
            crate::effects::frame_step(elapsed)
        };
        if !self.particles.is_empty() {
            let places = game.places();
            // Force Fields and Wind Zones push the particles.
            let time = (game.world().tick() as f64 * crate::FIXED_DT) as f32;
            self.particles
                .set_forces(self.effects.external_forces(|id| places.world(id), time));
            self.particles.update(dt, |id| places.world(id), |_| true);
        }
        // Effects: trails and Visual Effects follow game time too.
        self.effects.follow_epoch(game.reset_epoch());
        self.effects.follow_shift(game.world_shift());
        self.effects.follow_objects(|id| game.incarnation(id));
        self.effects.set_image_sizes(self.effect_textures.sizes());
        renderer.set_time(game.shown_time() as f32);
        renderer.set_game_values(game.game_values());
        renderer.set_fog(game.fog())?;
        let hidden = game.hidden_nodes();
        self.particles.set_hidden(hidden.clone());
        self.effects.set_hidden(hidden);
        renderer.effects_mut().clear();
        // The camera's background: a colour, or its sky.
        let background = self
            .settings
            .view_camera
            .and_then(|node| game.look(node)?.camera)
            .map_or(self.settings.background, |look| look.background);
        renderer.set_surroundings(crate::effects::surroundings(
            &self.effects,
            &self.effect_textures,
            self.settings.view_camera,
            background,
        ));
        match background {
            Some(color) => renderer.set_background(color)?,
            None => {
                let textures = &self.effect_textures;
                renderer.effects_mut().sky = Some(
                    self.effects
                        .sky(self.settings.view_camera, |path| textures.get(path)),
                );
            }
        }
        if !self.effects.is_empty() {
            let worlds = game.node_worlds(self.effects.components().objects());
            let worlds: BTreeMap<u32, glam::Mat4> = worlds.into_iter().collect();
            let find = |id: u32| worlds.get(&id).copied();
            self.effects.update(dt, find, |_| true);
            self.effects
                .visual_effect_steps(find, &mut self.effect_steps);
            renderer.step_visual_effects(dt, &self.effect_steps)?;
            let textures = &self.effect_textures;
            let texts = &self.effects.components().text_meshes;
            self.texts
                .prepare(renderer, texts, find, |id| game.text_mesh(id))?;
            self.effects.fill_with_texts(
                renderer.effects_mut(),
                &camera,
                find,
                |path| textures.get(path),
                |id| self.texts.batch(id),
            );
        }
        let textures = &self.effect_textures;
        self.particles.fill(
            renderer.effects_mut(),
            glam::Vec3::from_array(camera.eye),
            |path| textures.get(path),
        );
        // Video Players on the camera's planes; UI Documents on top.
        let size = renderer.size();
        let aspect = size[0].max(1) as f32 / size[1].max(1) as f32;
        if !self.videos.is_empty() {
            let videos = &self.videos;
            self.effects.fill_video_planes(
                renderer.effects_mut(),
                camera.view_projection(aspect)?.inverse(),
                aspect,
                |id| videos.plane(id).filter(|_| game.shows_video(id)),
            );
        }
        if let Some(components) = game.ui_components() {
            let places = game.places();
            let world = |id: u32| places.world(id);
            self.canvas.draw(
                renderer,
                &crate::ui_canvas::CanvasScene {
                    components,
                    layout: game.ui_layout(),
                    widgets: game.widgets(),
                    world: &world,
                    stamp: game.ui_stamp(),
                    touched: &|since| game.ui_touched(since),
                },
            )?;
        }
        if !self.ui.is_empty() {
            let pointer = self.pointer.inside.then_some(self.pointer.position);
            self.ui.draw(
                renderer,
                size,
                pointer,
                |id| game.ui_document(id),
                |id| game.shows_ui_document(id),
            )?;
        }
        let batches: Vec<_> = self
            .slots
            .looks
            .iter()
            .zip(&self.slots.instances)
            .map(|(look, instances)| (look.0, instances.as_slice()))
            .chain(
                self.mesh_instances
                    .iter()
                    .map(|(handle, instances)| (*handle, instances.as_slice())),
            )
            .collect();
        // Volumes near the camera change the post-processing.
        let volumes = &self.settings.effects.volumes;
        if !volumes.is_empty() {
            let places = game.places();
            let post = crate::effects::volume_post(
                self.settings.post,
                volumes,
                |id| places.world(id),
                glam::Vec3::from_array(camera.eye),
            );
            renderer.set_post_settings(post)?;
        }
        renderer.render_batches(&batches, &camera)?;
        let dark = renderer.lamps_without_shadows();
        if dark > 0 && !std::mem::replace(&mut self.lamps_told, true) {
            eprintln!("{}", axiom_render::lamp_shadows::told(dark));
        }
        self.runtime.set_ready_materials(ready);
        self.runtime.set_view(self.view);
        let game = self.runtime.game();
        if let Some(window) = &self.window {
            let status = if game.won() {
                "YOU WIN!"
            } else if self.runtime.state() == ApplicationState::Paused {
                "Paused"
            } else if game.native_mode() {
                "Native game"
            } else if game.scripted() {
                "Find key, reach exit"
            } else {
                "Collect all gems"
            };
            let event = game
                .events()
                .last()
                .map_or("-", |event| event.rule.as_str());
            if self.settings.window.title.is_some() {
                // A shipped game keeps its product name as the title.
            } else if let Some(title) = self.presentation.title {
                window.set_title(&title(game));
            } else if game.native_mode() {
                window.set_title(&format!(
                    "AXIOM | {status} | Tick: {} | Space: pause | R: restart | Esc: quit",
                    game.world().tick()
                ));
            } else {
                window.set_title(&format!(
                    "AXIOM | {status} | {}/{} | Event: {event} | WASD: move | Space: pause | R: restart | Esc: quit",
                    game.score(),
                    game.target()
                ));
            }
        }
        Ok(())
    }

    /// A key pressed while an Input Field is typed into.
    fn type_key(&mut self, event: &winit::event::KeyEvent) {
        use crate::ui_edit::TextEdit;
        // macOS: Command for the clipboard, Option for words.
        let mac = cfg!(target_os = "macos");
        let held = self.modifiers;
        let command = if mac {
            held.super_key()
        } else {
            held.control_key()
        };
        let word = if mac {
            held.alt_key()
        } else {
            held.control_key()
        };
        let select = held.shift_key();
        let code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            PhysicalKey::Unidentified(_) => None,
        };
        // Alt Gr types letters with Control held.
        let edit = match code {
            Some(KeyCode::KeyA) if command && !held.alt_key() => TextEdit::SelectAll,
            Some(KeyCode::KeyC) if command && !held.alt_key() => TextEdit::Copy,
            Some(KeyCode::KeyX) if command && !held.alt_key() => TextEdit::Cut,
            Some(KeyCode::KeyZ) if command && !held.alt_key() => match select {
                true => TextEdit::Redo,
                false => TextEdit::Undo,
            },
            Some(KeyCode::KeyY) if command && !held.alt_key() => TextEdit::Redo,
            Some(KeyCode::KeyV) if command && !held.alt_key() => {
                let text = self
                    .clipboard()
                    .and_then(|clipboard| clipboard.get_text().ok());
                TextEdit::Insert(text.unwrap_or_default().replace('\r', ""))
            }
            Some(KeyCode::ArrowLeft) => TextEdit::Left { word, select },
            Some(KeyCode::ArrowRight) => TextEdit::Right { word, select },
            Some(KeyCode::ArrowUp) => TextEdit::Up { select },
            Some(KeyCode::ArrowDown) => TextEdit::Down { select },
            Some(KeyCode::Home) => TextEdit::Home { select },
            Some(KeyCode::End) => TextEdit::End { select },
            Some(KeyCode::Backspace) => TextEdit::Backspace,
            Some(KeyCode::Delete) => TextEdit::Delete,
            Some(KeyCode::Enter | KeyCode::NumpadEnter) => TextEdit::Submit,
            _ => match event.text.as_deref() {
                // With Control or Command a letter is no text.
                Some(text) if types_text(held) && !text.chars().all(char::is_control) => {
                    TextEdit::Insert(text.to_owned())
                }
                _ => return,
            },
        };
        self.runtime.edit_text(&edit);
        if let Some(text) = self.runtime.take_copied() {
            if let Some(clipboard) = self.clipboard() {
                let _ = clipboard.set_text(text);
            }
        }
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    /// Put the caret where the pointer is.
    fn place_caret(&mut self) {
        let Some(request) = self.runtime.take_caret_request() else {
            return;
        };
        let game = self.runtime.game();
        let Some(components) = game.ui_components() else {
            return;
        };
        let world = |id: u32| game.node_world(id);
        let scene = crate::ui_canvas::CanvasScene {
            components,
            layout: game.ui_layout(),
            widgets: game.widgets(),
            world: &world,
            stamp: None,
            touched: &|_| None,
        };
        if let Some(at) = self.canvas.caret_at(&scene, &request) {
            self.runtime.place_caret(at, request.select);
        }
    }

    fn key(&mut self, key: KeyCode, pressed: bool, repeat: bool) -> Result<()> {
        // Bound keys go to the game. Games run without a build have Space
        // (pause) and R (restart) for the keys they do not use.
        if let Some(slot) = self.settings.controls.key(key) {
            self.runtime
                .set_control(slot, f32::from(u8::from(pressed)))?;
            let actions = &self.runtime.input().map().actions;
            let mut bindings = actions.iter().flat_map(|action| &action.bindings);
            if bindings.any(|binding| binding.control == slot) {
                return Ok(());
            }
        }
        // A shipped game (it has a title) leaves every key to its scripts.
        if self.settings.window.title.is_some() || !pressed || repeat {
            return Ok(());
        }
        match key {
            KeyCode::Space => {
                if self.runtime.state() == ApplicationState::Paused {
                    self.runtime.resume()?;
                } else {
                    self.runtime.pause()?;
                }
                self.last = Instant::now();
            }
            KeyCode::KeyR => {
                self.runtime.reset()?;
                self.last = Instant::now();
            }
            _ => {}
        }
        Ok(())
    }
}

/// Write saved values so that a crash leaves the old file or the new one.
pub fn write_saves(
    path: &Path,
    saves: &BTreeMap<String, serde_json::Value>,
) -> std::result::Result<(), std::io::Error> {
    crate::save_file(path, saves)
}

fn open_window(
    event_loop: &ActiveEventLoop,
    settings: &DesktopWindow,
    chosen: &crate::app::AppChoices,
) -> Result<Arc<Window>> {
    let title = settings.title.clone();
    let size = match chosen.window_size {
        Some([width, height]) => {
            winit::dpi::Size::from(winit::dpi::PhysicalSize::new(width, height))
        }
        None => LogicalSize::new(f64::from(settings.size[0]), f64::from(settings.size[1])).into(),
    };
    let full = chosen.fullscreen.unwrap_or(settings.fullscreen);
    let attributes = Window::default_attributes()
        .with_title(title.unwrap_or_else(|| "AXIOM | Game".into()))
        .with_inner_size(size)
        .with_fullscreen(full.then_some(winit::window::Fullscreen::Borderless(None)));
    let window = event_loop.create_window(attributes);
    window
        .map(Arc::new)
        .map_err(|error| Error(error.to_string()))
}

/// Frames come from a thread and shaders are compiled by others.
fn wait_apart(renderer: &mut Renderer3d, proxy: EventLoopProxy<FrameReady>) -> Result<()> {
    renderer.compile_apart();
    renderer.wait_apart(Arc::new(move || {
        let _ = proxy.send_event(FrameReady);
    }))
}

/// How long the parts of opening a game took, told on the console when
/// there is a frame log.
struct Steps {
    start: Instant,
    text: String,
}

impl Steps {
    fn done(&mut self, what: &str) {
        let ms = self.start.elapsed().as_millis();
        self.text.push_str(&format!("{what} {ms}, "));
    }

    fn tell(mut self, what: &str) {
        self.done(what);
        if std::env::var_os("AXIOM_FRAME_LOG").is_some() {
            eprintln!(
                "opening, ms from the start: {}",
                self.text.trim_end_matches(", ")
            );
        }
    }
}

/// A game that is loaded once its window is open.
pub struct Opening {
    pub window: DesktopWindow,
    /// Where the saved values are; what the player chose lies beside them.
    pub saves: Option<std::path::PathBuf>,
    pub load: Box<dyn FnOnce() -> Result<DesktopGame>>,
}

/// Compile the shaders a game draws with and keep them in a folder, for
/// [`axiom_render::gpu::keep_shaders`]. Returns how many there are to keep.
pub fn prepare_shaders(
    folder: &std::path::Path,
    shaders: &[axiom_render::shader::CustomShader],
) -> Result<usize> {
    pollster::block_on(axiom_render::gpu3d::prepare_shaders(folder, shaders))
}

/// Open a window, load the game while it shows a colour, and play.
pub fn open(opening: Opening) -> Result<()> {
    // Worked out while the graphics card is waited for.
    let _ = std::thread::Builder::new()
        .name("axiom-light".into())
        .spawn(|| {
            axiom_render::environment::baked();
        });
    run_host(Host {
        start: Instant::now(),
        opening: Some(opening),
        game: None,
        proxy: None,
        error: None,
    })
}

fn run_host(mut host: Host) -> Result<()> {
    let result = EventLoop::with_user_event()
        .build()
        .and_then(|event_loop| {
            host.proxy = Some(event_loop.create_proxy());
            event_loop.run_app(&mut host)
        })
        .map_err(|error| Error(error.to_string()));
    let (mut shutdown, mut error) = (Ok(()), host.error);
    if let Some(mut game) = host.game {
        shutdown = game.runtime.shutdown();
        error = error.or(game.error.take());
    }
    result?;
    match error {
        Some(error) => Err(error),
        None => shutdown,
    }
}

/// What the event loop drives: the game, or its window before there is one.
struct Host {
    start: Instant,
    opening: Option<Opening>,
    game: Option<DesktopGame>,
    proxy: Option<EventLoopProxy<FrameReady>>,
    error: Option<Error>,
}

impl Host {
    fn open(&mut self, event_loop: &ActiveEventLoop, opening: Opening) -> Result<()> {
        let saves = opening.saves.as_deref();
        let chosen = saves.map(crate::app::AppChoices::load).unwrap_or_default();
        let mut steps = Steps {
            start: self.start,
            text: String::new(),
        };
        let window = open_window(event_loop, &opening.window, &chosen)?;
        steps.done("window");
        let there = || steps.done("graphics card and first colour");
        let renderer = Renderer3d::opening(window.clone(), OPENING_COLOR, there);
        let mut renderer = pollster::block_on(renderer)?;
        steps.done("renderer");
        if let Some(proxy) = self.proxy.clone() {
            wait_apart(&mut renderer, proxy)?;
        }
        eprintln!("GPU: {}", renderer.adapter_name());
        let mut game = (opening.load)()?;
        steps.done("scene");
        game.enter(self.proxy.clone());
        match game.dress(renderer, None) {
            Ok(renderer) => game.renderer = Some(renderer),
            Err(error) => {
                let _ = game.runtime.shutdown();
                return Err(error);
            }
        }
        steps.done("uploaded");
        game.steps = Some(steps);
        game.window = Some(window);
        game.last = Instant::now();
        game.shown_at = game.last;
        self.game = Some(game);
        Ok(())
    }
}

impl ApplicationHandler<FrameReady> for Host {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(opening) = self.opening.take() {
            if let Err(error) = self.open(event_loop, opening) {
                self.error = Some(error);
                event_loop.exit();
            }
        } else if let Some(game) = &mut self.game {
            game.enter(self.proxy.clone());
            game.resumed(event_loop);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(game) = &mut self.game {
            game.window_event(event_loop, id, event);
        }
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if let Some(game) = &mut self.game {
            game.device_event(event_loop, id, event);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: FrameReady) {
        if let Some(game) = &mut self.game {
            game.user_event(event_loop, event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(game) = &mut self.game {
            game.about_to_wait(event_loop);
        }
    }
}

impl ApplicationHandler<FrameReady> for DesktopGame {
    fn user_event(&mut self, _: &ActiveEventLoop, _: FrameReady) {
        // Drawn once the input that waits has been read.
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.renderer.is_none() {
            return;
        }
        if self.loading.is_some() {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            let soon = Instant::now() + Duration::from_millis(4);
            event_loop.set_control_flow(ControlFlow::WaitUntil(soon));
            let asked = self
                .renderer
                .as_mut()
                .map(|renderer| renderer.ask_frame(Instant::now()));
            if let Some(Err(error)) = asked {
                self.error = Some(error);
                event_loop.exit();
            }
            return;
        }
        let mut result = Ok(());
        if self.last.elapsed() >= LONGEST_BEAT {
            result = self.go_on();
        }
        // After the window was minimized or a frame failed none is asked for.
        let result = result.and_then(|()| {
            self.renderer.as_mut().map_or(Ok(()), |renderer| {
                match renderer.frame_waits(Instant::now()) {
                    None => renderer.ask_frame(Instant::now()),
                    Some(_) => Ok(()),
                }
            })
        });
        if let Err(error) = result {
            self.error = Some(error);
            event_loop.exit();
        } else if self.quit {
            event_loop.exit();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.last + LONGEST_BEAT));
    }

    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        // A locked cursor stays in place: only its movement counts.
        if let (winit::event::DeviceEvent::MouseMotion { delta }, true) =
            (event, self.cursor.locked)
        {
            self.pointer.motion[0] += delta.0 as f32;
            self.pointer.motion[1] += delta.1 as f32;
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let window = open_window(event_loop, &self.settings.window, &self.chosen)?;
            let renderer = self.create_renderer(&window)?;
            Ok((window, renderer))
        })();
        match result {
            Ok((window, renderer)) => {
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.last = Instant::now();
                self.shown_at = self.last;
                self.window = Some(window);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self
            .window
            .as_ref()
            .filter(|window| window.id() == id)
            .cloned()
        else {
            return;
        };
        if matches!(
            event,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        ) {
            self.input_at = Some(Instant::now());
        }
        let result = match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
                return;
            }
            WindowEvent::Focused(focused) => {
                self.active = focused;
                #[cfg(feature = "gamepad")]
                {
                    self.focused = focused;
                }
                // The window takes the cursor again when it is back.
                self.cursor = crate::Cursor::default();
                if !focused {
                    self.runtime.clear_controls();
                    let _ = window.set_cursor_grab(winit::window::CursorGrabMode::None);
                    window.set_cursor_visible(true);
                }
                Ok(())
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                // A frame may have come while there was no room to draw.
                window.request_redraw();
                Ok(())
            }
            WindowEvent::KeyboardInput { event, .. } => {
                // Typing into a UI Input Field.
                let typing = self.runtime.game().typing();
                if event.state == ElementState::Pressed && typing {
                    self.type_key(&event);
                } else if event.state == ElementState::Pressed {
                    // Ctrl+C is no letter; Alt Gr makes some with both.
                    let held = self.modifiers;
                    let letters = held.control_key() == held.alt_key() && !held.super_key();
                    if let Some(text) = event.text.as_deref().filter(|_| letters) {
                        self.runtime.type_letters(text);
                    }
                }
                if let PhysicalKey::Code(key) = event.physical_key {
                    let pressed = event.state == ElementState::Pressed;
                    if key == KeyCode::Escape && pressed && !self.runtime.game().uses_escape() {
                        event_loop.exit();
                        return;
                    }
                    // Keys typed into an Input Field do not reach the
                    // game's controls (releases still do, and Escape: it
                    // types nothing).
                    if typing && pressed && key != KeyCode::Escape {
                        return;
                    }
                    if !event.repeat {
                        self.runtime.set_key(&format!("{key:?}"), pressed);
                    }
                    self.key(key, pressed, event.repeat)
                } else {
                    Ok(())
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                Ok(())
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer.position = [position.x as f32, position.y as f32];
                self.pointer.inside = true;
                Ok(())
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer.inside = false;
                Ok(())
            }
            WindowEvent::CursorEntered { .. } => {
                self.pointer.inside = true;
                Ok(())
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.pointer.scroll += match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y,
                    winit::event::MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / 40.0,
                };
                Ok(())
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let index = match button {
                    winit::event::MouseButton::Left => Some(0),
                    winit::event::MouseButton::Right => Some(1),
                    winit::event::MouseButton::Middle => Some(2),
                    _ => None,
                };
                if index == Some(0) && state == ElementState::Pressed {
                    // A click on a UI Document's button or toggle.
                    if let Some((node, name)) = self.ui.hit(self.pointer.position) {
                        let toggle = self.ui.toggle_value(
                            node,
                            &name,
                            self.runtime.game().ui_document(node),
                        );
                        self.runtime.click_ui_document(node, &name, toggle);
                    }
                }
                if let Some(index) = index {
                    let down = state == ElementState::Pressed;
                    self.pointer.buttons[index] = down;
                    if down {
                        self.pointer.pressed[index] = true;
                    } else {
                        self.pointer.released[index] = true;
                    }
                }
                if let Some(slot) = self.settings.controls.button(button) {
                    self.runtime
                        .set_control(slot, f32::from(u8::from(state == ElementState::Pressed)))
                } else {
                    Ok(())
                }
            }
            WindowEvent::RedrawRequested => {
                let size = window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                self.draw()
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(error);
            event_loop.exit();
        } else if self.quit {
            event_loop.exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::movement_map, Rules};
    use axiom_scene::Scene;

    #[test]
    fn desktop_controls_reject_aliases_and_reserved_keys() {
        let mut controls = DesktopControls::default();
        controls.mouse.push((MouseButton::Left, 4));
        controls.validate().unwrap();
        assert_eq!(controls.key(KeyCode::KeyW), Some(2));
        assert_eq!(controls.button(MouseButton::Left), Some(4));
        controls.mouse.push((MouseButton::Right, 4));
        assert!(controls.validate().is_err());
        controls.mouse.pop();
        controls.keyboard.push((KeyCode::Escape, 5));
        assert!(controls.validate().is_err());
        controls.keyboard.pop();
        controls.keyboard.push((KeyCode::KeyW, 5));
        assert!(controls.validate().is_err());
        // Space and R may be bound by a game.
        let named = DesktopControls::from_slots(&[
            "Space".to_string(),
            "R".into(),
            "MouseLeft".into(),
            "Shift".into(),
        ])
        .unwrap();
        assert_eq!(named.key(KeyCode::Space), Some(0));
        assert_eq!(named.key(KeyCode::ShiftLeft), Some(3));
        assert_eq!(named.button(MouseButton::Left), Some(2));
        for name in axiom_input::keys::KEY_NAMES {
            // The runtime makes presses of the wheel.
            let mouse = name.starts_with("Mouse") || name.starts_with("Wheel");
            assert!(mouse || key_code(name).is_some(), "{name}");
        }
        let all: Vec<String> = axiom_input::keys::control_names()
            .map(str::to_owned)
            .collect();
        let all = DesktopControls::from_slots(&all).unwrap();
        for button in [MouseButton::Back, MouseButton::Forward] {
            assert!(all.button(button).is_some());
        }
        assert!(DesktopControls::from_slots(&["Escape".to_string()]).is_err());
    }

    /// A camera on (or under) a moving object goes with it.
    #[test]
    fn the_camera_follows_its_object() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str::<Rules>(include_str!("../../../testdata/games/gate.json"))
                .unwrap();
        let mut runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
        let mut settings = DesktopSettings::default();
        let presentation = Presentation::default();
        let still = frame_camera(&settings, &presentation, runtime.game()).unwrap();
        assert_eq!(still.eye, settings.camera.eye);
        settings.view_camera = Some(rules.player);
        let before = frame_camera(&settings, &presentation, runtime.game()).unwrap();
        runtime.set_control(3, 1.0).unwrap();
        for _ in 0..30 {
            runtime.advance(crate::FIXED_DT).unwrap();
        }
        let after = frame_camera(&settings, &presentation, runtime.game()).unwrap();
        assert_ne!(after.eye, before.eye);
        assert_eq!(after.eye, runtime.game().player_position());
        assert_eq!(after.fov_degrees, settings.camera.fov_degrees);
        runtime.shutdown().unwrap();
    }

    /// The game goes on while a thread gets another scene ready, and stays
    /// when there is none.
    #[test]
    fn another_scene_comes_when_it_is_ready() {
        fn load() -> LoadedGame {
            let scene =
                Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
            let rules =
                serde_json::from_str::<Rules>(include_str!("../../../testdata/games/gate.json"))
                    .unwrap();
            let runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
            DesktopGame::load(&root, runtime, DesktopSettings::default()).unwrap()
        }
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let mut game =
            DesktopGame::from_loaded(load()).with_scene_loader(Arc::new(move |name: &str| {
                let _ = wait.lock().unwrap().recv();
                if name != "Second" {
                    return Err(Error("no such scene".into()));
                }
                let loaded = load();
                Ok(Box::new(move || Ok(DesktopGame::from_loaded(loaded))))
            }));
        let ticks = |game: &DesktopGame| game.runtime.game().world().tick();
        let until_there = |game: &mut DesktopGame| {
            let since = Instant::now();
            while game.coming.is_some() {
                game.follow_scene();
                assert!(since.elapsed() < Duration::from_secs(60));
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        game.load_scene("Second".into()).unwrap();
        for _ in 0..20 {
            game.runtime.advance(crate::FIXED_DT).unwrap();
            game.follow_scene();
        }
        assert_eq!(ticks(&game), 20);
        go.send(()).unwrap();
        until_there(&mut game);
        assert_eq!(ticks(&game), 0, "the new scene");
        // One that is not there leaves this one, which may ask again.
        game.runtime.advance(crate::FIXED_DT).unwrap();
        go.send(()).unwrap();
        game.load_scene("Nowhere".into()).unwrap();
        until_there(&mut game);
        assert_eq!(ticks(&game), 1);
        go.send(()).unwrap();
        game.load_scene("Second".into()).unwrap();
        until_there(&mut game);
        assert_eq!(ticks(&game), 0);
        game.runtime.shutdown().unwrap();
    }

    /// An object with a mesh of a script is found again as long as it has
    /// the same one, the look is there, and nobody else took its number.
    #[test]
    fn meshes_of_scripts_are_found_once() {
        let object = |node: u32, model: Option<&'static str>, material| crate::RenderObject {
            node,
            place: Some(3),
            entity: 1,
            asset: Some("own.json"),
            matrix: glam::Mat4::IDENTITY,
            tint: [1.0; 4],
            mesh: None,
            model,
            material,
            opacity: 1.0,
            values: [0.0; 4],
            glow: None,
            front: false,
        };
        let mut slots = Slots::default();
        slots.renew(&BTreeMap::new(), &[], &Default::default());
        let shown = Shown {
            batch: None,
            draw: Some(crate::meshes::RendererDraw::DEFAULT),
            hidden: false,
        };
        let cube = object(7, Some("Cube"), Some("red.amat"));
        // Nothing is known of it yet.
        slots.keep_given(&cube, (40, [1.0; 4]), 0);
        assert!(slots.given.is_empty());
        slots.keep(3, 7, Some("own.json"), shown);
        slots.keep_given(&cube, (40, [0.5; 4]), 0);
        slots.keep_given(&object(8, Some("Cube"), None), (41, [1.0; 4]), 0);
        assert_eq!((slots.looks.len(), slots.instances.len()), (1, 1));
        let given = slots.objects[3].as_ref().unwrap().given.as_ref().unwrap();
        assert_eq!((given.batch, given.tint), (0, [0.5; 4]));
        assert!(given.is_of(&cube, 0));
        // Hidden levels of other objects do not send it the long way.
        for hidden in [BTreeSet::new(), BTreeSet::from([8, 9])] {
            let way = |forgotten| quick(&slots.objects, &cube, forgotten, &hidden);
            assert!(matches!(way(0), Quick::Drawn(0, _)));
            assert!(matches!(way(1), Quick::Unknown));
        }
        let own = BTreeSet::from([7]);
        let way = quick(&slots.objects, &cube, 0, &own);
        assert!(matches!(way, Quick::Unseen));
        assert!(!given.is_of(&cube, 1), "looks went away");
        assert!(!given.is_of(&object(7, Some("Sphere"), Some("red.amat")), 0));
        assert!(!given.is_of(&object(7, Some("Cube"), None), 0));
        // The same look again is the same batch.
        slots.keep_given(&object(7, Some("Cube"), None), (40, [1.0; 4]), 0);
        assert_eq!(slots.looks.len(), 1);
        slots.renew(&BTreeMap::new(), &[], &Default::default());
        assert!(slots.given.is_empty() && slots.instances.is_empty());
    }

    #[test]
    fn letters_with_control_are_no_text() {
        use winit::keyboard::ModifiersState as Held;
        let texts = [
            Held::empty(),
            Held::SHIFT,
            Held::ALT,
            Held::CONTROL | Held::ALT,
        ];
        assert!(texts.into_iter().all(types_text));
        let orders = [Held::CONTROL, Held::CONTROL | Held::SHIFT, Held::SUPER];
        assert!(!orders.into_iter().any(types_text));
    }

    /// R and Space restart and pause only games run without a build.
    #[test]
    fn shipped_games_keep_space_and_r_for_their_scripts() {
        let play = |title: Option<&str>| {
            let scene =
                Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
            let rules =
                serde_json::from_str::<Rules>(include_str!("../../../testdata/games/gate.json"))
                    .unwrap();
            let runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
            let mut settings = DesktopSettings::default();
            settings.window.title = title.map(Into::into);
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
            let mut game = DesktopGame::new(&root, runtime, settings).unwrap();
            game.runtime.advance(crate::FIXED_DT).unwrap();
            game.key(KeyCode::Space, true, false).unwrap();
            let paused = game.runtime.state() == ApplicationState::Paused;
            game.key(KeyCode::Space, true, false).unwrap();
            assert_eq!(game.runtime.state(), ApplicationState::Running);
            game.key(KeyCode::KeyR, true, false).unwrap();
            let restarted = game.runtime.game().world().tick() == 0;
            game.runtime.shutdown().unwrap();
            (paused, restarted)
        };
        assert_eq!(play(None), (true, true));
        assert_eq!(play(Some("My Game")), (false, false));
    }

    /// An assigned material is drawn on objects with vertices of their own
    /// (skinned), also on those that enter the game later.
    #[test]
    fn skinned_objects_are_prepared_with_their_assigned_material() {
        use axiom_scene::{Document, Node, Transform};
        let root = std::env::temp_dir().join(format!("axiom-skin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("mesh.obj"),
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nvt 0 0\nf 1/1/1 2/1/1 3/1/1\n",
        )
        .unwrap();
        std::fs::write(root.join("white.ppm"), b"P6\n1 1\n255\n\xff\xff\xff").unwrap();
        std::fs::write(
            root.join("skin.askin"),
            serde_json::json!({
                "version": 1,
                "joints": ["Bone"],
                "inverse_binds": [glam::Mat4::IDENTITY.to_cols_array()],
                "influences": vec![
                    serde_json::json!({"joints": [0, 0, 0, 0], "weights": [1.0, 0.0, 0.0, 0.0]});
                    3
                ],
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("body.json"),
            serde_json::json!({
                "mesh": "mesh.obj", "texture": "white.ppm",
                "tint": [1.0, 0.0, 0.0, 1.0], "skin": "skin.askin",
            })
            .to_string(),
        )
        .unwrap();
        let node = |id: u32, parent: Option<u32>, name: &str, asset: Option<&str>| Node {
            id,
            name: name.into(),
            parent,
            transform: Transform::default(),
            asset: asset.map(Into::into),
        };
        // The same model three times: as imported, blue, and blue but
        // switched off at the start.
        let mut nodes = Vec::new();
        for id in [10, 20, 30] {
            nodes.push(node(id, None, "Model", None));
            nodes.push(node(id + 1, Some(id), "Bone", None));
            nodes.push(node(id + 2, Some(id), "Mesh", Some("body.json")));
        }
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut runtime = GameRuntime::with_setup(
            &scene,
            &Rules::physics_only(Vec::new()),
            movement_map(),
            |setup| setup.set_objects(BTreeSet::from([30]), BTreeMap::new()),
        )
        .unwrap();
        let blue = axiom_assets::surfaces::SurfaceMaterial {
            tint: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        };
        let mut settings = DesktopSettings::default();
        settings
            .surfaces
            .materials
            .insert("blue".into(), blue.clone());
        for id in [22, 32] {
            settings.surfaces.assignments.insert(id, "blue".into());
        }
        let (batches, skins) = DesktopGame::prepare(&root, runtime.game(), &settings).unwrap();
        assert_eq!(skins.len(), 3);
        assert_eq!(batches["#skin/12"].settings.tint, [1.0, 0.0, 0.0, 1.0]);
        // Skinned objects draw their own copy, the others what they share.
        let key = |node: u32, asset: Option<&str>| {
            let (_, key, skinned) = batch_key(&batches, &settings.surfaces, node, asset);
            (key, skinned)
        };
        assert_eq!(key(12, Some("any")), ("#skin/12".into(), true));
        assert_eq!(key(99, Some("any")), ("any".into(), false));
        assert_eq!(key(99, None), (String::new(), false));
        assert_eq!(batches["#skin/22"].settings, blue.settings());
        assert_eq!(batches["#skin/32"].settings, blue.settings());
        runtime.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_preparation_uses_project_materials_without_opening_gpu() {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str::<Rules>(include_str!("../../../testdata/games/gate.json"))
                .unwrap();
        let mut runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut settings = DesktopSettings::default();
        settings.materials.insert(
            "demo-alt.json".into(),
            MaterialSettings {
                tint: [0.1, 0.2, 0.3, 1.0],
                ..Default::default()
            },
        );
        let (batches, skins) = DesktopGame::prepare(&root, runtime.game(), &settings).unwrap();
        assert!(skins.is_empty());
        assert_eq!(batches["demo-alt.json"].settings.tint, [0.1, 0.2, 0.3, 1.0]);
        assert!(batches["demo-alt.json"].asset.is_some());
        assert!(batches[""].asset.is_none());
        settings.materials.get_mut("demo-alt.json").unwrap().tint[0] = 2.0;
        assert!(DesktopGame::prepare(&root, runtime.game(), &settings).is_err());
        runtime.shutdown().unwrap();
    }
}
