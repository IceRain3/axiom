//! Replaceable Scene View provider. Native rendering and camera navigation.
use crate::authoring::colliders::{wireframe, Wireframe};
use crate::gizmo::{self, Drag, Gizmo, Handle, Space, Tool};
use crate::i18n::t;
use crate::shell::{LogLevel, ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use crate::uploads::{Look, Uploads};
use crate::viewport::{project, Bounds, Ray};
use axiom_animation::model::Value as ClipValue;
use axiom_assets::cache::AssetCache;
use axiom_assets::AssetStore;
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use axiom_game::runtime::GameRuntime;
use axiom_render::{
    gpu3d::{GpuContext, RenderTarget, Renderer3d},
    scene3d::{Camera3d, Instance3d},
    shadows::ShadowSettings,
};
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SCENE_ROLE: &str = "scene_view";
pub const SCENE_REVISION: u32 = 1;
pub static SCENE_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

/// The two GPU views a scene provider draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ViewKind {
    /// Editor camera with grid, gizmos and overlays.
    Scene,
    /// What the game shows: the running game or the main camera.
    Game,
}

/// One window's textures for the Scene and Game views. A tab shows its
/// view with [`ViewTextures::show`]; after the UI pass the host renders every
/// requested view at the requested size into that texture, so a view can
/// live in any docked tab or separate OS window.
pub struct ViewTextures {
    ids: BTreeMap<ViewKind, egui::TextureId>,
    requests: Vec<(ViewKind, [u32; 2])>,
}

impl ViewTextures {
    pub fn new(ids: impl IntoIterator<Item = (ViewKind, egui::TextureId)>) -> Self {
        Self {
            ids: ids.into_iter().collect(),
            requests: Vec::new(),
        }
    }

    pub fn id(&self, kind: ViewKind) -> Option<egui::TextureId> {
        self.ids.get(&kind).copied()
    }

    /// Paint `kind` into `rect` and request it for this frame.
    pub fn show(&mut self, ui: &egui::Ui, kind: ViewKind, rect: egui::Rect) {
        let Some(id) = self.id(kind) else {
            return;
        };
        let scale = ui.ctx().pixels_per_point();
        let size = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        self.requests.retain(|(requested, _)| *requested != kind);
        self.requests.push((kind, size));
        ui.painter_at(rect).image(
            id,
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }

    pub fn take_requests(&mut self) -> Vec<(ViewKind, [u32; 2])> {
        std::mem::take(&mut self.requests)
    }
}

/// The native UI hosts a replaceable scene provider. It owns its GPU
/// resources and view state; project objects live only in ProjectSession.
/// Play mode of the Game view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayCommand {
    Play,
    Stop,
    /// Pause or resume.
    Pause,
    /// One frame while paused.
    Step,
}

pub trait SceneView {
    /// The Scene tab: editor camera, selection and gizmos (also while playing).
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession, views: &mut ViewTextures);
    /// The Game tab: the running game, or the main camera's view.
    fn game_ui(
        &mut self,
        ui: &mut egui::Ui,
        _session: &mut ProjectSession,
        _views: &mut ViewTextures,
    ) {
        ui.label(t("Окно «Игра» недоступно."));
    }
    fn play_state(&self) -> PlayState {
        PlayState::Stopped
    }
    fn play(&mut self, _session: &mut ProjectSession, _command: PlayCommand) -> Result<()> {
        Err(Error("play mode is not supported".into()))
    }
    /// Advance a running game by wall-clock time, once per host frame,
    /// whichever tabs are visible. An error stopped the game (it is logged).
    fn tick(&mut self, _session: &mut ProjectSession) -> Result<()> {
        Ok(())
    }
    /// Shaders are being compiled: the views look different when they are.
    fn compiling(&self) -> bool {
        false
    }
    /// Render `kind` at `size` pixels; the texture lives until the next call.
    fn render_view(&mut self, kind: ViewKind, size: [u32; 2]) -> Result<&wgpu::TextureView>;
}

/// Creates the scene provider on the host's shared GPU device; its views
/// are textures in `format` that any editor window can show.
#[derive(Clone, Copy)]
pub struct SceneDriver {
    pub create: fn(&GpuContext, wgpu::TextureFormat) -> Result<Box<dyn SceneView>>,
}

pub struct SystemScene;
impl Plugin for SystemScene {
    fn name(&self) -> &'static str {
        SCENE_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(SceneDriver {
            create: |context, format| Ok(Box::new(Viewport::new(context, format)?)),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemScene,
        SCENE_REVISION,
        "system_scene",
        7,
        &SCENE_REQUIREMENTS,
    )
}

#[derive(Clone, Copy)]
struct Orbit {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 0.7,
            pitch: 0.45,
            distance: 18.0,
        }
    }
}

impl Orbit {
    fn camera(self) -> Camera3d {
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        Camera3d {
            eye: (self.target + direction * self.distance).to_array(),
            target: self.target.to_array(),
            fov_degrees: 50.0,
            ..Camera3d::default()
        }
    }

    fn rotate(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.54, 1.54);
    }

    fn zoom(&mut self, delta: f32) {
        self.distance = (self.distance * (-delta * 0.004).exp()).clamp(0.5, 500.0);
    }

    fn eye(self) -> Vec3 {
        Vec3::from_array(self.camera().eye)
    }

    fn forward(self) -> Vec3 {
        (self.target - self.eye()).normalize()
    }

    /// Look around from the eye (Unity right-button drag): the eye stays.
    fn look(&mut self, dx: f32, dy: f32) {
        let eye = self.eye();
        self.rotate(dx, dy);
        let direction = Vec3::from_array(self.camera().eye) - self.target;
        self.target = eye - direction;
    }

    /// Move eye and target together (fly, framing).
    fn translate(&mut self, delta: Vec3) {
        self.target = (self.target + delta).clamp(Vec3::splat(-100000.0), Vec3::splat(100000.0));
    }

    /// Part of the way to another view, 0 to 1, slow at both ends.
    fn toward(self, other: Self, share: f32) -> Self {
        let share = share.clamp(0.0, 1.0);
        let share = share * share * (3.0 - 2.0 * share);
        let half = std::f32::consts::PI;
        let turn = (other.yaw - self.yaw + half).rem_euclid(half * 2.0) - half;
        Self {
            target: self.target.lerp(other.target, share),
            yaw: self.yaw + turn * share,
            pitch: self.pitch + (other.pitch - self.pitch) * share,
            distance: self.distance * (other.distance / self.distance).powf(share),
        }
    }

    /// Centre `center` with a sphere of `radius` filling the view (F).
    fn frame(&mut self, center: Vec3, radius: f32) {
        self.target = center;
        let half = 25.0_f32.to_radians();
        self.distance = (radius.max(0.25) / half.sin() * 1.15).clamp(0.5, 500.0);
    }

    /// Look along a world axis from the given side (view gizmo clicks).
    fn align(&mut self, toward_eye: Vec3) {
        if toward_eye.y.abs() > 0.5 {
            self.pitch = 1.54 * toward_eye.y.signum();
            self.yaw = 0.0;
        } else {
            self.pitch = 0.0;
            self.yaw = toward_eye
                .x
                .atan2(toward_eye.z)
                .rem_euclid(std::f32::consts::TAU);
        }
    }

    fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let camera = self.camera();
        let forward = (self.target - Vec3::from_array(camera.eye)).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let scale = 2.0 * self.distance * (25.0_f32.to_radians()).tan() / height.max(1.0);
        self.target = (self.target + (-right * dx + up * dy) * scale)
            .clamp(Vec3::splat(-100000.0), Vec3::splat(100000.0));
    }
}

/// Whether the key or mouse button named in project input settings is
/// held; mouse buttons count only over the Game view.
fn key_held(input: &egui::InputState, keys: &GameKeys, name: &str, over: bool) -> bool {
    use egui::PointerButton;
    // A click between two frames counts.
    let button = |button| {
        over && (input.pointer.button_down(button) || input.pointer.button_pressed(button))
    };
    match name {
        "Mouse4" => button(PointerButton::Extra1),
        "Mouse5" => button(PointerButton::Extra2),
        "MouseLeft" => button(PointerButton::Primary),
        "MouseRight" => button(PointerButton::Secondary),
        "MouseMiddle" => button(PointerButton::Middle),
        _ => match (&keys.physical, axiom_game::desktop::key_code(name)) {
            (Some(keys), Some(code)) => {
                keys.held.contains(&code) || keys.changed.contains(&(code, true))
            }
            (Some(_), None) => false,
            (None, _) => match name {
                "Shift" => input.modifiers.shift,
                "Ctrl" => input.modifiers.ctrl,
                "Alt" => input.modifiers.alt,
                _ => egui_key(name).is_some_and(|key| keys.held.contains(&key)),
            },
        },
    }
}

/// The keys of the keyboard as the window has them. egui does not tell the
/// right Shift from the left one, nor the digits of the numpad from others.
#[derive(Default, Clone)]
pub(crate) struct PhysicalKeys {
    held: std::collections::BTreeSet<winit::keyboard::KeyCode>,
    changed: Vec<(winit::keyboard::KeyCode, bool)>,
}

impl PhysicalKeys {
    fn id() -> egui::Id {
        egui::Id::new("axiom_physical_keys")
    }

    /// Keep what an event of the window says for the game view in it.
    pub(crate) fn note(context: &egui::Context, event: &winit::event::WindowEvent) {
        use winit::event::WindowEvent;
        let key = match event {
            WindowEvent::KeyboardInput { event, .. } if !event.repeat => match event.physical_key {
                winit::keyboard::PhysicalKey::Code(code) => Some((code, event.state.is_pressed())),
                _ => return,
            },
            WindowEvent::Focused(false) => None,
            _ => return,
        };
        context.data_mut(|data| {
            let keys = data.get_temp_mut_or_default::<Self>(Self::id());
            keys.put(key);
        });
    }

    /// A key went down or up; None: all are let go.
    fn put(&mut self, key: Option<(winit::keyboard::KeyCode, bool)>) {
        // Nobody asks while no game view is there.
        if self.changed.len() > 256 {
            self.changed.clear();
        }
        match key {
            Some((code, true)) => {
                if self.held.insert(code) {
                    self.changed.push((code, true));
                }
            }
            Some((code, false)) => {
                if self.held.remove(&code) {
                    self.changed.push((code, false));
                }
            }
            None => {
                let held = std::mem::take(&mut self.held);
                self.changed
                    .extend(held.into_iter().map(|code| (code, false)));
            }
        }
    }

    /// The keys with what changed since the last time; None: no window
    /// tells.
    fn take(context: &egui::Context) -> Option<Self> {
        context.data_mut(|data| {
            data.get_temp::<Self>(Self::id())?;
            let keys = data.get_temp_mut_or_default::<Self>(Self::id());
            let taken = keys.clone();
            keys.changed.clear();
            Some(taken)
        })
    }
}

/// The keys held for the game, by their place on the keyboard as in a built
/// game: Shift and the layout change what a key types, not which one it is.
#[derive(Default)]
struct GameKeys {
    held: std::collections::BTreeSet<egui::Key>,
    /// Those of the window, when it tells.
    physical: Option<PhysicalKeys>,
}

impl GameKeys {
    /// What was pressed and released since the frame before, once each.
    fn follow(&mut self, input: &egui::InputState) -> Vec<(egui::Key, bool)> {
        let mut changed = Vec::new();
        for event in &input.events {
            let egui::Event::Key {
                key,
                physical_key,
                pressed,
                ..
            } = event
            else {
                continue;
            };
            let key = physical_key.unwrap_or(*key);
            let new = if *pressed {
                self.held.insert(key)
            } else {
                self.held.remove(&key)
            };
            if new {
                changed.push((key, *pressed));
            }
        }
        // A window without the focus hears of no release.
        if !input.focused {
            changed.extend(
                std::mem::take(&mut self.held)
                    .into_iter()
                    .map(|key| (key, false)),
            );
        }
        changed
    }
}

/// Lines the wheel turned this frame, as in a built game. egui turns it into
/// scrolling sideways with Shift and into zooming with Ctrl; a game reads
/// those keys itself.
fn wheel_lines(input: &egui::InputState, pixels_per_point: f32) -> f32 {
    let events = input.events.iter();
    events
        .map(|event| {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            else {
                return 0.0;
            };
            // macOS turns it sideways itself.
            let turned = if modifiers.shift && delta.y == 0.0 {
                delta.x
            } else {
                delta.y
            };
            match unit {
                egui::MouseWheelUnit::Line => turned,
                egui::MouseWheelUnit::Point => turned * pixels_per_point / 40.0,
                egui::MouseWheelUnit::Page => turned * 10.0,
            }
        })
        .sum()
}

/// The egui key of a portable key name (`axiom_project::KEY_NAMES`).
fn egui_key(name: &str) -> Option<egui::Key> {
    use egui::Key;
    Some(match name {
        "Space" => Key::Space,
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Up" => Key::ArrowUp,
        "Down" => Key::ArrowDown,
        "Left" => Key::ArrowLeft,
        "Right" => Key::ArrowRight,
        "0" => Key::Num0,
        "1" => Key::Num1,
        "2" => Key::Num2,
        "3" => Key::Num3,
        "4" => Key::Num4,
        "5" => Key::Num5,
        "6" => Key::Num6,
        "7" => Key::Num7,
        "8" => Key::Num8,
        "9" => Key::Num9,
        _ => Key::from_name(name)?,
    })
}

/// Another scene of the project, read and started on a thread of its own.
struct Coming {
    name: String,
    ready: std::sync::mpsc::Receiver<Result<StartedScene>>,
}

type StartedScene = (axiom_project::Project, axiom_project::Playable, GameRuntime);

impl Coming {
    fn load(session: &ProjectSession, name: &str) -> Result<Self> {
        let root = session.root().to_owned();
        let input = session.project_settings()?.compile_input()?;
        let wanted = name.to_owned();
        let (tell, ready) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("axiom-scene".into())
            .spawn(move || {
                let start = || {
                    let project = axiom_project::Project::load_named_scene(&root, &wanted)?;
                    let playable = project.for_play(&root)?;
                    let runtime = playable.project.start_project_game(&root, &input)?;
                    Ok((project, playable, runtime))
                };
                // Nobody listens once the game is over.
                let _ = tell.send(start());
            })
            .map_err(|error| Error(format!("the scene needs a thread: {error}")))?;
        Ok(Self {
            name: name.to_owned(),
            ready,
        })
    }
}

struct Preview {
    runtime: GameRuntime,
    /// The changes of clips it has.
    clips: u64,
    /// The changes of controllers it has.
    controllers: u64,
    last: Instant,
    camera: Camera3d,
    /// The main camera node and its field of view: the camera follows its
    /// node (and parents) while the game runs.
    camera_node: Option<u32>,
    /// Key name of each input control slot.
    slots: Vec<String>,
    /// Gamepads, one input device each (when an action binds one).
    gamepads: Option<axiom_game::desktop::GamepadDevices>,
    /// Object transforms last given to the game and the session revision
    /// they were read at: Inspector and gizmo edits made while playing move
    /// the running objects (Unity's Play mode).
    placed: BTreeMap<u32, axiom_scene::Transform>,
    placed_revision: u64,
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.runtime.shutdown();
    }
}

/// A skinned object: its deformation and its own GPU copy of the mesh.
fn cloth_slot(id: u32) -> String {
    format!("#cloth/{id}")
}

fn video_slot(id: u32) -> String {
    format!("#video/{id}")
}

struct SkinSlot {
    mesh: axiom_game::skinning::SkinnedMesh,
    asset: Arc<axiom_assets::Asset>,
    handle: u32,
    tint: [f32; 4],
    bounds: Bounds,
}

/// An Animator clip previewed in Edit mode (the inspector's ▶).
struct EditAnimation {
    root: u32,
    clip: usize,
    revision: u64,
    animators: axiom_game::animators::SceneAnimators,
    clock: Instant,
}

/// The line of sight through the pointer.
fn pointer_ray(ctx: &egui::Context, rect: egui::Rect, vp: Mat4) -> Option<Ray> {
    let point = ctx.input(|input| input.pointer.latest_pos())?;
    let uv = Vec2::new(
        (point.x - rect.min.x) / rect.width(),
        (point.y - rect.min.y) / rect.height(),
    );
    Ray::from_viewport(vp, uv)
}

/// The sphere around some objects and all under them: around their meshes,
/// else around their icons and colliders, else around their places. None for
/// objects of the interface, which are not in the scene.
fn sphere_of(
    project: &axiom_project::Project,
    ids: &[u32],
    shapes: &[(u32, Mat4, Bounds)],
    worlds: &BTreeMap<u32, Mat4>,
) -> Option<(Vec3, f32)> {
    let interface = |id: &u32| project.ui.rect_transforms.contains_key(id);
    let mut under: std::collections::BTreeSet<u32> =
        ids.iter().copied().filter(|id| !interface(id)).collect();
    if under.is_empty() {
        return None;
    }
    let mut known = 0;
    while known != under.len() {
        known = under.len();
        let nodes = project.scene.nodes.iter();
        let children = nodes.filter(|node| node.parent.is_some_and(|id| under.contains(&id)));
        let children: Vec<u32> = children.map(|node| node.id).collect();
        under.extend(children);
    }
    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    let mut around = |meshes: bool| {
        for (id, model, bounds) in shapes {
            if under.contains(id) && project.empty_nodes.contains(id) != meshes {
                for corner in 0..8 {
                    let pick = |axis: usize| match corner >> axis & 1 {
                        0 => bounds.min[axis],
                        _ => bounds.max[axis],
                    };
                    let at = model.transform_point3(Vec3::new(pick(0), pick(1), pick(2)));
                    low = low.min(at);
                    high = high.max(at);
                }
            }
        }
        low.is_finite() && high.is_finite()
    };
    if around(true) {
        return Some(((low + high) * 0.5, (high - low).length() * 0.5));
    }
    if around(false) {
        // An icon says nothing about a size.
        return Some(((low + high) * 0.5, ((high - low).length() * 0.5).max(1.0)));
    }
    let places = ids.iter().filter_map(|id| worlds.get(id));
    let mut far = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for place in places.map(|world| world.w_axis.truncate()) {
        far = (far.0.min(place), far.1.max(place));
    }
    let size = (far.1 - far.0).length() * 0.5;
    size.is_finite()
        .then(|| ((far.0 + far.1) * 0.5, size.max(1.0)))
}

/// Seconds the camera takes to go to an object.
const GLIDE: f32 = 0.2;

struct Viewport {
    /// What a second view is made with.
    context: GpuContext,
    format: wgpu::TextureFormat,
    /// The Scene tab of an open prefab. The scene keeps its own view: its
    /// camera, and what the video card has of it.
    prefab_view: Option<Box<Viewport>>,
    /// The Scene tab shows interfaces over the view, as the Game tab does.
    shows_interface: bool,
    renderer: Renderer3d,
    orbit: Orbit,
    /// The view goes from one place to another, for so many seconds now.
    glide: Option<(Orbit, Orbit, f32)>,
    grid: bool,
    /// Show the sky behind the scene (else a plain dark background).
    sky: bool,
    show_all_colliders: bool,
    /// Collider wireframes; the flag marks triggers (drawn in amber).
    collider_lines: Vec<(u32, Wireframe, bool)>,
    /// Outline of the baked navigation floors, and the floors.
    nav_edges: Option<(Arc<axiom_project::NavMesh>, Vec<[Vec3; 2]>)>,
    /// The project's post-processing before Volumes.
    base_post: axiom_render::postprocess::PostSettings,
    /// Seconds of Edit-mode particle simulation (wind gusts).
    edit_time: f32,
    batches: DrawBatches,
    /// Meshes the running game's scripts made.
    runtime_meshes: axiom_game::mesh_painter::MeshPainter,
    /// When their files were looked at.
    materials_looked: Instant,
    library: std::sync::Arc<axiom_assets::surfaces::MaterialLibrary>,
    /// The main camera object and the colour behind the scene seen
    /// through it (None: its sky).
    main_camera_node: Option<u32>,
    background: Option<[f32; 3]>,
    objects: Vec<(u32, Mat4, Bounds)>,
    cameras: Vec<(u32, Camera3d)>,
    /// Light objects: world matrix and settings, for markers.
    lights: Vec<(u32, Mat4, axiom_project::LightSettings)>,
    /// Audio Sources: world matrix and 3D range (None for 2D sound).
    sounds: Vec<(u32, Mat4, Option<f32>)>,
    /// Particle System objects (markers).
    emitters: Vec<(u32, Mat4)>,
    /// Simulated particles: selected systems in edit mode (like Unity),
    /// every system while playing.
    particles: axiom_game::particles::SceneParticles,
    /// Restart requests seen and the time of the last particle update.
    particle_restarts: u64,
    particle_clock: Instant,
    /// Halos, lens flares, lines, trails, projectors and Visual Effects:
    /// runtime state, projector images, this frame's GPU steps and the
    /// world matrices of their objects.
    effects: axiom_game::effects::SceneEffects,
    effect_textures: axiom_game::effects::EffectTextures,
    effect_steps: Vec<axiom_render::effects::VisualEffectDraw>,
    effect_worlds: BTreeMap<u32, Mat4>,
    effect_restarts: u64,
    effect_clock: Instant,
    /// The document generation and revision the effects were taken from and
    /// when their images were last looked for; those in the game.
    effects_of: Option<((u64, u64), Instant)>,
    effects_shown: Vec<u32>,
    /// Objects with effect components: world matrix and marker icon.
    effect_markers: Vec<(u32, Mat4, &'static str)>,
    /// The pointer over the Game tab this frame (Event System input).
    game_pointer: axiom_game::events::PointerInput,
    /// The pointer over the Game tab in its pixels (UI Document hover).
    ui_pointer: Option<[f32; 2]>,
    /// Canvas (uGUI) drawing in the Game view.
    canvas: axiom_game::ui_canvas::CanvasPainter,
    /// Text Meshes in both views.
    texts: axiom_game::text_mesh::TextMeshPainter,
    /// The project's Canvas objects while stopped, and object parents.
    canvas_scene: Option<CanvasSnapshot>,
    /// Video Player clips and frames; objects whose material shows a
    /// video draw their own mesh copy: (handle, tint, bounds).
    videos: axiom_game::video_render::VideoFrames,
    video_meshes: BTreeMap<u32, (u32, [f32; 4], Bounds)>,
    /// UI Documents drawn over the Game view.
    ui_documents: axiom_game::ui_render::UiDocuments,
    /// A tile brush stroke in progress: the last pointer position.
    tile_stroke: Option<egui::Pos2>,
    /// Profiler: start of the last frame, the last simulation step
    /// (milliseconds, ticks) and the last view's render statistics.
    frame_clock: Option<Instant>,
    last_game: (f32, u32),
    last_stats: axiom_render::gpu3d::RenderStats,
    main_camera: Option<Camera3d>,
    /// What Play shows first: the main camera or the project's default view.
    game_camera: Option<Camera3d>,
    camera_view: bool,
    context_target: Option<u32>,
    /// Decoded meshes and skins, and what of them is on the graphics card.
    assets: AssetCache,
    skin_files: axiom_game::skinning::SkinFiles,
    uploads: Uploads,
    /// Uploaded meshes by asset path: (handle, tint, local bounds).
    meshes: BTreeMap<String, (u32, [f32; 4], Bounds)>,
    /// Skinned objects by node.
    skins: BTreeMap<u32, SkinSlot>,
    /// Cloth objects' own GPU mesh copies and the cloth stamp drawn.
    cloths: BTreeMap<u32, (u32, [f32; 4], Option<u64>)>,
    /// Game tick the skins were last deformed at while playing.
    skin_stamp: Option<(u64, u64)>,
    edit_animation: Option<EditAnimation>,
    /// The pose of the Animation window that is shown.
    pose_version: u64,
    /// Problems that do not stop drawing (a skin whose bones are missing).
    notice: String,
    /// Uploaded per-material mesh variants by surface key.
    variants: BTreeMap<String, (u32, [f32; 4], Bounds)>,
    node_surfaces: BTreeMap<u32, (u32, [f32; 4], Bounds)>,
    /// World matrix of every node (gizmo pivots, framing).
    worlds: BTreeMap<u32, Mat4>,
    /// While playing: where the running game has each authored object; the
    /// gizmo and collider outlines follow these.
    live_worlds: BTreeMap<u32, Mat4>,
    preview: Option<Preview>,
    revision: Option<u64>,
    /// (document generation, content revision) the GPU assets belong to.
    content: Option<(u64, u64)>,
    tool: Tool,
    space: Space,
    snap: bool,
    paused: bool,
    step: bool,
    /// Scene and Game textures.
    targets: (Option<RenderTarget>, Option<RenderTarget>),
    /// Game input captured by a focused Game tab, by slot.
    /// Held state of each input slot this frame (project input settings).
    controls: Vec<bool>,
    /// The mouse cursor is held for the game.
    cursor_locked: bool,
    /// Focus the Game view on its next frame (after Play).
    focus_game: bool,
    frame_times: std::collections::VecDeque<f32>,
    drag: Option<Drag>,
    /// Other selected objects moved with the primary while dragging:
    /// (id, parent world, start world).
    group: Vec<(u32, Mat4, Mat4)>,
    /// Lighting last pushed to the renderer.
    lighting: Option<(
        axiom_project::LightingSettings,
        axiom_project::ResolvedLights,
    )>,
    /// The running game's lights the renderer has instead.
    live_lighting: Option<(axiom_render::lighting::LightRig, ShadowSettings)>,
    /// What scripts of the running game chose (`ctx.shadow_quality`).
    app_choices: axiom_game::app::AppChoices,
    /// That there are too many lamps with shadows, in this game.
    lamps_told: bool,
    suns: axiom_game::lights::SunWatch,
    /// The game broke down where nothing can be told: the next tick ends it.
    broken: Option<Error>,
    /// Where a game is to break down in a test.
    #[cfg(test)]
    breaks: Option<&'static str>,
    /// The main camera's angle for what is drawn over the world.
    front_fov: Option<f32>,
    /// The scene the running game goes on to once it is ready.
    coming: Option<Coming>,
    game_keys: GameKeys,
    /// Where the values it saves go; closing it waits for the last ones.
    save_files: Option<axiom_game::saves::SaveFiles>,
    hovered: Option<Handle>,
    /// The right button is held over the view: look and WASD fly.
    flying: bool,
    rect: egui::Rect,
    error: String,
}

/// What a key or the clipboard does to the text of an Input Field.
fn text_edit(event: &egui::Event) -> Option<axiom_game::ui_edit::TextEdit> {
    use axiom_game::ui_edit::TextEdit;
    Some(match event {
        egui::Event::Text(typed) => TextEdit::Insert(typed.clone()),
        egui::Event::Paste(text) => TextEdit::Insert(text.replace('\r', "")),
        egui::Event::Copy => TextEdit::Copy,
        egui::Event::Cut => TextEdit::Cut,
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            let word = modifiers.ctrl || modifiers.alt;
            let select = modifiers.shift;
            match key {
                egui::Key::A if modifiers.command => TextEdit::SelectAll,
                egui::Key::Z if modifiers.command && select => TextEdit::Redo,
                egui::Key::Z if modifiers.command => TextEdit::Undo,
                egui::Key::Y if modifiers.command => TextEdit::Redo,
                egui::Key::ArrowLeft => TextEdit::Left { word, select },
                egui::Key::ArrowRight => TextEdit::Right { word, select },
                egui::Key::ArrowUp => TextEdit::Up { select },
                egui::Key::ArrowDown => TextEdit::Down { select },
                egui::Key::Home => TextEdit::Home { select },
                egui::Key::End => TextEdit::End { select },
                egui::Key::Backspace => TextEdit::Backspace,
                egui::Key::Delete => TextEdit::Delete,
                egui::Key::Enter => TextEdit::Submit,
                _ => return None,
            }
        }
        _ => return None,
    })
}

impl Viewport {
    fn new(context: &GpuContext, format: wgpu::TextureFormat) -> Result<Self> {
        let mut renderer = pollster::block_on(Renderer3d::offscreen(context, format))?;
        // A new material is seen when its shader is there; no frame waits.
        renderer.compile_apart();
        Ok(Self {
            context: context.clone(),
            format,
            prefab_view: None,
            shows_interface: false,
            renderer,
            orbit: Orbit::default(),
            glide: None,
            grid: true,
            sky: true,
            show_all_colliders: false,
            collider_lines: Vec::new(),
            nav_edges: None,
            base_post: Default::default(),
            edit_time: 0.0,
            batches: DrawBatches::default(),
            runtime_meshes: Default::default(),
            materials_looked: Instant::now(),
            library: Default::default(),
            main_camera_node: None,
            background: Some(axiom_render::scene3d::DEFAULT_BACKGROUND),
            objects: Vec::new(),
            cameras: Vec::new(),
            lights: Vec::new(),
            sounds: Vec::new(),
            emitters: Vec::new(),
            particles: Default::default(),
            particle_restarts: 0,
            particle_clock: Instant::now(),
            effects: Default::default(),
            effect_textures: Default::default(),
            effect_steps: Vec::new(),
            effect_worlds: BTreeMap::new(),
            effect_restarts: 0,
            effect_clock: Instant::now(),
            effects_of: None,
            effects_shown: Vec::new(),
            effect_markers: Vec::new(),
            game_pointer: Default::default(),
            ui_pointer: None,
            canvas: Default::default(),
            texts: Default::default(),
            canvas_scene: None,
            videos: Default::default(),
            video_meshes: BTreeMap::new(),
            ui_documents: Default::default(),
            tile_stroke: None,
            frame_clock: None,
            last_game: (0.0, 0),
            last_stats: Default::default(),
            main_camera: None,
            game_camera: None,
            camera_view: false,
            context_target: None,
            assets: AssetCache::default(),
            skin_files: Default::default(),
            uploads: Uploads::default(),
            meshes: BTreeMap::new(),
            skins: BTreeMap::new(),
            cloths: BTreeMap::new(),
            skin_stamp: None,
            edit_animation: None,
            pose_version: 0,
            notice: String::new(),
            variants: BTreeMap::new(),
            node_surfaces: BTreeMap::new(),
            worlds: BTreeMap::new(),
            live_worlds: BTreeMap::new(),
            preview: None,
            revision: None,
            content: None,
            tool: Tool::Move,
            space: Space::Global,
            snap: false,
            paused: false,
            step: false,
            targets: (None, None),
            controls: Vec::new(),
            cursor_locked: false,
            focus_game: false,
            frame_times: std::collections::VecDeque::new(),
            drag: None,
            group: Vec::new(),
            lighting: None,
            live_lighting: None,
            app_choices: Default::default(),
            lamps_told: false,
            suns: Default::default(),
            broken: None,
            #[cfg(test)]
            breaks: None,
            front_fov: None,
            coming: None,
            save_files: None,
            game_keys: GameKeys::default(),
            hovered: None,
            flying: false,
            rect: egui::Rect::NOTHING,
            error: String::new(),
        })
    }

    fn clear_instances(&mut self) {
        self.batches.forget();
        self.objects.clear();
        self.collider_lines.clear();
        self.cameras.clear();
        self.lights.clear();
        self.sounds.clear();
        self.emitters.clear();
        self.effect_markers.clear();
        self.main_camera = None;
        self.node_surfaces.clear();
        self.worlds.clear();
    }

    fn clear_assets(&mut self) {
        self.clear_instances();
        self.meshes.clear();
        self.video_meshes.clear();
        self.skins.clear();
        self.cloths.clear();
        self.skin_stamp = None;
        self.variants.clear();
        self.content = None;
        self.uploads.clear(&mut self.renderer);
    }

    /// None: the file is gone or broken, which the notice tells; what needs
    /// it does not show.
    fn asset_or_tell(&mut self, root: &Path, path: &str) -> Option<Arc<axiom_assets::Asset>> {
        match self.assets.asset(root, path) {
            Ok(asset) => Some(asset),
            Err(error) => {
                self.notice = format!("{path}: {error}");
                None
            }
        }
    }

    /// Upload the meshes and materials that are new or changed, drop those
    /// no longer shown, then build instances.
    fn refresh(&mut self, session: &ProjectSession) -> Result<()> {
        let project = session.shown_project();
        let scene = project.validated_scene()?;
        self.clear_instances();
        self.skin_stamp = None;
        self.lighting = None;
        self.apply_lighting(project)?;
        self.renderer.set_culling(project.view.culling);
        self.assets.begin();
        self.skin_files.begin();
        self.uploads.begin();
        self.notice.clear();
        let mut skins = std::mem::take(&mut self.skins);
        // Vertices and pictures the game or a video wrote are not the
        // asset's any more.
        for (&id, _) in self.cloths.iter().filter(|(_, cloth)| cloth.2.is_some()) {
            self.uploads.forget(&mut self.renderer, &cloth_slot(id));
        }
        for &id in self.video_meshes.keys() {
            self.uploads.forget(&mut self.renderer, &video_slot(id));
        }
        self.cloths.clear();
        self.video_meshes.clear();
        self.meshes.clear();
        self.variants.clear();
        let root = session.root();
        for (path, settings) in &project.visual.materials {
            let Some(asset) = self.asset_or_tell(root, path) else {
                continue;
            };
            let (mesh, _) = self.uploads.get(
                &mut self.renderer,
                root,
                path,
                &asset,
                Look::Own(Some(*settings)),
            )?;
            self.meshes.insert(path.clone(), mesh);
        }
        for (node, _) in scene.iter() {
            let (Some(path), Some(material)) =
                (node.asset.as_deref(), project.surfaces.for_node(node.id))
            else {
                continue;
            };
            let key = project.surfaces.key(path, node.id).into_owned();
            if self.variants.contains_key(&key) {
                continue;
            }
            let Some(asset) = self.asset_or_tell(root, path) else {
                continue;
            };
            let (mesh, _) = self.uploads.get(
                &mut self.renderer,
                root,
                &key,
                &asset,
                Look::Material(material),
            )?;
            self.variants.insert(key, mesh);
        }
        // An object with a mesh copy of its own wears the material assigned
        // to it, or the mesh's.
        let look = |id: u32, path: &str| match project.surfaces.for_node(id) {
            Some(material) => Look::Material(material),
            None => Look::Own(project.visual.materials.get(path).copied()),
        };
        // Skinned objects get their own deformable copy of the mesh.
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
        // Made once, and only when something has bones.
        let tree = std::cell::OnceCell::new();
        let tree = || tree.get_or_init(|| axiom_game::skinning::BoneTree::new(&nodes));
        for node in &project.scene.nodes {
            let Some(path) = node.asset.as_deref() else {
                continue;
            };
            let Some(asset) = self.asset_or_tell(root, path) else {
                continue;
            };
            if !asset.material.deforms() || project.empty_nodes.contains(&node.id) {
                continue;
            }
            // The same mesh on the same bones stays as it is.
            let kept = skins
                .remove(&node.id)
                .filter(|slot| Arc::ptr_eq(&slot.asset, &asset));
            let kept = kept.and_then(|mut slot| {
                slot.mesh
                    .rebind_in(root, tree(), &asset, &mut self.skin_files)
                    .then_some(slot.mesh)
            });
            let mut mesh = match kept {
                Some(mesh) => mesh,
                None => match axiom_game::skinning::SkinnedMesh::bind_in(
                    root,
                    tree(),
                    node.id,
                    &asset,
                    &mut self.skin_files,
                ) {
                    Ok(Some(mesh)) => mesh,
                    Ok(None) => continue,
                    Err(error) => {
                        self.notice = format!("{}: {error}", node.name);
                        continue;
                    }
                },
            };
            mesh.set_max_influences(project.meshes.skin(node.id).quality.bones());
            let ((handle, tint, bounds), new) = self.uploads.get(
                &mut self.renderer,
                root,
                &format!("#skin/{}", node.id),
                &asset,
                look(node.id, path),
            )?;
            if new {
                mesh.reset();
            }
            self.skins.insert(
                node.id,
                SkinSlot {
                    mesh,
                    asset,
                    handle,
                    tint,
                    bounds,
                },
            );
        }
        let asset_of = |id: u32| {
            project
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .and_then(|node| node.asset.as_deref())
        };
        // Cloth objects get their own copy too (deformed while playing).
        for (&id, cloth) in &project.physics.cloths {
            let Some(path) = asset_of(id) else {
                continue;
            };
            let Some(asset) = self.asset_or_tell(root, path) else {
                continue;
            };
            let ((handle, tint, _), _) = self.uploads.get(
                &mut self.renderer,
                root,
                &cloth_slot(id),
                &asset,
                look(id, path),
            )?;
            if cloth.both_sides {
                let mut settings = self.renderer.material(handle)?;
                settings.sides = axiom_assets::Sides::Both;
                self.renderer.set_material(handle, settings)?;
            }
            self.cloths.insert(id, (handle, tint, None));
        }
        // A Video Player on an object's material: the object's own copy.
        for (&id, video) in &project.effects.video_players {
            if video.render_mode != axiom_game::effects::VideoRenderMode::MaterialOverride
                || project.empty_nodes.contains(&id)
            {
                continue;
            }
            let Some(path) = asset_of(id) else {
                continue;
            };
            let Some(asset) = self.asset_or_tell(root, path) else {
                continue;
            };
            let settings = project.visual.materials.get(path).copied();
            let (mesh, _) = self.uploads.get(
                &mut self.renderer,
                root,
                &video_slot(id),
                &asset,
                Look::Own(settings),
            )?;
            self.video_meshes.insert(id, mesh);
        }
        self.uploads.finish(&mut self.renderer);
        if let Some(lost) = self.uploads.lost.first() {
            self.notice = lost.clone();
        }
        self.skin_files.finish();
        self.assets.finish();
        // New meshes show their video's current frame again.
        self.videos = Default::default();
        self.rebuild(session)
    }

    /// Keep Video Players and UI Documents in step with the project and
    /// show the frame at each player's time (the first one while
    /// stopped). Returns whether a video is playing.
    fn sync_media(&mut self, session: &mut ProjectSession) -> bool {
        let project = session.shown_project();
        let root = session.root().to_path_buf();
        let mut errors = self
            .videos
            .sync(Some(&mut self.renderer), &root, &project.effects);
        errors.extend(self.ui_documents.load(&root, &project.effects));
        for error in errors {
            session.log(LogLevel::Warning, "media", error, None, None);
        }
        if self.videos.is_empty() {
            return false;
        }
        let game = self.preview.as_ref().map(|preview| preview.runtime.game());
        let changed = self.videos.advance(|id| {
            game.and_then(|game| game.video_playback(id))
                .map(|clock| clock.time)
        });
        for id in changed {
            let (Some(&(handle, _, _)), Some(frame)) =
                (self.video_meshes.get(&id), self.videos.frame(id))
            else {
                continue;
            };
            let written = self.renderer.update_base_texture(handle, frame);
            if let Ok(false) = written {
                let Some(path) = session
                    .shown_project()
                    .scene
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
                    .and_then(|node| node.asset.clone())
                else {
                    continue;
                };
                let mut assets = AssetStore::default();
                let replaced = assets
                    .load(&root, Path::new(&path))
                    .and_then(|loaded| assets.get(loaded))
                    .and_then(|asset| {
                        let copy = axiom_assets::Asset {
                            mesh: asset.mesh.clone(),
                            texture: frame.clone().into(),
                            normal_texture: None,
                            maps: Default::default(),
                            material: asset.material.clone(),
                        };
                        self.renderer.replace_asset(handle, &copy)?;
                        match session.shown_project().visual.materials.get(&path) {
                            Some(settings) => self.renderer.set_material(handle, *settings),
                            None => Ok(()),
                        }
                    });
                if let Err(error) = replaced {
                    self.error = error.to_string();
                }
            } else if let Err(error) = written {
                self.error = error.to_string();
            }
        }
        if let Err(error) = self.videos.upload_planes(&mut self.renderer) {
            self.error = error.to_string();
        }
        game.is_some()
    }

    /// Rebuild instances, pick bounds, colliders and cameras from the
    /// project with the uploaded assets. Transform edits (gizmo drags) take
    /// only this path; it fails when an asset is missing.
    fn rebuild(&mut self, session: &ProjectSession) -> Result<()> {
        let project = session.shown_project();
        let scene = project.validated_scene()?;
        self.clear_instances();
        self.game_camera = project.game_camera().ok();
        self.main_camera_node = project.cameras.main;
        self.background = project.background();
        self.front_fov = project
            .cameras
            .main
            .and_then(|id| project.cameras.components.get(&id)?.front_fov_degrees);
        // An Animator previewed in Edit mode moves its bones.
        let animated = self
            .edit_animation
            .as_ref()
            .map(|edit| animated_worlds(&scene, |id| edit.animators.local(id)))
            .or_else(|| {
                let pose = session.animation_pose()?;
                Some(animated_worlds(&scene, |id| pose.get(&id).copied()))
            })
            .unwrap_or_default();
        let mut inactive = project.inactive_objects();
        // What clips on show make of objects besides their places.
        let values = match &self.edit_animation {
            Some(edit) => {
                let values = edit.animators.clip_values().into_iter();
                values
                    .filter_map(|own| Some(((own.holder.ok()?, own.value), own.to)))
                    .collect()
            }
            None => session.animation_values(),
        };
        let shown = |id: u32, value: ClipValue| values.get(&(id, value)).copied();
        if values.keys().any(|(_, value)| *value == ClipValue::Active) {
            let off = |id: u32| match shown(id, ClipValue::Active) {
                Some(on) => on[0] < 0.5,
                None => project.inactive.contains(&id),
            };
            let parents: BTreeMap<u32, Option<u32>> = scene
                .iter()
                .map(|(node, _)| (node.id, node.parent))
                .collect();
            let up = |id: &u32| parents.get(id).copied().flatten();
            let ids = parents.keys().copied();
            inactive = ids
                .filter(|id| std::iter::successors(Some(*id), up).any(off))
                .collect();
        }
        // Constraints move their objects (and children) in Edit mode too.
        let constrained = constrained_worlds(project, &scene, &animated);
        // Objects drawn over the world, with those under them.
        let mut fronts: std::collections::BTreeSet<u32> = project.meshes.fronts().collect();
        let mut known = 0;
        while fronts.len() != known {
            known = fronts.len();
            for node in &project.scene.nodes {
                if node.parent.is_some_and(|up| fronts.contains(&up)) {
                    fronts.insert(node.id);
                }
            }
        }
        for (node, authored) in scene.iter() {
            let world = constrained
                .get(&node.id)
                .or_else(|| animated.get(&node.id))
                .copied()
                .unwrap_or(*authored);
            let matrix = &world;
            self.worlds.insert(node.id, *matrix);
            // Out of the game (switched off, prefabs scripts may create):
            // the running game brings them in when they enter it.
            let inactive = inactive.contains(&node.id);
            // Further components are picked with their object.
            let own = !project.extras.contains_key(&node.id);
            if let (Some(path), Some(_)) =
                (node.asset.as_deref(), project.surfaces.for_node(node.id))
            {
                let key = project.surfaces.key(path, node.id);
                // Without one its mesh is gone.
                if let Some(variant) = self.variants.get(key.as_ref()) {
                    self.node_surfaces.insert(node.id, *variant);
                }
            }
            if inactive {
                continue;
            }
            let empty = project.empty_nodes.contains(&node.id);
            let collider = project.collider(node.id);
            if let Some(spec) = collider {
                let center = matrix.w_axis.truncate();
                let turn = matrix.to_scale_rotation_translation().1;
                let lines = wireframe(spec, center, turn);
                self.collider_lines
                    .push((node.id, lines, spec.physics.trigger));
            }
            let sound = project.audio.components.get(&node.id);
            if let Some(source) = sound {
                let range = source.spatial.then_some(source.range);
                self.sounds.push((node.id, *matrix, range));
            }
            let emitter = project.particles.components.contains_key(&node.id);
            if emitter {
                self.emitters.push((node.id, *matrix));
            }
            let effect = project.effects.kinds(node.id).first().copied();
            if let Some(kind) = effect {
                self.effect_markers
                    .push((node.id, *matrix, effect_icon(kind)));
            }
            let light = project.lights.components.get(&node.id);
            if let Some(light) = light {
                let mut light = *light;
                if let Some(value) = shown(node.id, ClipValue::Light) {
                    light.intensity = value[0].clamp(0.0, 128.0);
                }
                self.lights.push((node.id, *matrix, light));
            }
            let camera = project.cameras.components.contains_key(&node.id);
            if camera {
                let camera = project.cameras.resolve(&scene, node.id)?;
                if project.cameras.main == Some(node.id) {
                    self.main_camera = Some(camera);
                }
                self.cameras.push((node.id, camera));
            }
            if empty {
                // Without a mesh it is picked by its collider or its icon.
                let small = *matrix * Mat4::from_scale(Vec3::splat(0.6));
                let shape = match collider {
                    Some(spec) => {
                        let turn = matrix.to_scale_rotation_translation().1;
                        let center = Vec3::from_array(spec.collider.center);
                        Some(Mat4::from_scale_rotation_translation(
                            Vec3::from_array(spec.half_extents) * 2.0,
                            turn,
                            matrix.w_axis.truncate() + turn * center,
                        ))
                    }
                    None if camera => Some(*matrix),
                    None if light.is_some() || sound.is_some() || emitter || effect.is_some() => {
                        Some(small)
                    }
                    None => None,
                };
                if let Some(shape) = shape.filter(|_| own) {
                    self.objects.push((node.id, shape, Bounds::CUBE));
                }
                continue;
            }
            let (handle, color, bounds) = if let Some(slot) = self.skins.get(&node.id) {
                (slot.handle, slot.tint, slot.bounds)
            } else if let Some(video) = self.video_meshes.get(&node.id) {
                *video
            } else if let Some(variant) = self.node_surfaces.get(&node.id) {
                *variant
            } else {
                match node.asset.as_deref() {
                    Some(path) => match self.meshes.get(path) {
                        Some(mesh) => *mesh,
                        // Its file is gone: a box to take hold of.
                        None => {
                            self.objects.push((node.id, *matrix, Bounds::CUBE));
                            continue;
                        }
                    },
                    None => (0, [0.76, 0.79, 0.84, 1.0], Bounds::CUBE),
                }
            };
            self.objects.push((node.id, *matrix, bounds));
            // Mesh Renderer / Skinned Mesh Renderer: drawn and shadows.
            let draw = if node.asset.is_some() {
                project
                    .meshes
                    .draw(node.id, self.skins.contains_key(&node.id))
            } else {
                Some(axiom_game::meshes::RendererDraw::DEFAULT)
            };
            let Some(draw) = draw else {
                continue;
            };
            let mut color = color;
            color[3] =
                axiom_render::scene3d::shadow_alpha(draw.cast, draw.receive, draw.shadows_only);
            if let Some(value) = shown(node.id, ClipValue::Color) {
                (0..3).for_each(|i| color[i] *= value[i].max(0.0));
                color[3] = axiom_render::scene3d::faded(color[3], value[3]);
            }
            let glow = shown(node.id, ClipValue::Emission);
            let glow = glow.map(|[r, g, b, _]| [r, g, b].map(|part| part.max(0.0)));
            if fronts.contains(&node.id) {
                color[3] += axiom_render::scene3d::IN_FRONT;
            }
            let model = matrix.to_cols_array_2d();
            self.batches.push(
                handle,
                node.id,
                Instance3d {
                    model,
                    color,
                    values: [0.0; 4],
                    glow: Instance3d::glowing(glow),
                },
            );
        }
        let worlds = &self.worlds;
        let mut character = axiom_game::skinning::Character::default();
        for slot in self.skins.values_mut() {
            let world = |id: u32| worlds.get(&id).copied();
            let node = slot.mesh.node;
            let own = project.meshes.shapes.get(&node);
            let mut set = own.cloned().unwrap_or_default();
            set.extend(values.iter().filter_map(|((id, value), to)| match value {
                ClipValue::Shape(name) if *id == node => Some((name.clone(), to[0])),
                _ => None,
            }));
            slot.mesh.set_shapes(Some(&set));
            slot.mesh
                .show_of(&mut character, &mut self.renderer, slot.handle, world)?;
        }
        self.skin_stamp = None;
        Ok(())
    }

    fn begin_preview(
        &mut self,
        session: &ProjectSession,
        started: Option<GameRuntime>,
    ) -> Result<()> {
        // Start from the current snapshot, not the last saved file.
        #[cfg(test)]
        assert!(self.breaks != Some("start"), "broken at the start");
        let project = session.shown_project();
        let settings = session.project_settings()?;
        let input = settings.compile_input()?;
        let mut runtime = match started {
            Some(runtime) => runtime,
            None => project.start_project_game(session.root(), &input)?,
        };
        settings.apply(&mut runtime, false);
        runtime.set_script_errors_stop(false);
        runtime.set_real_time(true);
        runtime.set_smooth(true);
        let camera = project.game_camera()?;
        let camera_node = project
            .cameras
            .main
            .filter(|id| project.cameras.components.contains_key(id));
        // With those of prefabs scripts may create.
        self.particles.sync(&project.particles.components)?;
        self.particles.restart();
        self.effects.restart();
        let placed = project
            .scene
            .nodes
            .iter()
            .map(|node| (node.id, node.transform))
            .collect();
        runtime.set_random_seed(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |time| time.as_nanos() as u64),
        );
        // Those of the scene before are written first.
        self.save_files = None;
        self.save_files = session.saves_file().map(|path| {
            let (files, saved) = axiom_game::saves::SaveFiles::open(path);
            runtime.set_saved(saved);
            files
        });
        if let Some(path) = session.saves_file() {
            self.app_choices = axiom_game::app::AppChoices::load(&path);
            runtime.set_app_choices(self.app_choices.clone());
        }
        self.live_lighting = None;
        let lights = runtime.game().live_lights(&project.scene_lights());
        self.suns = axiom_game::lights::SunWatch::after(&lights);
        self.library = std::sync::Arc::new(project.surfaces.clone());
        self.preview = Some(Preview {
            runtime,
            clips: 0,
            controllers: 0,
            placed,
            placed_revision: session.revision(),
            last: Instant::now(),
            camera,
            camera_node,
            gamepads: match axiom_game::desktop::GamepadDevices::new(&input.slots) {
                Ok(pads) => pads,
                Err(error) => {
                    if input.uses_gamepads() {
                        self.notice = format!("Геймпады недоступны: {error}");
                    }
                    None
                }
            },
            slots: input.slots,
        });
        Ok(())
    }

    fn stop_preview(&mut self, session: &ProjectSession) {
        self.lamps_told = false;
        self.suns = Default::default();
        self.preview = None;
        self.coming = None;
        self.save_files = None;
        self.renderer.set_time(0.0);
        self.renderer.set_game_values([0.0; 16]);
        self.renderer
            .set_texture_quality(axiom_render::gpu3d::TEXTURE_QUALITY);
        self.renderer.set_reflections(None);
        self.particles.set_hidden(Default::default());
        self.effects.set_hidden(Default::default());
        self.batches.clear();
        if let Err(error) = self.runtime_meshes.unload(&mut self.renderer) {
            self.notice = error.to_string();
        }
        // The scene's own lights and background again.
        self.lighting = None;
        self.live_lighting = None;
        self.live_worlds.clear();
        self.particles.restart();
        self.effects.restart();
        self.paused = false;
        self.step = false;
        // Restore authored render batches, not simulated transforms.
        self.revision = None;
        self.sync(session);
    }

    /// The game broke down with a panic: it ends, the editor does not.
    fn end_broken(&mut self, session: &mut ProjectSession, error: &Error) -> Error {
        self.broken = None;
        let text = format!("Внутренняя ошибка остановила игру: {error}");
        session.log(LogLevel::Error, "play", text.clone(), None, None);
        self.error = text.clone();
        // What the game wrote before; it may be too broken to tell.
        if let Err(more) = crate::guard::guarded(|| self.stop_play(session)) {
            let text = format!("Внутренняя ошибка остановила игру: {more}");
            session.log(LogLevel::Error, "play", text, None, None);
            // Taken apart it could break down again.
            std::mem::forget(self.preview.take());
            if let Err(error) = crate::guard::guarded(|| {
                self.stop_preview(session);
                session.end_play()
            }) {
                session.log(LogLevel::Error, "play", error.to_string(), None, None);
            }
        }
        self.revision = None;
        self.content = None;
        Error(text)
    }

    /// Stop the game, revert edits made while playing and report it.
    fn stop_play(&mut self, session: &mut ProjectSession) {
        self.drain_logs(session);
        session.audio_mut().stop();
        session.report_audio();
        self.stop_preview(session);
        match session.end_play() {
            Ok(true) => session.log(
                LogLevel::Info,
                "play",
                "Игра остановлена. Изменения, сделанные во время игры, отменены (Ctrl+Z вернёт их).",
                None,
                None,
            ),
            Ok(false) => session.log(LogLevel::Info, "play", "Игра остановлена", None, None),
            Err(error) => session.log(
                LogLevel::Error,
                "play",
                format!("Не удалось вернуть сцену: {error}"),
                None,
                None,
            ),
        }
        self.sync(session);
    }

    /// Script print/debug output into the console.
    fn drain_logs(&mut self, session: &mut ProjectSession) {
        let Some(preview) = &self.preview else {
            return;
        };
        for line in preview.runtime.game().drain_script_logs() {
            use axiom_game::behaviors::LogKind;
            session.log(
                match line.kind {
                    LogKind::Info => LogLevel::Info,
                    LogKind::Warning => LogLevel::Warning,
                    LogKind::Error | LogKind::Fault => LogLevel::Error,
                },
                "script",
                match line.kind {
                    LogKind::Fault => {
                        format!(
                            "{} — {}",
                            line.text,
                            t("скрипт выключен до перезапуска игры")
                        )
                    }
                    _ => line.text,
                },
                Some(line.path).filter(|path| !path.is_empty()),
                line.line,
            );
        }
    }

    /// What scripts asked of the editor: keep saved values, end the game
    /// or go on to another scene. True when this game is over.
    fn serve_scripts(&mut self, session: &mut ProjectSession) -> Result<bool> {
        use axiom_game::HostRequest;
        let Some(preview) = &self.preview else {
            return Ok(true);
        };
        let game = preview.runtime.game();
        if let Some(files) = &self.save_files {
            files.store(game.take_save_changes());
            game.settle_saves(files.take_written());
            for error in files.take_errors() {
                let text = format!("Сохранение не записано: {error}");
                session.log(LogLevel::Warning, "play", text, None, None);
            }
        }
        // The window is the editor's: only shadows are done here, the rest
        // is kept as the game would keep it.
        if *game.app_choices() != self.app_choices {
            self.app_choices = game.app_choices().clone();
            if let Some(path) = session.saves_file() {
                let path = axiom_game::app::AppChoices::file(&path);
                if let Err(error) = axiom_game::save_file(&path, &self.app_choices) {
                    session.log(
                        LogLevel::Warning,
                        "play",
                        format!("Сохранение не записано: {error}"),
                        None,
                        None,
                    );
                }
            }
        }
        let requests = game.drain_host_requests();
        for request in requests {
            match request {
                HostRequest::Quit => {
                    session.log(
                        LogLevel::Info,
                        "play",
                        "Скрипт завершил игру (ctx.quit)",
                        None,
                        None,
                    );
                    self.stop_play(session);
                    return Ok(true);
                }
                // This one goes on while the other is read and started.
                HostRequest::LoadScene(name) => match Coming::load(session, &name) {
                    Ok(coming) => self.coming = Some(coming),
                    Err(error) => self.scene_not_loaded(session, &name, &error),
                },
            }
        }
        self.follow_scene(session)
    }

    fn scene_not_loaded(&self, session: &mut ProjectSession, name: &str, error: &Error) {
        if let Some(preview) = &self.preview {
            preview.runtime.game().scene_not_loaded();
        }
        let text = format!("load_scene {name}: {error}");
        session.log(LogLevel::Error, "play", text, None, None);
    }

    /// Go on to the scene the game asked for, once it is ready. True when
    /// the game before it is over.
    fn follow_scene(&mut self, session: &mut ProjectSession) -> Result<bool> {
        use std::sync::mpsc::TryRecvError;
        let Some(coming) = &self.coming else {
            return Ok(false);
        };
        let ready = match coming.ready.try_recv() {
            Ok(ready) => ready,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => Err(Error("the scene could not be read".into())),
        };
        let name = self
            .coming
            .take()
            .map_or(String::new(), |coming| coming.name);
        let runtime = match ready.and_then(|(project, playable, runtime)| {
            session.play_loaded(project, playable)?;
            Ok(runtime)
        }) {
            Ok(runtime) => runtime,
            Err(error) => {
                self.scene_not_loaded(session, &name, &error);
                return Ok(false);
            }
        };
        let memory = self
            .preview
            .as_ref()
            .map(|preview| preview.runtime.game().script_memory());
        session.audio_mut().stop();
        self.preview = None;
        self.sync(session);
        self.begin_preview(session, Some(runtime))?;
        if let (Some(preview), Some(memory)) = (&mut self.preview, memory) {
            preview.runtime.restore_script_memory(memory);
        }
        session.start_audio();
        Ok(true)
    }

    /// Put the caret of an Input Field where the pointer is.
    fn place_caret(&mut self) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let Some(request) = preview.runtime.take_caret_request() else {
            return;
        };
        let game = preview.runtime.game();
        let Some(components) = game.ui_components() else {
            return;
        };
        let world = |id: u32| game.node_world(id);
        let scene = axiom_game::ui_canvas::CanvasScene {
            components,
            layout: game.ui_layout(),
            widgets: game.widgets(),
            world: &world,
            stamp: None,
            touched: &|_| None,
        };
        if let Some(at) = self.canvas.caret_at(&scene, &request) {
            preview.runtime.place_caret(at, request.select);
        }
    }

    /// Show objects that joined the running game, forget those that left.
    fn grow_preview(&mut self, session: &mut ProjectSession) -> Result<()> {
        use axiom_game::growth::Growth;
        let news = match &self.preview {
            Some(preview) => preview.runtime.game().drain_growth(),
            None => return Ok(()),
        };
        if news.is_empty() {
            return Ok(());
        }
        let mut bodies = std::collections::BTreeSet::new();
        for change in news {
            match change {
                Growth::Body(node) => {
                    bodies.insert(node);
                }
                Growth::Joined(content, _) => {
                    let Ok(project) = content.downcast::<axiom_project::Project>() else {
                        continue;
                    };
                    let (paths, sources) = project.scene_sounds();
                    let root = session.root().to_path_buf();
                    session.audio_mut().grow(root, paths, sources);
                    session.join_play(project);
                }
                Growth::Changed {
                    node,
                    content,
                    sound,
                    ..
                } => {
                    let Ok(project) = content.downcast::<axiom_project::Project>() else {
                        continue;
                    };
                    if sound {
                        let (paths, sources) = project.scene_sounds();
                        let root = session.root().to_path_buf();
                        session
                            .audio_mut()
                            .part_with(&std::collections::BTreeSet::from([node]));
                        session.audio_mut().grow(root, paths, sources);
                    }
                    session.join_play(project);
                }
                Growth::Left(gone) => {
                    session.audio_mut().part_with(&gone);
                    session.leave_play(&gone);
                }
            }
        }
        let preview = self.preview.as_ref().filter(|_| !bodies.is_empty());
        let content = preview.and_then(|preview| preview.runtime.game().content_of(&bodies));
        if let Some(Ok(project)) = content.map(|own| own.downcast::<axiom_project::Project>()) {
            session.join_play(project);
        }
        self.library = Arc::new(session.shown_project().surfaces.clone());
        self.particles
            .sync(&session.shown_project().particles.components)?;
        self.effects_of = None;
        self.edit_effects(session);
        self.refresh(session)
    }

    fn advance_preview(&mut self, session: &mut ProjectSession) -> Result<()> {
        let preview = self
            .preview
            .as_mut()
            .ok_or_else(|| Error("preview not active".into()))?;
        let now = Instant::now();
        let mut dt = now.duration_since(preview.last).as_secs_f64();
        preview.last = now;
        if self.paused {
            dt = if std::mem::take(&mut self.step) {
                1.0 / 60.0
            } else {
                0.0
            };
        }
        let (version, clips) = session.clip_changes();
        if preview.clips != version {
            preview.clips = version;
            for (path, clip) in clips {
                preview.runtime.replace_clip(path, clip);
            }
        }
        let (version, graphs) = session.controller_changes();
        if preview.controllers != version {
            preview.controllers = version;
            for (path, graph) in graphs {
                preview.runtime.replace_controller(path, graph);
            }
        }
        if let Some(root) = session.watched_animator() {
            for (name, value) in session.take_parameter_orders() {
                preview.runtime.set_animation_parameter(root, &name, value);
            }
            let view = preview.runtime.game().machine_view(root);
            session.set_machine_view(view);
        }
        // Transforms edited while playing move the running objects.
        if preview.placed_revision != session.revision() {
            preview.placed_revision = session.revision();
            for node in &session.project().scene.nodes {
                let Some(placed) = preview.placed.get_mut(&node.id) else {
                    // Objects added while playing are not in the game.
                    continue;
                };
                if *placed == node.transform {
                    continue;
                }
                *placed = node.transform;
                if let Ok(local) = node.transform.matrix() {
                    if let Err(error) = preview.runtime.place_node(node.id, local) {
                        self.notice = format!("{}: {error}", node.name);
                    }
                }
            }
        }
        // The Game tab reports the pointer while it is drawn; otherwise the
        // pointer is away.
        let pointer = std::mem::take(&mut self.game_pointer);
        preview.runtime.set_pointer(pointer);
        let size = pointer.size.map(|side| side as u32);
        preview.runtime.set_window(size, false);
        if let Some(gamepads) = &mut preview.gamepads {
            gamepads.poll(&mut preview.runtime, true)?;
        }
        // Held keys are reported by the focused Game tab every frame.
        let mut controls = std::mem::take(&mut self.controls);
        controls.resize(preview.slots.len(), false);
        let controls: Vec<_> = controls
            .into_iter()
            .enumerate()
            .map(|(slot, down)| axiom_game::runtime::ControlValue {
                control: slot as u16,
                value: f32::from(u8::from(down)),
            })
            .collect();
        preview.runtime.set_controls(&controls)?;
        if dt > 0.0 {
            let tick = preview.runtime.game().world().tick();
            let started = Instant::now();
            preview.runtime.advance(dt)?;
            #[cfg(test)]
            assert!(self.breaks != Some("tick"), "broken in a tick");
            self.last_game = (
                started.elapsed().as_secs_f32() * 1000.0,
                preview.runtime.game().world().tick().saturating_sub(tick) as u32,
            );
            self.frame_times.push_back(dt as f32);
            if self.frame_times.len() > 60 {
                self.frame_times.pop_front();
            }
        }
        self.drain_logs(session);
        if self.serve_scripts(session)? {
            return Ok(());
        }
        self.grow_preview(session)?;
        self.place_caret();
        for error in self
            .canvas
            .take_errors()
            .into_iter()
            .chain(self.texts.take_errors())
        {
            session.log(LogLevel::Warning, "play", error, None, None);
        }
        let Some(preview) = &mut self.preview else {
            return Ok(());
        };
        session.set_live_transforms(live_transforms(session, preview.runtime.game()));
        self.live_worlds = game_worlds(session, preview.runtime.game());
        self.batches.clear();
        // The game camera follows its node (and the node's parents).
        let before = preview.camera;
        if let Some(node) = preview.camera_node {
            preview
                .runtime
                .game()
                .follow_camera(node, &mut preview.camera);
            if let Some(look) = preview
                .runtime
                .game()
                .look(node)
                .and_then(|look| look.camera)
            {
                look.give(&mut preview.camera);
                self.background = look.background;
                self.front_fov = look.front_fov;
            }
        }
        if preview.camera.view_projection(1.0).is_err() {
            preview.camera = before;
        }
        // Sound follows the game camera (the listener).
        let listener =
            axiom_game::audio::camera_listener(preview.camera.eye, preview.camera.target);
        session
            .audio_mut()
            .update(preview.runtime.game(), listener, self.paused);
        session.report_audio();
        let preview = &*preview;
        // Particles follow game time and restart with the game.
        let game = preview.runtime.game();
        self.particles.follow_epoch(game.reset_epoch());
        self.particles.follow_shift(game.world_shift());
        self.particles.follow_objects(|id| game.incarnation(id));
        for request in game.drain_particle_requests() {
            self.particles.apply(request);
        }
        if !self.particles.is_empty() {
            let places = game.places();
            let time = (game.world().tick() as f64 * axiom_game::FIXED_DT) as f32;
            self.particles
                .set_forces(self.effects.external_forces(|id| places.world(id), time));
            self.particles
                .update(dt as f32, |id| places.world(id), |_| true);
        }
        // Trails and Visual Effects follow game time; every one runs.
        self.effects.follow_epoch(game.reset_epoch());
        self.effects.follow_shift(game.world_shift());
        self.effects.follow_objects(|id| game.incarnation(id));
        self.renderer
            .set_texture_quality(self.app_choices.textures());
        let samples = self.app_choices.antialiasing;
        let own = session.shown_project().visual.samples();
        self.renderer.set_samples(samples.unwrap_or(own));
        let chosen = self.app_choices.reflections;
        self.renderer
            .set_reflections(chosen.map(axiom_render::environment::Reflections::level));
        // Lights shine from where their objects are now.
        let lights = session.shown_project().scene_lights();
        if !lights.is_empty() {
            let live = game.live_lights(&lights);
            if let Some(told) = self.suns.look(&live) {
                session.log(LogLevel::Warning, "play", told, None, None);
            }
            let lit = axiom_game::lights::view_light_rig(
                &live,
                Vec3::from_array(preview.camera.eye),
                // As wide as game windows usually are.
                preview.camera.view_projection(16.0 / 9.0).ok(),
            );
            let lit = (lit.0, self.app_choices.shadows(lit.1));
            if self.live_lighting.as_ref() != Some(&lit) {
                self.renderer.set_lighting(lit.0.directional)?;
                self.renderer.set_suns(&lit.0.more)?;
                self.renderer.set_local_lights(&lit.0.local)?;
                self.renderer.set_shadows(lit.1)?;
                self.live_lighting = Some(lit);
            }
        }
        let dark = self.renderer.lamps_without_shadows();
        if dark > 0 && !std::mem::replace(&mut self.lamps_told, true) {
            let text = axiom_render::lamp_shadows::told(dark);
            session.log(LogLevel::Warning, "play", text, None, None);
        }
        self.renderer.set_time(game.shown_time() as f32);
        self.renderer.set_game_values(game.game_values());
        self.renderer.set_fog(game.fog())?;
        let hidden = game.hidden_nodes();
        self.particles.set_hidden(hidden.clone());
        self.effects.set_hidden(hidden);
        self.effect_worlds.clear();
        if !self.effects.is_empty() {
            self.effect_worlds
                .extend(game.node_worlds(self.effects.components().objects()));
            let worlds = &self.effect_worlds;
            self.effects
                .update(dt as f32, |id| worlds.get(&id).copied(), |_| true);
            self.effects
                .visual_effect_steps(|id| worlds.get(&id).copied(), &mut self.effect_steps);
            self.renderer
                .step_visual_effects(axiom_game::effects::frame_step(dt), &self.effect_steps)?;
        }
        let library = self.library.clone();
        // Materials scripts gave to objects are edited like others.
        if self.materials_looked.elapsed() > Duration::from_millis(300) {
            self.materials_looked = Instant::now();
            self.runtime_meshes.follow_files(session.root(), &library);
        }
        let ready = self.runtime_meshes.prepare(
            &mut self.renderer,
            session.root(),
            &library,
            preview.runtime.game().wanted_materials(),
        );
        for error in self.runtime_meshes.finish(&mut self.renderer)? {
            session.log(LogLevel::Warning, "play", error, None, None);
        }
        // Picking in the Scene view follows the simulated objects.
        let mut moved = BTreeMap::new();
        for object in preview.runtime.game().render_objects() {
            if object.node != 0 {
                moved.insert(object.node, object.matrix);
            }
            let empty = session.shown_project().empty_nodes.contains(&object.node);
            if empty && object.mesh.is_none() && object.model.is_none() {
                continue;
            }
            let (mut handle, mut tint) = if let Some(slot) = self.skins.get(&object.node) {
                (slot.handle, slot.tint)
            } else if let Some(&(handle, tint, _)) = self.cloths.get(&object.node) {
                (handle, tint)
            } else if let Some(&(handle, tint, _)) = self.video_meshes.get(&object.node) {
                (handle, tint)
            } else if let Some(&(handle, tint, _)) = self.node_surfaces.get(&object.node) {
                (handle, tint)
            } else {
                match object.asset {
                    Some(path) => self
                        .meshes
                        .get(path)
                        .map(|&(handle, tint, _)| (handle, tint))
                        .ok_or_else(|| Error("missing preview asset".into()))?,
                    None => (0, [1.0; 4]),
                }
            };
            let draw = if object.asset.is_some() && object.node != 0 {
                session
                    .shown_project()
                    .meshes
                    .draw(object.node, self.skins.contains_key(&object.node))
            } else {
                Some(axiom_game::meshes::RendererDraw::DEFAULT)
            };
            let Some(draw) = draw else {
                continue;
            };
            let alpha =
                axiom_render::scene3d::shadow_alpha(draw.cast, draw.receive, draw.shadows_only);
            let model = object.matrix.to_cols_array_2d();
            if object.model.is_some() || object.material.is_some() {
                let wearer = axiom_game::mesh_painter::Wearer {
                    node: object.node,
                    model: object.model,
                    material: object.material,
                    bones: session
                        .shown_project()
                        .meshes
                        .skin(object.node)
                        .quality
                        .bones(),
                    game: preview.runtime.game(),
                };
                (handle, tint) = self.runtime_meshes.worn(
                    &mut self.renderer,
                    session.root(),
                    &self.library,
                    &wearer,
                    (handle, tint),
                )?;
            }
            let own = [(handle, tint)];
            let looks = match object.mesh {
                Some(mesh) => self.runtime_meshes.draw(
                    &mut self.renderer,
                    session.root(),
                    &self.library,
                    mesh,
                    own[0],
                )?,
                None => &own,
            };
            for &(handle, tint) in looks {
                let mut color: [f32; 4] = std::array::from_fn(|i| object.tint[i] * tint[i]);
                color[3] = axiom_render::scene3d::faded(alpha, object.opacity);
                if object.front {
                    color[3] += axiom_render::scene3d::IN_FRONT;
                }
                let values = object.values;
                let instance = Instance3d {
                    model,
                    color,
                    values,
                    glow: Instance3d::glowing(object.glow),
                };
                self.batches.push(handle, object.node, instance);
            }
        }
        // Cloth meshes take the simulated vertices when they change.
        for (&id, (handle, _, drawn)) in &mut self.cloths {
            if let Some((vertices, stamp)) = game.cloth_vertices(id) {
                if *drawn != Some(stamp) {
                    let vertices: Vec<axiom_assets::Vertex> = vertices
                        .iter()
                        .map(|v| axiom_assets::Vertex {
                            position: v.position,
                            normal: v.normal,
                            uv: v.uv,
                        })
                        .collect();
                    self.renderer.update_mesh_vertices(*handle, &vertices)?;
                    *drawn = Some(stamp);
                }
            }
        }
        // Skinned meshes follow their bones: once a tick, or as they are
        // seen between two ticks where the graphics card does it.
        let stamp = (game.reset_epoch(), game.world().tick());
        if self.renderer.can_skin() || self.skin_stamp != Some(stamp) {
            let mut character = axiom_game::skinning::Character::default();
            for slot in self.skins.values_mut() {
                let world = |id: u32| game.node_world(id);
                slot.mesh.set_shapes(game.shapes(slot.mesh.node));
                slot.mesh
                    .show_of(&mut character, &mut self.renderer, slot.handle, world)?;
            }
            self.skin_stamp = Some(stamp);
        }
        for (id, matrix, _) in &mut self.objects {
            if let Some(world) = moved.get(id) {
                *matrix = *world;
            }
        }
        if let Some(preview) = &mut self.preview {
            preview.runtime.set_ready_materials(ready);
        }
        Ok(())
    }

    /// Push lighting and post settings to the renderer when they changed.
    fn apply_lighting(&mut self, project: &axiom_project::Project) -> Result<()> {
        // Light objects when the scene has any, else the legacy rig.
        let settings = (project.lighting_settings(), project.resolved_lights()?);
        if self.lighting.as_ref() == Some(&settings) {
            return Ok(());
        }
        let visual = &project.visual;
        let lights = &settings.1;
        self.renderer.set_lighting(lights.rig.directional)?;
        self.renderer.set_suns(&lights.rig.more)?;
        self.renderer.set_local_lights(if lights.local_enabled {
            &lights.rig.local
        } else {
            &[]
        })?;
        self.renderer.set_post_settings(visual.post)?;
        self.base_post = visual.post;
        self.renderer.set_environment(visual.environment)?;
        self.renderer.set_fog(visual.fog)?;
        self.renderer.set_samples(visual.samples());
        self.renderer.set_normal_mapping(visual.normal_mapping);
        self.renderer.set_shadows(lights.shadows)?;
        self.lighting = Some(settings);
        self.live_lighting = None;
        Ok(())
    }

    fn sync(&mut self, session: &ProjectSession) {
        if self.revision == Some(session.revision()) {
            return;
        }
        // A running game keeps its own copy of the scene; edits apply after
        // Stop (and are reverted then, like Unity).
        self.revision = Some(session.revision());
        let content = (session.document_generation(), session.content_revision());
        let result = if self.content == Some(content) {
            self.apply_lighting(session.shown_project())
                .and_then(|()| self.rebuild(session))
                .or_else(|_| self.refresh(session))
        } else {
            self.refresh(session)
        };
        match result {
            Ok(()) => {
                self.content = Some(content);
                self.error.clear();
            }
            Err(error) => {
                self.clear_assets();
                self.error = error.to_string();
            }
        }
    }
}

impl Viewport {
    /// The baked floors' outline (blue), Off Mesh Links (green arcs) and,
    /// in Edit mode, agents' footprints, like Unity's navigation gizmos.
    fn draw_navigation(
        &mut self,
        painter: &egui::Painter,
        view: &gizmo::View,
        session: &ProjectSession,
        playing: bool,
    ) {
        let project = session.project();
        if project.navigation.is_empty() {
            self.nav_edges = None;
            return;
        }
        let mesh = session.nav_mesh();
        let known = self.nav_edges.take();
        self.nav_edges = mesh.map(|mesh| match known {
            Some((of, edges)) if Arc::ptr_eq(&of, &mesh) => (of, edges),
            _ => {
                let edges = mesh.edges(30_000);
                (mesh, edges)
            }
        });
        let selection = session.selection_parts();
        let floor = egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(80, 150, 255));
        if let Some((_, edges)) = &self.nav_edges {
            for [a, b] in edges {
                let lift = Vec3::Y * 0.03;
                if let (Some(a), Some(b)) = (view.screen(*a + lift), view.screen(*b + lift)) {
                    painter.line_segment([a, b], floor);
                }
            }
        }
        let position = |id: Option<u32>| {
            id.and_then(|id| self.worlds.get(&id))
                .map(|matrix| matrix.w_axis.truncate())
        };
        for (id, link) in &project.navigation.links {
            let (Some(start), Some(end)) = (position(link.start), position(link.end)) else {
                continue;
            };
            let selected = selection.contains(id);
            let color = if link.activated {
                egui::Color32::from_rgb(110, 230, 140)
            } else {
                egui::Color32::from_gray(140)
            };
            let stroke = egui::Stroke::new(if selected { 2.2_f32 } else { 1.4 }, color);
            let bump = start.distance(end) * 0.25 + 0.3;
            let points: Vec<egui::Pos2> = (0..=16)
                .filter_map(|step| {
                    let t = step as f32 / 16.0;
                    view.screen(start.lerp(end, t) + Vec3::Y * (4.0 * t * (1.0 - t) * bump))
                })
                .collect();
            if points.len() == 17 {
                painter.add(egui::Shape::line(points, stroke));
            }
            for end in [start, end] {
                if let Some(at) = view.screen(end) {
                    painter.circle_stroke(at, 4.0, stroke);
                }
            }
        }
        if playing {
            return;
        }
        for (id, agent) in &project.navigation.agents {
            let Some(center) = position(Some(*id)) else {
                continue;
            };
            let feet = center - Vec3::Y * agent.base_offset;
            let selected = selection.contains(id);
            let stroke = egui::Stroke::new(
                if selected { 1.8_f32 } else { 1.0 },
                egui::Color32::from_rgb(120, 180, 255).gamma_multiply(if selected {
                    1.0
                } else {
                    0.6
                }),
            );
            for height in [0.0, agent.height] {
                let ring: Vec<egui::Pos2> = (0..=24)
                    .filter_map(|step| {
                        let angle = step as f32 / 24.0 * std::f32::consts::TAU;
                        view.screen(
                            feet + Vec3::new(
                                angle.cos() * agent.radius,
                                height,
                                angle.sin() * agent.radius,
                            ),
                        )
                    })
                    .collect();
                if ring.len() == 25 {
                    painter.add(egui::Shape::line(ring, stroke));
                }
            }
        }
    }

    /// Gizmos of the selected miscellaneous components: constraint links,
    /// Grid cells, Sprite Mask outlines, Force Field and Volume shapes and
    /// Wind Zone directions.
    fn draw_misc_gizmos(
        &self,
        painter: &egui::Painter,
        view: &gizmo::View,
        session: &ProjectSession,
    ) {
        let project = session.project();
        let line = |a: Vec3, b: Vec3, stroke: egui::Stroke| {
            if let (Some(a), Some(b)) = (view.screen(a), view.screen(b)) {
                painter.line_segment([a, b], stroke);
            }
        };
        let ring = |world: Mat4, radius: f32, axis: usize, stroke: egui::Stroke| {
            let points: Vec<Vec3> = (0..=32)
                .map(|step| {
                    let angle = step as f32 / 32.0 * std::f32::consts::TAU;
                    let (c, s) = (angle.cos() * radius, angle.sin() * radius);
                    let local = match axis {
                        0 => Vec3::new(0.0, c, s),
                        1 => Vec3::new(c, 0.0, s),
                        _ => Vec3::new(c, s, 0.0),
                    };
                    world.transform_point3(local)
                })
                .collect();
            for pair in points.windows(2) {
                line(pair[0], pair[1], stroke);
            }
        };
        let cube = |world: Mat4, half: Vec3, stroke: egui::Stroke| {
            let corner = |i: usize| {
                world.transform_point3(Vec3::new(
                    if i & 1 == 0 { -half.x } else { half.x },
                    if i & 2 == 0 { -half.y } else { half.y },
                    if i & 4 == 0 { -half.z } else { half.z },
                ))
            };
            for (a, b) in [
                (0, 1),
                (2, 3),
                (4, 5),
                (6, 7),
                (0, 2),
                (1, 3),
                (4, 6),
                (5, 7),
                (0, 4),
                (1, 5),
                (2, 6),
                (3, 7),
            ] {
                line(corner(a), corner(b), stroke);
            }
        };
        let accent = egui::Stroke::new(1.4_f32, egui::Color32::from_rgb(255, 180, 80));
        let soft = egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(140, 200, 255).gamma_multiply(0.8),
        );
        for id in session.selection_parts() {
            let Some(&world) = self.worlds.get(&id) else {
                continue;
            };
            let origin = world.w_axis.truncate();
            for kind in project.constraints.kinds(id) {
                if let Some(settings) = project.constraints.map(kind).get(&id) {
                    for source in &settings.sources {
                        if let Some(target) =
                            source.object.and_then(|other| self.worlds.get(&other))
                        {
                            line(origin, target.w_axis.truncate(), accent);
                        }
                    }
                }
            }
            // Physics: joint anchors and axes, controllers, wheels, forces.
            let physics = &project.physics;
            let joint_stroke = egui::Stroke::new(1.6_f32, egui::Color32::from_rgb(240, 200, 110));
            for (_, owner, joint) in physics.all_joints() {
                if owner != id {
                    continue;
                }
                let anchor = world.transform_point3(Vec3::from_array(joint.anchor));
                let (_, rotation, _) = world.to_scale_rotation_translation();
                let axis = (rotation * Vec3::from_array(joint.axis)).normalize_or_zero();
                line(anchor - axis * 0.6, anchor + axis * 0.6, joint_stroke);
                ring(Mat4::from_translation(anchor), 0.08, 1, joint_stroke);
                let target = match joint.connected_body {
                    Some(other) => self.worlds.get(&other).map(|m| m.w_axis.truncate()),
                    None => None,
                };
                if let Some(target) = target {
                    line(anchor, target, soft);
                }
            }
            if let Some(controller) = physics.character_controllers.get(&id) {
                let center = origin + Vec3::from_array(controller.center);
                let [r, half, _] = controller.half_extents();
                let stroke = egui::Stroke::new(1.4_f32, egui::Color32::from_rgb(110, 190, 250));
                let top = center + Vec3::Y * (half - r);
                let bottom = center - Vec3::Y * (half - r);
                for end in [top, bottom] {
                    ring(Mat4::from_translation(end), r, 1, stroke);
                }
                for side in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
                    line(top + side * r, bottom + side * r, stroke);
                }
                line(top, top + Vec3::Y * r, stroke);
                line(bottom, bottom - Vec3::Y * r, stroke);
            }
            if let Some(wheel) = physics.wheels.get(&id) {
                let center = origin + Vec3::from_array(wheel.center);
                let (_, rotation, _) = world.to_scale_rotation_translation();
                let up = rotation * Vec3::Y;
                let stroke = egui::Stroke::new(1.4_f32, egui::Color32::from_rgb(120, 230, 140));
                // The wheel at rest (suspension extended) and its travel.
                let rest = center - up * wheel.suspension_distance;
                ring(
                    Mat4::from_rotation_translation(rotation, rest),
                    wheel.radius,
                    0,
                    stroke,
                );
                line(center, rest - up * wheel.radius, stroke);
            }
            if let Some(force) = physics.constant_forces.get(&id) {
                let (_, rotation, _) = world.to_scale_rotation_translation();
                let total = Vec3::from_array(force.force)
                    + rotation * Vec3::from_array(force.relative_force);
                if total.length() > 1e-4 {
                    let tip = origin + total.normalize() * 1.2;
                    let stroke = egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(240, 120, 120));
                    line(origin, tip, stroke);
                    if let (Some(a), Some(b)) = (view.screen(origin), view.screen(tip)) {
                        painter.arrow(a, b - a, stroke);
                    }
                }
            }
            if let Some(articulation) = physics.articulations.get(&id) {
                let anchor = world.transform_point3(Vec3::from_array(articulation.anchor));
                let (_, rotation, _) = world.to_scale_rotation_translation();
                let axis = (rotation * Vec3::from_array(articulation.axis)).normalize_or_zero();
                line(anchor - axis * 0.5, anchor + axis * 0.5, joint_stroke);
                let parents: BTreeMap<u32, u32> = project
                    .scene
                    .nodes
                    .iter()
                    .filter_map(|node| Some((node.id, node.parent?)))
                    .collect();
                if let Some(parent) =
                    axiom_game::physics_runtime::articulated_parent(physics, &parents, id)
                        .and_then(|parent| self.worlds.get(&parent))
                {
                    line(anchor, parent.w_axis.truncate(), soft);
                }
            }
            let effects = &project.effects;
            if let Some(grid) = effects.grids.get(&id) {
                // Outlines of the cells around the origin (layer 0).
                let size = Vec3::from_array(grid.cell_size) * 0.5;
                for y in -4..4 {
                    for x in -4..4 {
                        let center = grid.cell_center([x, y, 0]);
                        let corners = [
                            Vec3::new(-size.x, -size.y, 0.0),
                            Vec3::new(size.x, -size.y, 0.0),
                            Vec3::new(size.x, size.y, 0.0),
                            Vec3::new(-size.x, size.y, 0.0),
                        ];
                        for k in 0..4 {
                            let a = world.transform_point3(center + corners[k]);
                            let b = world.transform_point3(center + corners[(k + 1) % 4]);
                            line(a, b, soft);
                        }
                    }
                }
            }
            if let Some(mask) = effects.sprite_masks.get(&id) {
                let placed = world * Mat4::from_scale(Vec3::new(mask.size[0], mask.size[1], 1.0));
                match mask.shape {
                    axiom_game::effects::MaskShape::Rectangle => {
                        cube(placed, Vec3::new(0.5, 0.5, 0.0), accent)
                    }
                    axiom_game::effects::MaskShape::Ellipse => ring(placed, 0.5, 2, accent),
                }
            }
            if let Some(field) = effects.force_fields.get(&id) {
                match field.shape {
                    axiom_game::effects::FieldShape::Box => {
                        cube(world, Vec3::splat(field.end_range), soft)
                    }
                    _ => {
                        for axis in 0..3 {
                            ring(world, field.end_range, axis, soft);
                        }
                    }
                }
            }
            if let Some(volume) = effects.volumes.get(&id) {
                if !volume.global {
                    match volume.shape {
                        axiom_game::effects::VolumeShape::Box => {
                            cube(world, Vec3::from_array(volume.size) * 0.5, soft)
                        }
                        axiom_game::effects::VolumeShape::Sphere => {
                            for axis in 0..3 {
                                ring(world, volume.radius, axis, soft);
                            }
                        }
                    }
                }
            }
            let at = |offset: [f32; 3]| world * Mat4::from_translation(Vec3::from_array(offset));
            if let Some(area) = effects.occlusion_areas.get(&id) {
                cube(at(area.center), Vec3::from_array(area.size) * 0.5, accent);
            }
            if let Some(probe) = effects.reflection_probes.get(&id) {
                cube(at(probe.offset), Vec3::from_array(probe.size) * 0.5, soft);
                ring(at(probe.offset), 0.25, 1, accent);
            }
            if let Some(volume) = effects.light_probe_proxy_volumes.get(&id) {
                if volume.bounding_box == axiom_game::effects::ProxyBounds::Custom {
                    cube(at(volume.origin), Vec3::from_array(volume.size) * 0.5, soft);
                }
            }
            if let Some(group) = effects.light_probe_groups.get(&id) {
                for probe in group.probes.iter().take(512) {
                    ring(at(*probe), 0.08, 1, accent);
                    ring(at(*probe), 0.08, 0, accent);
                }
            }
            if let Some(decal) = effects.decal_projectors.get(&id) {
                // The box reaches along -Z, the way the decal projects.
                let [w, h, d] = decal.size;
                let [x, y, z] = decal.pivot;
                cube(at([x, y, -z]), Vec3::new(w, h, d) * 0.5, accent);
            }
            if let Some(group) = effects.lod_groups.get(&id) {
                ring(world, group.size * 0.5, 1, soft);
            }
            if let Some(anchor) = effects.light_anchors.get(&id) {
                let target = anchor
                    .target
                    .and_then(|target| self.worlds.get(&target))
                    .map_or(Vec3::ZERO, |matrix| matrix.w_axis.truncate());
                line(origin, target, accent);
            }
            if let Some(wind) = effects.wind_zones.get(&id) {
                match wind.mode {
                    axiom_game::effects::WindMode::Directional => {
                        let forward = world.z_axis.truncate().normalize_or_zero() * 2.0;
                        line(origin, origin + forward, accent);
                        let side = world.x_axis.truncate().normalize_or_zero() * 0.3;
                        line(origin + forward, origin + forward * 0.8 + side, accent);
                        line(origin + forward, origin + forward * 0.8 - side, accent);
                    }
                    axiom_game::effects::WindMode::Spherical => {
                        for axis in 0..3 {
                            ring(world, wind.radius, axis, soft);
                        }
                    }
                }
            }
        }
    }

    /// Q/W/E/R tools, Global/Local, snapping and the view toggles.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tool, icon, hint) in [
                (Tool::Hand, "✋", "Рука (Q): перемещение вида"),
                (Tool::Move, "✠", "Перемещение (W)"),
                (Tool::Rotate, "⟲", "Вращение (E)"),
                (Tool::Scale, "⛶", "Масштаб (R)"),
            ] {
                if ui
                    .selectable_label(self.tool == tool, icon)
                    .on_hover_text(t(hint))
                    .clicked()
                {
                    self.tool = tool;
                }
            }
            ui.separator();
            let space = match self.space {
                Space::Global => t("🌐 Мировые оси"),
                Space::Local => t("Оси объекта"),
            };
            if ui
                .button(space)
                .on_hover_text(t("Оси гизмо: мира или объекта (X)"))
                .clicked()
            {
                self.space = match self.space {
                    Space::Global => Space::Local,
                    Space::Local => Space::Global,
                };
            }
            ui.toggle_value(&mut self.snap, t("Привязка"))
                .on_hover_text(t(&format!(
                    "Шаг {} м, {}°, {} (Ctrl — временно)",
                    gizmo::MOVE_SNAP,
                    gizmo::ROTATE_SNAP,
                    gizmo::SCALE_SNAP
                )));
            ui.separator();
            ui.checkbox(&mut self.grid, t("Сетка"));
            ui.checkbox(&mut self.sky, t("Небо"));
            ui.checkbox(&mut self.show_all_colliders, t("Коллайдеры"));
            if self.main_camera.is_none() {
                self.camera_view = false;
            }
            ui.add_enabled(
                self.main_camera.is_some(),
                egui::Checkbox::new(&mut self.camera_view, t("Вид камеры")),
            );
        });
    }

    /// Game tab input (focus, WASD, R) and overlays; the game itself
    /// advances in [`SceneView::tick`].
    /// Keep the Canvas objects the Game view draws in step with the
    /// project.
    fn canvas_snapshot(&mut self, session: &ProjectSession) {
        let project = session.shown_project();
        self.canvas.set_root(session.root());
        self.texts.set_root(session.root());
        if project.ui.canvases.is_empty() {
            self.canvas_scene = None;
            return;
        }
        let revision = session.revision();
        if self.canvas_scene.as_ref().map(|s| s.revision) == Some(revision) {
            return;
        }
        self.canvas_scene = Some(CanvasSnapshot {
            revision,
            components: project.game_ui(),
            nodes: project.ui_nodes(),
            layout: Default::default(),
        });
    }

    /// Keys for `ctx.key("W")` while the Game tab has the focus.
    fn script_keys(&mut self, ui: &egui::Ui, active: bool) {
        // Also without the focus: what is released then is not held later.
        let (events, modifiers) = ui.input(|input| (self.game_keys.follow(input), input.modifiers));
        self.game_keys.physical = PhysicalKeys::take(ui.ctx());
        let Some(preview) = &mut self.preview else {
            return;
        };
        if !active {
            preview.runtime.release_keys();
            return;
        }
        let typing = preview.runtime.game().typing();
        if let Some(keys) = &self.game_keys.physical {
            for (code, pressed) in &keys.changed {
                if !(typing && *pressed) || *code == winit::keyboard::KeyCode::Escape {
                    preview.runtime.set_key(&format!("{code:?}"), *pressed);
                }
            }
            return;
        }
        for (key, pressed) in events {
            // Letters typed into an Input Field are not the game's; Escape
            // types nothing.
            if !(typing && pressed) || key == egui::Key::Escape {
                preview.runtime.set_key(&format!("{key:?}"), pressed);
            }
        }
        for (name, down) in [
            ("Shift", modifiers.shift),
            ("Ctrl", modifiers.ctrl),
            ("Alt", modifiers.alt),
        ] {
            preview.runtime.set_key(name, down);
        }
    }

    /// Hide and hold the mouse cursor as scripts asked, while the Game tab
    /// has the focus.
    fn game_cursor(&mut self, ui: &egui::Ui, active: bool) {
        let wanted = self
            .preview
            .as_ref()
            .filter(|_| active)
            .map(|preview| preview.runtime.game().cursor())
            .unwrap_or_default();
        if wanted.locked != self.cursor_locked {
            self.cursor_locked = wanted.locked;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CursorGrab(if wanted.locked {
                    egui::viewport::CursorGrab::Locked
                } else {
                    egui::viewport::CursorGrab::None
                }));
        }
        if !wanted.visible || wanted.locked {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
    }

    fn game_frame(&mut self, ui: &egui::Ui, response: &egui::Response) {
        if std::mem::take(&mut self.focus_game) || response.clicked() {
            response.request_focus();
        }
        keep_game_keys(ui, response.id);
        // Escape goes to a game that reads it, unless the cursor is locked:
        // then it gives the mouse back.
        let escape_used = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.runtime.game().uses_escape());
        let escape = response.has_focus()
            && ui.input(|input| input.key_pressed(egui::Key::Escape))
            && (!escape_used || self.cursor_locked);
        // The mouse over the view, in its pixels, for the Event System.
        if let Some(preview) = &self.preview {
            let ppp = ui.ctx().pixels_per_point();
            let rect = response.rect;
            let camera = preview.camera;
            let buttons = [
                egui::PointerButton::Primary,
                egui::PointerButton::Secondary,
                egui::PointerButton::Middle,
            ];
            self.game_pointer = ui.input(|input| {
                let at = input.pointer.latest_pos().unwrap_or(rect.min);
                axiom_game::events::PointerInput {
                    position: [(at.x - rect.left()) * ppp, (at.y - rect.top()) * ppp],
                    size: [rect.width() * ppp, rect.height() * ppp],
                    inside: response.hovered(),
                    buttons: buttons.map(|button| input.pointer.button_down(button)),
                    pressed: buttons.map(|button| input.pointer.button_pressed(button)),
                    released: buttons.map(|button| input.pointer.button_released(button)),
                    scroll: if response.hovered() {
                        wheel_lines(input, ppp)
                    } else {
                        0.0
                    },
                    motion: if self.cursor_locked {
                        let moved = input.pointer.motion().unwrap_or_default();
                        [moved.x, moved.y]
                    } else {
                        [0.0; 2]
                    },
                    camera: Some(axiom_game::events::ViewCamera {
                        eye: camera.eye,
                        target: camera.target,
                        fov_degrees: camera.fov_degrees,
                        up: camera.up,
                        orthographic: camera.orthographic,
                    }),
                }
            });
        }
        let active = response.has_focus() && ui.input(|input| input.focused);
        self.script_keys(ui, active);
        self.game_cursor(ui, active && !escape);
        if escape {
            response.surrender_focus();
        }
        // Typing into a UI Input Field.
        if let (true, Some(preview)) = (active, &mut self.preview) {
            if preview.runtime.game().typing() {
                // In order: a backspace between letters erases the one
                // typed before it.
                let typed: Vec<_> = ui.input(|input| {
                    let edits = input.events.iter().filter_map(text_edit);
                    edits.take(256).collect()
                });
                for edit in &typed {
                    preview.runtime.edit_text(edit);
                }
                if let Some(text) = preview.runtime.take_copied() {
                    ui.ctx().copy_text(text);
                }
            } else {
                let typed: String = ui.input(|input| {
                    let letters = input.events.iter().filter_map(|event| match event {
                        egui::Event::Text(text) => Some(text.as_str()),
                        _ => None,
                    });
                    letters.collect()
                });
                preview.runtime.type_letters(&typed);
            }
        }
        // Keys typed into an Input Field do not reach the game's controls.
        let typing = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.runtime.game().typing());
        ui.data_mut(|data| {
            data.insert_temp(
                crate::system_ui::game_typing(),
                typing.then_some(response.id),
            );
        });
        if let (true, false, Some(preview)) = (active, typing, &self.preview) {
            let slots = &preview.slots;
            self.controls.resize(slots.len(), false);
            let over = response.hovered();
            ui.input(|input| {
                for (held, name) in self.controls.iter_mut().zip(slots) {
                    *held |= key_held(input, &self.game_keys, name, over);
                }
            });
        }
        let painter = ui.painter_at(response.rect);
        let mut lines = Vec::new();
        if let Some(preview) = &self.preview {
            let game = preview.runtime.game();
            if game.native_mode() {
                if let Some(status) = game.behavior_status() {
                    lines.push(status);
                }
            } else {
                lines.push(format!(
                    "{}/{}{}",
                    game.score(),
                    game.target(),
                    if game.won() {
                        t(" — Победа")
                    } else {
                        String::new()
                    }
                ));
            }
        }
        if self.paused {
            lines.push(t("Пауза"));
        }
        if !response.has_focus() {
            lines.push(t("Щёлкните по игре, чтобы управлять (WASD)"));
        }
        let mut y = response.rect.top() + 8.0;
        for line in lines {
            let galley = painter.layout_no_wrap(
                line,
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            let at = egui::pos2(response.rect.left() + 8.0, y);
            painter.rect_filled(
                egui::Rect::from_min_size(at, galley.size() + egui::vec2(10.0, 6.0)),
                3.0,
                egui::Color32::from_black_alpha(150),
            );
            y += galley.size().y + 10.0;
            painter.galley(at + egui::vec2(5.0, 3.0), galley, egui::Color32::WHITE);
        }
        if !self.frame_times.is_empty() {
            let average = self.frame_times.iter().sum::<f32>() / self.frame_times.len() as f32;
            painter.text(
                response.rect.right_top() + egui::vec2(-8.0, 8.0),
                egui::Align2::RIGHT_TOP,
                format!("{:.0} FPS", 1.0 / average.max(1e-4)),
                egui::FontId::monospace(12.0),
                egui::Color32::from_white_alpha(200),
            );
        }
    }

    /// Show the selected objects whole (F).
    fn frame_selected(&mut self, session: &ProjectSession) {
        self.frame(session, session.selection());
    }

    /// Go to a view of some objects with all that is under them.
    fn frame(&mut self, session: &ProjectSession, ids: &[u32]) {
        // Models with bones are where the bones have them.
        let mut shapes = self.objects.clone();
        for (id, model, bounds) in &mut shapes {
            let skin = self.skins.get(id);
            let posed =
                skin.and_then(|slot| slot.mesh.posed_bounds(|id| self.worlds.get(&id).copied()));
            if let Some((min, max)) = posed {
                (*model, *bounds) = (Mat4::IDENTITY, Bounds { min, max });
            }
        }
        let sphere = sphere_of(session.shown_project(), ids, &shapes, &self.worlds);
        if let Some((center, radius)) = sphere {
            let mut there = self.orbit;
            there.frame(center, radius);
            self.glide = Some((self.orbit, there, 0.0));
        }
    }

    /// The next step of the way of the view, unless the user steers.
    fn glide(&mut self, ui: &egui::Ui, before: Orbit) {
        let Some((from, to, elapsed)) = &mut self.glide else {
            return;
        };
        let steered = before.target != self.orbit.target
            || before.distance != self.orbit.distance
            || (before.yaw, before.pitch) != (self.orbit.yaw, self.orbit.pitch);
        if steered {
            self.glide = None;
            return;
        }
        *elapsed += ui.input(|input| input.stable_dt).clamp(0.0, 0.05);
        self.orbit = from.toward(*to, *elapsed / GLIDE);
        if *elapsed >= GLIDE {
            self.glide = None;
        }
        ui.ctx().request_repaint();
    }

    /// Where what is dropped into the scene goes: onto the nearest face
    /// under the pointer, else onto the ground, else to where the view looks.
    fn place_under(&self, ray: Option<Ray>, session: &ProjectSession) -> Vec3 {
        let face = ray.and_then(|ray| {
            let project = session.shown_project();
            let mesh = |id: u32| {
                let mut nodes = project.scene.nodes.iter();
                let path = nodes.find(|node| node.id == id)?.asset.clone()?;
                let mut store = AssetStore::default();
                let loaded = store.load(session.root(), Path::new(&path)).ok()?;
                store.get(loaded).ok()
            };
            let faces = |id: u32, face: &mut dyn FnMut([Vec3; 3])| {
                let Some(asset) = mesh(id) else { return };
                let places = &asset.mesh.vertices;
                for corners in asset.mesh.indices.as_chunks::<3>().0 {
                    face(corners.map(|at| Vec3::from_array(places[at as usize].position)));
                }
            };
            ray.nearest_face(&self.objects, faces)
        });
        face.or_else(|| ray.and_then(Ray::ground))
            .unwrap_or(self.orbit.target)
    }

    /// Camera navigation: Alt+LMB orbit, RMB look (+WASD/QE fly, Shift
    /// faster), Alt+RMB zoom, MMB or the Hand tool pan, wheel zoom.
    fn navigate(&mut self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect) {
        let (delta, alt, shift) = ui.input(|input| {
            (
                input.pointer.delta(),
                input.modifiers.alt,
                input.modifiers.shift,
            )
        });
        let secondary_down = ui.input(|input| input.pointer.secondary_down());
        if secondary_down && response.is_pointer_button_down_on() {
            self.flying = true;
        } else if !secondary_down {
            self.flying = false;
        }
        if response.dragged_by(egui::PointerButton::Primary) && alt {
            self.orbit.rotate(delta.x, delta.y);
        } else if response.dragged_by(egui::PointerButton::Secondary) && alt {
            self.orbit.zoom((delta.x - delta.y) * 2.0);
        } else if self.flying {
            self.orbit.look(delta.x, delta.y);
        }
        if response.dragged_by(egui::PointerButton::Middle)
            || (self.tool == Tool::Hand
                && self.drag.is_none()
                && response.dragged_by(egui::PointerButton::Primary)
                && !alt)
        {
            self.orbit.pan(delta.x, delta.y, rect.height());
        }
        if self.flying {
            let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.1);
            let speed =
                (self.orbit.distance * 0.6).clamp(1.0, 60.0) * if shift { 3.0 } else { 1.0 };
            let forward = self.orbit.forward();
            let right = forward.cross(Vec3::Y).normalize_or_zero();
            let mut motion = Vec3::ZERO;
            ui.input(|input| {
                for (key, direction) in [
                    (egui::Key::W, forward),
                    (egui::Key::S, -forward),
                    (egui::Key::D, right),
                    (egui::Key::A, -right),
                    (egui::Key::E, Vec3::Y),
                    (egui::Key::Q, -Vec3::Y),
                ] {
                    if input.key_down(key) {
                        motion += direction;
                    }
                }
            });
            if motion != Vec3::ZERO {
                self.orbit.translate(motion.normalize() * speed * dt);
                ui.ctx().request_repaint();
            }
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.orbit.zoom(scroll);
            }
        }
    }

    /// Q/W/E/R, X, F and Home while the pointer is over the view.
    fn shortcuts(&mut self, ui: &egui::Ui, response: &egui::Response, session: &ProjectSession) {
        let flying = self.flying || ui.input(|input| input.pointer.secondary_down());
        if !response.hovered() || flying || crate::system_ui::typing(ui.ctx()) {
            return;
        }
        let before = (self.tool, self.space);
        let pressed = |key| {
            ui.input(|input| {
                input.key_pressed(key) && !input.modifiers.ctrl && !input.modifiers.command
            })
        };
        for (key, tool) in [
            (egui::Key::Q, Tool::Hand),
            (egui::Key::W, Tool::Move),
            (egui::Key::E, Tool::Rotate),
            (egui::Key::R, Tool::Scale),
        ] {
            if pressed(key) {
                self.tool = tool;
            }
        }
        if pressed(egui::Key::X) {
            self.space = match self.space {
                Space::Global => Space::Local,
                Space::Local => Space::Global,
            };
        }
        if pressed(egui::Key::F) {
            self.frame_selected(session);
        }
        if pressed(egui::Key::Home) {
            self.glide = None;
            self.orbit = Orbit::default();
        }
        if before != (self.tool, self.space) {
            ui.ctx().request_repaint();
        }
    }

    /// Gizmo hover, drag start, drag and release. Returns true while the
    /// pointer is on a handle or dragging, so clicks do not change the
    /// selection.
    fn gizmo(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &gizmo::View,
        session: &mut ProjectSession,
    ) -> Option<Gizmo> {
        let selected = session.selected();
        let world = selected.and_then(|id| self.gizmo_worlds().get(&id).copied());
        let worlds = if self.preview.is_some() {
            &self.live_worlds
        } else {
            &self.worlds
        };
        let gizmo = world.map(|world| Gizmo::new(view, world, self.space, self.tool));
        if let Some(drag) = &mut self.drag {
            let released = !ui.input(|input| input.pointer.primary_down());
            if released || Some(drag.id) != selected {
                self.drag = None;
                session.end_edit_group();
            } else if let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) {
                let snapping = self.snap ^ ui.input(|input| input.modifiers.command);
                if let Some(transform) = drag.update(view, pointer, snapping) {
                    // The others follow the primary's world-space change.
                    let parent = parent_world(worlds, session, drag.id);
                    let delta = transform
                        .matrix()
                        .ok()
                        .map(|local| parent * local * drag.start_world().inverse());
                    let mut edits = vec![(drag.id, transform)];
                    if let Some(delta) = delta {
                        for &(id, parent, start) in &self.group {
                            edits.push((id, decompose(parent.inverse() * delta * start)));
                        }
                    }
                    for (id, transform) in edits {
                        let name = session
                            .project()
                            .scene
                            .nodes
                            .iter()
                            .find(|node| node.id == id)
                            .map(|node| node.name.clone());
                        if let Some(name) = name {
                            if let Err(error) = session.edit_node(id, name, transform) {
                                self.error = error.to_string();
                            }
                        }
                    }
                }
                ui.ctx().request_repaint();
            }
            self.hovered = None;
            return gizmo;
        }
        let alt = ui.input(|input| input.modifiers.alt);
        self.hovered = match (&gizmo, ui.input(|input| input.pointer.hover_pos())) {
            (Some(gizmo), Some(pointer))
                if response.hovered() && !self.flying && !alt && view.rect.contains(pointer) =>
            {
                gizmo::hit(self.tool, view, gizmo, pointer)
            }
            _ => None,
        };
        let press = ui.input(|input| input.pointer.press_origin());
        if response.drag_started_by(egui::PointerButton::Primary) && !alt {
            if let (Some(gizmo), Some(press), Some(id)) = (gizmo, press, selected) {
                let handle = gizmo::hit(self.tool, view, &gizmo, press);
                // While playing: where the game has it (see live_transforms).
                let start = session.shown_transform(id);
                if let (Some(handle), Some(start), Some(world)) = (handle, start, world) {
                    self.drag =
                        Drag::begin(id, self.tool, handle, view, gizmo, press, start, world);
                    if self.drag.is_some() {
                        session.begin_edit_group();
                        self.group = self.selection_group(session, id);
                    }
                }
            }
        }
        gizmo
    }

    fn parent_world(&self, session: &ProjectSession, id: u32) -> Mat4 {
        parent_world(self.gizmo_worlds(), session, id)
    }

    /// Object world matrices the gizmo works with: the running game's while
    /// playing, else the scene's.
    fn gizmo_worlds(&self) -> &BTreeMap<u32, Mat4> {
        if self.preview.is_some() {
            &self.live_worlds
        } else {
            &self.worlds
        }
    }

    /// Selected objects other than the primary that a gizmo drag carries;
    /// objects under another selected object move with it already.
    fn selection_group(&self, session: &ProjectSession, primary: u32) -> Vec<(u32, Mat4, Mat4)> {
        let selection = session.selection();
        let nodes = &session.project().scene.nodes;
        let parent_of = |id: u32| nodes.iter().find(|node| node.id == id)?.parent;
        let under_selected = |id: u32| {
            let mut current = parent_of(id);
            while let Some(parent) = current {
                if selection.contains(&parent) {
                    return true;
                }
                current = parent_of(parent);
            }
            false
        };
        if under_selected(primary) {
            return Vec::new();
        }
        selection
            .iter()
            .copied()
            .filter(|id| *id != primary && !under_selected(*id))
            .filter_map(|id| {
                Some((
                    id,
                    self.parent_world(session, id),
                    *self.gizmo_worlds().get(&id)?,
                ))
            })
            .collect()
    }

    /// Files dragged from the Project window: a prefab is placed where the
    /// pointer meets the ground; a script or a sound goes to the object
    /// under the pointer.
    fn accept_drop(
        &mut self,
        response: &egui::Response,
        rect: egui::Rect,
        vp: Mat4,
        session: &mut ProjectSession,
    ) {
        let Some(payload) = response.dnd_release_payload::<crate::wasm_widgets::ItemDrag>() else {
            return;
        };
        let Some(path) = payload.asset.clone() else {
            return;
        };
        let ray = pointer_ray(&response.ctx, rect, vp);
        let target = ray.and_then(|ray| ray.pick(self.objects.iter().copied()));
        let lower = path.to_ascii_lowercase();
        let result = if lower.ends_with(".aprefab") || crate::authoring::models::is_model(&path) {
            let at = self.place_under(ray, session).to_array();
            // A model is imported (once) and placed as its prefab.
            let prefab = if crate::authoring::models::is_model(&path) {
                crate::authoring::models::prefab_for(session, &path)
            } else {
                Ok(path.clone())
            };
            prefab.and_then(|prefab| {
                crate::authoring::prefabs::instantiate(session, &prefab, None, Some(at)).map(|_| ())
            })
        } else if let Some(id) = target {
            if lower.ends_with(".rhai") {
                crate::authoring::scripts::attach(session, id, path.clone())
            } else if axiom_assets::surfaces::is_material_file(&path) {
                session.assign_material(id, Some(path.clone()))
            } else if axiom_project::check_audio_path(&path).is_ok() {
                let mut settings = session
                    .project()
                    .audio
                    .components
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                settings.clip = Some(path.clone());
                session.set_audio(id, Some(settings))
            } else {
                Err(Error(format!("{path} cannot be dropped onto an object")))
            }
        } else {
            Err(Error(
                "drop scripts, sounds and materials onto an object".into(),
            ))
        };
        match result {
            Ok(()) => self.error.clear(),
            Err(error) => {
                self.error = error.to_string();
                session.log(LogLevel::Warning, "scene", error.0, None, None);
            }
        }
        response.ctx.request_repaint();
    }

    /// The bones of the clip open in the Animation window; returns the one
    /// under the pointer, to select it.
    fn draw_bones(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        painter: &egui::Painter,
        view: &gizmo::View,
        session: &ProjectSession,
    ) -> Option<u32> {
        let (bones, ends) = session.animation_bones()?;
        let place = |id: u32| {
            let world = self.worlds.get(&id)?;
            view.screen(world.w_axis.truncate())
        };
        let selection = session.selection();
        let pointer = ui.input(|input| input.pointer.hover_pos());
        let pointer = pointer.filter(|_| response.hovered() || response.clicked());
        let mut nearest: Option<(f32, u32)> = None;
        let mut near = |id: u32, at: egui::Pos2, within: f32| {
            let far = pointer.map_or(f32::MAX, |pointer| pointer.distance(at));
            if far <= within && nearest.is_none_or(|(known, _)| far < known) {
                nearest = Some((far, id));
            }
        };
        let line = egui::Stroke::new(1.5_f32, egui::Color32::from_white_alpha(120));
        for [parent, bone] in bones {
            let (Some(from), Some(to)) = (place(parent), place(bone)) else {
                continue;
            };
            painter.line_segment([from, to], line);
            let on = selection.contains(&bone);
            let color = if on {
                egui::Color32::from_rgb(255, 200, 70)
            } else {
                egui::Color32::from_gray(220)
            };
            painter.circle_filled(to, if on { 4.0 } else { 2.5 }, color);
            near(bone, to, 7.0);
        }
        for end in ends {
            if let Some(at) = place(end) {
                let line = egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(90, 200, 255));
                painter.circle_stroke(at, 9.0, line);
                near(end, at, 10.0);
            }
        }
        nearest.map(|(_, id)| id)
    }

    /// Axis indicator in the top-right corner; clicking an axis end looks
    /// along it (Unity's scene gizmo).
    fn view_axes(&mut self, ui: &egui::Ui, rect: egui::Rect, painter: &egui::Painter) {
        let forward = self.orbit.forward();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let origin = axes_origin(rect);
        painter.circle_filled(origin, 40.0, egui::Color32::from_black_alpha(70));
        let mut ends: Vec<(Vec3, usize, bool)> = Vec::new();
        for axis in 0..3 {
            let direction = Vec3::from_array(std::array::from_fn(|i| (i == axis) as u8 as f32));
            ends.push((direction, axis, true));
            ends.push((-direction, axis, false));
        }
        // Far ends first.
        ends.sort_by(|a, b| b.0.dot(forward).total_cmp(&a.0.dot(forward)));
        for (direction, axis, positive) in ends {
            let end = origin + egui::vec2(direction.dot(right), -direction.dot(up)) * 30.0;
            let color = if positive {
                gizmo::AXIS_COLORS[axis]
            } else {
                egui::Color32::from_gray(150)
            };
            let id = ui.id().with(("scene_axis", axis, positive));
            let hit = ui.interact(
                egui::Rect::from_center_size(end, egui::vec2(18.0, 18.0)),
                id,
                egui::Sense::click(),
            );
            if positive {
                painter.line_segment([origin, end], egui::Stroke::new(2.0_f32, color));
            }
            let radius = if positive { 8.0 } else { 5.0 };
            let fill = if hit.hovered() {
                egui::Color32::from_rgb(255, 220, 64)
            } else {
                color
            };
            painter.circle_filled(end, radius, fill);
            if positive {
                painter.text(
                    end,
                    egui::Align2::CENTER_CENTER,
                    ["X", "Y", "Z"][axis],
                    egui::FontId::proportional(11.0),
                    egui::Color32::BLACK,
                );
            }
            if hit.clicked() {
                // The eye looks back along the clicked axis.
                self.orbit.align(direction);
                ui.ctx().request_repaint();
            }
        }
        // Readable over a bright sky and a dark background.
        for (offset, color) in [
            (1.0, egui::Color32::from_black_alpha(170)),
            (0.0, egui::Color32::from_gray(235)),
        ] {
            painter.text(
                origin + egui::vec2(offset, 48.0 + offset),
                egui::Align2::CENTER_CENTER,
                t("Persp"),
                egui::FontId::proportional(11.0),
                color,
            );
        }
    }
}

impl SceneView for Viewport {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession, views: &mut ViewTextures) {
        if let Some(view) = self.view_of_prefab(session) {
            view.scene_tab(ui, session, views);
            return;
        }
        self.guard_play(|own| own.scene_tab(ui, session, views));
    }

    fn game_ui(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        views: &mut ViewTextures,
    ) {
        session.with_scene(|session| {
            self.guard_play(|own| own.game_tab(ui, session, views));
        });
    }

    fn play_state(&self) -> PlayState {
        match (&self.preview, self.paused) {
            (None, _) => PlayState::Stopped,
            (Some(_), false) => PlayState::Playing,
            (Some(_), true) => PlayState::Paused,
        }
    }

    fn play(&mut self, session: &mut ProjectSession, command: PlayCommand) -> Result<()> {
        session.with_scene(|session| self.play_scene(session, command))
    }

    fn tick(&mut self, session: &mut ProjectSession) -> Result<()> {
        session.tend_prefab();
        if let Some(view) = self.view_of_prefab(session) {
            for error in view.renderer.take_shader_errors() {
                session.log(LogLevel::Warning, "scene", error, None, None);
            }
        }
        session.with_scene(|session| self.tick_scene(session))
    }

    fn compiling(&self) -> bool {
        let prefab = self.prefab_view.as_ref();
        self.renderer.compiling() || prefab.is_some_and(|view| view.renderer.compiling())
    }

    fn render_view(&mut self, kind: ViewKind, size: [u32; 2]) -> Result<&wgpu::TextureView> {
        if kind == ViewKind::Scene && self.prefab_view.is_some() {
            let view = self.prefab_view.as_mut();
            return view.expect("a prefab is open").draw_view(kind, size);
        }
        self.render_scene(kind, size)
    }
}

impl Viewport {
    /// The view of the prefab that is open, if one is.
    fn view_of_prefab(&mut self, session: &mut ProjectSession) -> Option<&mut Viewport> {
        if !session.in_prefab() {
            self.prefab_view = None;
            return None;
        }
        if self.prefab_view.is_none() {
            match Viewport::new(&self.context, self.format) {
                Ok(mut view) => {
                    // A plain colour behind it.
                    view.sky = false;
                    view.shows_interface = true;
                    self.prefab_view = Some(Box::new(view));
                }
                Err(error) => {
                    session.log(LogLevel::Error, "scene", error.to_string(), None, None);
                    return None;
                }
            }
        }
        self.prefab_view.as_deref_mut()
    }

    fn play_scene(&mut self, session: &mut ProjectSession, command: PlayCommand) -> Result<()> {
        match (command, self.preview.is_some()) {
            (PlayCommand::Play, false) => {
                crate::guard::guarded(|| session.prepare_play()).flatten()?;
                self.broken = None;
                self.revision = None;
                self.content = None;
                self.sync(session);
                let begun = crate::guard::guarded(|| self.begin_preview(session, None));
                if let Err(error) = begun.flatten() {
                    // It may have come half the way.
                    self.stop_preview(session);
                    session.abandon_play();
                    self.revision = None;
                    self.content = None;
                    self.sync(session);
                    return Err(error);
                }
                session.begin_play();
                session.start_audio();
                self.paused = false;
                self.focus_game = true;
                self.frame_times.clear();
                self.error.clear();
                session.log(LogLevel::Info, "play", "Игра запущена", None, None);
            }
            (PlayCommand::Stop, true) | (PlayCommand::Play, true) => {
                if let Err(error) = crate::guard::guarded(|| self.stop_play(session)) {
                    self.end_broken(session, &error);
                }
            }
            (PlayCommand::Pause, true) => self.paused = !self.paused,
            (PlayCommand::Step, true) => {
                self.paused = true;
                self.step = true;
            }
            (_, false) => {}
        }
        Ok(())
    }

    fn tick_scene(&mut self, session: &mut ProjectSession) -> Result<()> {
        self.record_frame(session);
        if self.preview.is_none() {
            for error in self.renderer.take_shader_errors() {
                session.log(LogLevel::Warning, "scene", error, None, None);
            }
            return Ok(());
        }
        if let Some(error) = self.broken.take() {
            return Err(self.end_broken(session, &error));
        }
        let done = crate::guard::guarded(|| {
            session.follow_edits();
            self.sync(session);
            self.advance_preview(session)
        });
        let error = match done {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => error,
            Err(error) => return Err(self.end_broken(session, &error)),
        };
        // Output printed before the failure comes first.
        self.drain_logs(session);
        let mut text = error.to_string();
        let (path, line) = crate::shell::locate(&text);
        // "game_runtime Fixed: Scripts/a.rhai (node 1): …" → from the path on.
        if let Some(start) = path.as_deref().and_then(|path| text.find(path)) {
            text.drain(..start);
        }
        session.log(LogLevel::Error, "script", text.clone(), path, line);
        self.error = text.clone();
        self.stop_play(session);
        Err(Error(text))
    }

    fn render_scene(&mut self, kind: ViewKind, size: [u32; 2]) -> Result<&wgpu::TextureView> {
        if self.preview.is_none() {
            return self.draw_view(kind, size);
        }
        if self.broken.is_some() {
            return Err(Error("the game is over".into()));
        }
        let drawn = crate::guard::guarded(|| self.draw_view(kind, size).map(|_| ()));
        match drawn {
            Ok(drawn) => drawn?,
            Err(error) => {
                self.broken = Some(error.clone());
                return Err(error);
            }
        }
        let target = match kind {
            ViewKind::Scene => &self.targets.0,
            ViewKind::Game => &self.targets.1,
        };
        let target = target.as_ref().map(|target| target.view());
        target.ok_or_else(|| Error("the view was not drawn".into()))
    }
}

impl Viewport {
    /// Do what may ask a running game: when it breaks down the next tick
    /// ends it.
    fn guard_play(&mut self, work: impl FnOnce(&mut Self)) {
        if self.preview.is_none() {
            return work(self);
        }
        if self.broken.is_none() {
            self.broken = crate::guard::guarded(|| work(self)).err();
        }
    }

    fn scene_tab(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        views: &mut ViewTextures,
    ) {
        self.sync(session);
        if self.sync_media(session) {
            ui.ctx().request_repaint();
        }
        if self.edit_particles(session) {
            ui.ctx().request_repaint();
        }
        if self.edit_effects(session) {
            ui.ctx().request_repaint();
        }
        if self.show_animation(session) || self.edit_animators(session) {
            ui.ctx().request_repaint();
        }
        self.toolbar(ui);
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        if !self.notice.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, t(&self.notice));
        }
        ui.separator();
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1.0, 1.0)),
            egui::Sense::click_and_drag(),
        );
        views.show(ui, ViewKind::Scene, rect);
        self.rect = rect;
        if self.camera_view && self.main_camera.is_some() {
            return;
        }
        // While playing the Scene view is a free editor camera over the
        // live game; the gizmo moves the running objects (Unity's Play mode,
        // reverted on Stop). Tool shortcuts stay off so keys reach the game.
        let playing = self.preview.is_some();
        if !playing {
            self.shortcuts(ui, &response, session);
        }
        if let Some(id) = session.take_frame_request() {
            self.frame(session, &[id]);
        }
        let before = self.orbit;
        self.navigate(ui, &response, rect);
        self.glide(ui, before);
        session.set_view_point(self.orbit.target);
        let painter = ui.painter_at(rect);
        let camera = self.orbit.camera();
        let Ok(vp) = camera.view_projection(rect.width() / rect.height()) else {
            return;
        };
        let view = gizmo::View {
            view_projection: vp,
            rect,
            eye: Vec3::from_array(camera.eye),
            forward: self.orbit.forward(),
            fov_y: camera.fov_degrees.to_radians(),
        };
        let gizmo = self.gizmo(ui, &response, &view, session);
        let bone = self.draw_bones(ui, &response, &painter, &view, session);
        if self.shows_interface {
            self.canvas_snapshot(session);
            ui_outlines(ui, rect, session, false);
        }
        let on_axes = response
            .interact_pointer_pos()
            .is_some_and(|point| point.distance(axes_origin(rect)) < 46.0);
        let painting = !playing && self.tile_brush(ui, &response, &view, session);
        let primary = !painting
            && response.clicked_by(egui::PointerButton::Primary)
            && !ui.input(|input| input.modifiers.alt)
            && self.hovered.is_none()
            && self.tool != Tool::Hand
            && !on_axes;
        let secondary = response.secondary_clicked();
        if !playing {
            self.accept_drop(&response, rect, vp, session);
        }
        crate::file_drops::offer(ui, rect, || {
            let at = self.place_under(pointer_ray(ui.ctx(), rect, vp), session);
            crate::authoring::bring::Place::Scene(at.to_array())
        });
        if let (true, Some(bone)) = (primary, bone) {
            let more = ui.input(|input| input.modifiers.ctrl || input.modifiers.command);
            let mode = if more {
                crate::shell::SelectMode::Toggle
            } else {
                crate::shell::SelectMode::Replace
            };
            if let Err(error) = session.select_with(&[bone], mode) {
                self.error = error.to_string();
            }
        } else if primary || secondary {
            let selected = response.interact_pointer_pos().and_then(|point| {
                if self.shows_interface {
                    if let Some(id) = element_at(ui, rect, session, point) {
                        return Some(id);
                    }
                }
                let uv = Vec2::new(
                    (point.x - rect.min.x) / rect.width(),
                    (point.y - rect.min.y) / rect.height(),
                );
                Ray::from_viewport(vp, uv).and_then(|ray| ray.pick(self.objects.iter().copied()))
            });
            let modifiers = ui.input(|input| input.modifiers);
            match selected {
                // Ctrl+click toggles, Shift+click adds (Unity).
                Some(id) if primary && modifiers.command => {
                    let _ = session.select_with(&[id], crate::shell::SelectMode::Toggle);
                }
                Some(id) if primary && modifiers.shift => {
                    let _ = session.select_with(&[id], crate::shell::SelectMode::Add);
                }
                None if primary && (modifiers.command || modifiers.shift) => {}
                Some(id) if secondary && session.selection().contains(&id) => {}
                _ => {
                    let _ = session.select(selected);
                }
            }
            if secondary {
                self.context_target = selected;
            }
            response.request_focus();
            ui.ctx().request_repaint();
        }
        let selection = session.selection_parts();
        for (id, lines, trigger) in &self.collider_lines {
            let selected = selection.contains(id);
            if selected || self.show_all_colliders {
                let color = match (*trigger, selected) {
                    (false, true) => egui::Color32::from_rgb(90, 255, 115),
                    (false, false) => egui::Color32::from_rgb(65, 155, 90),
                    (true, true) => egui::Color32::from_rgb(255, 200, 80),
                    (true, false) => egui::Color32::from_rgb(170, 135, 60),
                };
                let stroke = egui::Stroke::new(if selected { 1.7_f32 } else { 1.0 }, color);
                // While playing the outline moves with the running object.
                let moved = self
                    .live_worlds
                    .get(id)
                    .zip(self.worlds.get(id))
                    .map(|(live, authored)| *live * authored.inverse())
                    .filter(|delta| delta.is_finite());
                for &[a, b] in lines {
                    let (a, b) = match moved {
                        Some(delta) => (delta.transform_point3(a), delta.transform_point3(b)),
                        None => (a, b),
                    };
                    if let (Some(a), Some(b)) = (view.screen(a), view.screen(b)) {
                        painter.line_segment([a, b], stroke);
                    }
                }
            }
        }
        self.draw_navigation(&painter, &view, session, playing);
        self.draw_misc_gizmos(&painter, &view, session);
        for &(id, camera) in &self.cameras {
            draw_camera_marker(&painter, rect, vp, camera, selection.contains(&id));
        }
        for &(id, matrix, light) in &self.lights {
            draw_light_marker(&painter, &view, matrix, light, selection.contains(&id));
        }
        for &(id, matrix, range) in &self.sounds {
            draw_sound_marker(&painter, &view, matrix, range, selection.contains(&id));
        }
        for &(id, matrix) in &self.emitters {
            draw_particles_marker(&painter, &view, matrix, selection.contains(&id));
        }
        let project = session.project();
        for &(id, matrix, icon) in &self.effect_markers {
            let selected = selection.contains(&id);
            draw_effect_marker(&painter, &view, matrix, icon, selected);
            if let Some(projector) = project.effects.projectors.get(&id).filter(|_| selected) {
                draw_projector_frustum(&painter, &view, matrix, projector);
            }
        }
        for (_, model, bounds) in self
            .objects
            .iter()
            .filter(|(id, _, _)| selection.contains(id))
        {
            draw_selection(&painter, rect, vp, *model, *bounds);
        }
        if let Some(gizmo) = &gizmo {
            let active = self.drag.as_ref().map(|drag| drag.handle);
            gizmo::draw(&painter, self.tool, &view, gizmo, self.hovered, active);
            if let (Some(drag), Some(pointer)) =
                (&self.drag, ui.input(|input| input.pointer.latest_pos()))
            {
                let text = egui::RichText::new(&drag.readout).small();
                let galley = painter.layout_no_wrap(
                    text.text().to_owned(),
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );
                let at = pointer + egui::vec2(16.0, 14.0);
                painter.rect_filled(
                    egui::Rect::from_min_size(at, galley.size() + egui::vec2(10.0, 6.0)),
                    3.0,
                    egui::Color32::from_black_alpha(170),
                );
                painter.galley(at + egui::vec2(5.0, 3.0), galley, egui::Color32::WHITE);
            }
        }
        if self.hovered.is_some() || self.drag.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        } else if self.tool == Tool::Hand && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if !playing {
            if self.drag.is_none() {
                crate::object_catalog::context_menu(&response, session, self.context_target);
            }
            crate::object_catalog::delete_key(&response, session);
        }
        self.view_axes(ui, rect, &painter);
    }

    fn game_tab(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        views: &mut ViewTextures,
    ) {
        self.sync(session);
        if self.sync_media(session) {
            ui.ctx().request_repaint();
        }
        // Effect edits show here too while the Scene tab is hidden (a
        // second call in the same frame advances nothing).
        if self.edit_effects(session) {
            ui.ctx().request_repaint();
        }
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1.0, 1.0)),
            egui::Sense::click(),
        );
        views.show(ui, ViewKind::Game, rect);
        // UI Documents: hover and clicks in the view's pixels.
        let ppp = ui.ctx().pixels_per_point();
        self.ui_pointer = response
            .hover_pos()
            .map(|at| [(at.x - rect.left()) * ppp, (at.y - rect.top()) * ppp]);
        if let (true, Some(point), Some(preview)) =
            (response.clicked(), self.ui_pointer, &mut self.preview)
        {
            if let Some((node, name)) = self.ui_documents.hit(point) {
                let toggle = self.ui_documents.toggle_value(
                    node,
                    &name,
                    preview.runtime.game().ui_document(node),
                );
                preview.runtime.click_ui_document(node, &name, toggle);
            }
        }
        if !self.ui_documents.is_empty() {
            ui.ctx().request_repaint();
        }
        self.canvas_snapshot(session);
        ui_outlines(ui, rect, session, self.preview.is_some());
        if self.preview.is_some() {
            self.game_frame(ui, &response);
            return;
        }
        // Stopped: the main camera's view (the editor view without one).
        let hint = if self.main_camera.is_none() {
            "Нет основной камеры: вид по умолчанию · ▶ Ctrl+P"
        } else {
            "▶ Играть: Ctrl+P"
        };
        ui.painter_at(rect).text(
            rect.left_top() + egui::vec2(8.0, 8.0),
            egui::Align2::LEFT_TOP,
            t(hint),
            egui::FontId::proportional(13.0),
            egui::Color32::from_white_alpha(170),
        );
    }

    fn draw_view(&mut self, kind: ViewKind, size: [u32; 2]) -> Result<&wgpu::TextureView> {
        #[cfg(test)]
        assert!(self.breaks != Some("draw"), "broken while it is drawn");
        // Billboards face the camera of the view being drawn.
        let camera = self.view_camera(kind);
        // LOD Groups: the levels this view's camera does not show go.
        let lod_hidden = if self.effects.components().lod_groups.is_empty() {
            std::collections::BTreeSet::new()
        } else {
            let worlds = &self.effect_worlds;
            self.effects
                .lod_hidden(&camera, |id| worlds.get(&id).copied())
        };
        let filtered = self.batches.without(&lod_hidden);
        let batches: Vec<_> = self.batches.drawn(&filtered).collect();
        // The Scene view through the editor's own camera.
        let authoring =
            kind == ViewKind::Scene && !(self.camera_view && self.main_camera.is_some());
        let target = match kind {
            ViewKind::Scene => &mut self.targets.0,
            ViewKind::Game => &mut self.targets.1,
        };
        // Effects face this view's camera; the Game view sees through the
        // main camera (Flare Layer, Skybox).
        let through = match kind {
            ViewKind::Game => self.main_camera_node,
            ViewKind::Scene if self.camera_view && self.main_camera.is_some() => {
                self.main_camera_node
            }
            ViewKind::Scene => None,
        };
        self.effects.set_view_camera(through);
        self.effects.set_image_sizes(self.effect_textures.sizes());
        let (effects, worlds, textures) =
            (&self.effects, &self.effect_worlds, &self.effect_textures);
        let frame = self.renderer.effects_mut();
        frame.clear();
        if authoring && self.grid {
            let mut grid = axiom_render::effects::GridDraw::default();
            if !self.sky {
                // Light lines stand out much more on the dark background.
                grid.minor[3] = 0.035;
                grid.major[3] = 0.11;
            }
            frame.grid = Some(grid);
        }
        // Behind the scene: the main camera's sky or colour. The Scene view
        // shows the sky whatever the camera clears to, like Unity's, unless
        // it is switched off.
        // Things reflect what the game shows in both windows.
        let around = axiom_game::effects::surroundings(
            effects,
            textures,
            self.main_camera_node,
            self.background,
        );
        self.renderer.set_surroundings(around);
        let background = match (authoring, self.sky) {
            (true, true) => None,
            (true, false) => Some(axiom_render::scene3d::DEFAULT_BACKGROUND),
            (false, _) => self.background,
        };
        match background {
            Some(color) => self.renderer.set_background(color)?,
            None => {
                let sky = effects.sky(self.main_camera_node, |path| textures.get(path));
                self.renderer.effects_mut().sky = Some(sky);
            }
        }
        let game = self.preview.as_ref().map(|preview| preview.runtime.game());
        self.texts.prepare(
            &mut self.renderer,
            &effects.components().text_meshes,
            |id| worlds.get(&id).copied(),
            |id| game.and_then(|game| game.text_mesh(id)),
        )?;
        effects.fill_with_texts(
            self.renderer.effects_mut(),
            &camera,
            |id| worlds.get(&id).copied(),
            |path| textures.get(path),
            |id| self.texts.batch(id),
        );
        if let Some(game) = game {
            debug_lines(
                self.renderer.effects_mut(),
                game.debug_lines(),
                &camera,
                size[1] as f32,
            );
        }
        self.particles.fill(
            self.renderer.effects_mut(),
            Vec3::from_array(camera.eye),
            |path| textures.get(path),
        );
        // The Game view: Video Players on the camera's planes, UI
        // Documents over everything.
        if kind == ViewKind::Game || self.shows_interface {
            let aspect = size[0].max(1) as f32 / size[1].max(1) as f32;
            if let Ok(view_projection) = camera.view_projection(aspect) {
                let videos = &self.videos;
                // Like in a built game; nothing is shown before Play.
                let game = self.preview.as_ref().map(|preview| preview.runtime.game());
                let shown = |id| game.is_some_and(|game| game.shows_video(id));
                self.effects.fill_video_planes(
                    self.renderer.effects_mut(),
                    view_projection.inverse(),
                    aspect,
                    |id| videos.plane(id).filter(|_| shown(id)),
                );
            }
            if let Some(snapshot) = &self.canvas_scene {
                let game = self.preview.as_ref().map(|preview| preview.runtime.game());
                let worlds = &self.worlds;
                let screen = [size[0] as f32, size[1] as f32];
                let mut still = None;
                let (components, layout, widgets) =
                    match game.and_then(|game| game.ui_components().map(|c| (game, c))) {
                        Some((game, components)) => (components, game.ui_layout(), game.widgets()),
                        None => {
                            // Stopped: the authored values, with fills and
                            // handles placed like Unity's edit mode.
                            let widgets =
                                axiom_game::ui_widgets::WidgetRuntime::new(&snapshot.components);
                            let known = snapshot.layout.take();
                            let layout = match known {
                                Some((of, layout)) if of == screen => layout,
                                _ => axiom_game::ui_text::layout_of(
                                    self.canvas.root(),
                                    &snapshot.components,
                                    &snapshot.nodes,
                                    screen,
                                ),
                            };
                            let still = still.insert((layout, widgets));
                            (&snapshot.components, &still.0, &still.1)
                        }
                    };
                let world = |id: u32| match game {
                    Some(game) => game.node_world(id),
                    None => worlds.get(&id).copied(),
                };
                self.canvas.draw(
                    &mut self.renderer,
                    &axiom_game::ui_canvas::CanvasScene {
                        components,
                        layout,
                        widgets,
                        world: &world,
                        stamp: game.and_then(|game| game.ui_stamp()),
                        touched: &|since| game.and_then(|game| game.ui_touched(since)),
                    },
                )?;
                if let Some((layout, _)) = still {
                    snapshot.layout.set(Some((screen, layout)));
                }
            }
            if !self.ui_documents.is_empty() {
                let game = self.preview.as_ref().map(|preview| preview.runtime.game());
                let worlds = &self.worlds;
                self.ui_documents.draw(
                    &mut self.renderer,
                    size,
                    self.ui_pointer,
                    |id| game.and_then(|game| game.ui_document(id)),
                    |id| match game {
                        Some(game) => game.shows_ui_document(id),
                        None => worlds.contains_key(&id),
                    },
                )?;
            }
        }
        // Volumes around this view's camera change the post-processing.
        let volumes = &self.effects.components().volumes;
        if !volumes.is_empty() {
            let post = axiom_game::effects::volume_post(
                self.base_post,
                volumes,
                |id| worlds.get(&id).copied(),
                Vec3::from_array(camera.eye),
            );
            self.renderer.set_post_settings(post)?;
        }
        // The editor's own camera shows it where it stands.
        self.renderer
            .set_front_view((!authoring).then(|| self.front_fov.unwrap_or(camera.fov_degrees)));
        self.renderer.render_to(target, size, &batches, &camera)?;
        // The profiler shows the Game view while playing, else the Scene.
        if (kind == ViewKind::Game) == self.preview.is_some() {
            self.last_stats = self.renderer.stats();
        }
        Ok(target.as_ref().expect("rendered target").view())
    }
}

impl Viewport {
    /// The tile brush: with a Tilemap's brush on and its object selected,
    /// presses and drags in the Scene view paint (or erase) the cells
    /// under the pointer, one undo step per stroke. Returns whether the
    /// brush has the pointer (no selection clicks then).
    fn tile_brush(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &gizmo::View,
        session: &mut ProjectSession,
    ) -> bool {
        let brush = session
            .tile_brush()
            .filter(|brush| session.selection().contains(&brush.id));
        let Some(brush) = brush else {
            if self.tile_stroke.take().is_some() {
                session.end_edit_group();
            }
            return false;
        };
        let (pressed, down, alt) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
                input.modifiers.alt,
            )
        });
        let (grid_object, grid) = self.effects.tilemap_grid(brush.id);
        let world = self
            .worlds
            .get(&grid_object.unwrap_or(brush.id))
            .copied()
            .unwrap_or(Mat4::IDENTITY);
        let pointer = response.hover_pos().or_else(|| {
            self.tile_stroke
                .is_some()
                .then(|| ui.input(|input| input.pointer.latest_pos()))
                .flatten()
        });
        let rect = view.rect;
        let cell_at = |point: egui::Pos2| {
            let uv = Vec2::new(
                (point.x - rect.min.x) / rect.width(),
                (point.y - rect.min.y) / rect.height(),
            );
            tile_cell(view.view_projection, uv, world, &grid)
        };
        // The cell under the pointer, outlined.
        if let Some([x, y]) = pointer.and_then(cell_at) {
            let corners = axiom_game::effects::tile_corners(&grid, [0.5, 0.5], x, y)
                .map(|corner| view.screen(world.transform_point3(corner)));
            if let [Some(a), Some(b), Some(c), Some(d)] = corners {
                let color = if brush.erase {
                    egui::Color32::from_rgb(255, 110, 90)
                } else {
                    egui::Color32::from_rgb(120, 220, 255)
                };
                ui.painter_at(rect).add(egui::Shape::closed_line(
                    vec![a, b, c, d],
                    egui::Stroke::new(2.0_f32, color),
                ));
            }
        }
        let origin = ui.input(|input| input.pointer.press_origin());
        if pressed && response.hovered() && !alt && self.tool != Tool::Hand {
            session.begin_edit_group();
            self.tile_stroke = origin.or(pointer);
        }
        // Every cell along the pointer's path since the last frame (slow
        // frames must not leave gaps).
        if let (Some(last), Some(now)) = (self.tile_stroke, pointer) {
            let steps = ((now - last).length() / 3.0).ceil().clamp(1.0, 400.0) as usize;
            let mut cells: Vec<[i32; 2]> = Vec::new();
            for step in 0..=steps {
                let point = last + (now - last) * (step as f32 / steps as f32);
                if let Some(cell) = cell_at(point) {
                    if cells.last() != Some(&cell) && !cells.contains(&cell) {
                        cells.push(cell);
                    }
                }
            }
            self.tile_stroke = Some(now);
            if !cells.is_empty() {
                if let Err(error) = session.paint_tiles(brush.id, &cells, brush.erase) {
                    self.notice = error.to_string();
                }
            }
        }
        if self.tile_stroke.is_some() && !down {
            session.end_edit_group();
            self.tile_stroke = None;
        }
        response.hovered() && !alt
    }

    /// The camera a view is drawn with.
    fn view_camera(&self, kind: ViewKind) -> Camera3d {
        let editor = self.orbit.camera();
        let main = self.main_camera.unwrap_or(editor);
        match kind {
            ViewKind::Scene if self.camera_view && self.main_camera.is_some() => main,
            ViewKind::Scene => editor,
            ViewKind::Game => self
                .preview
                .as_ref()
                .map(|preview| preview.camera)
                .or(self.game_camera)
                .unwrap_or(main),
        }
    }

    /// One profiler sample per editor frame (plain data, no JSON).
    fn record_frame(&mut self, session: &mut ProjectSession) {
        let now = Instant::now();
        let Some(previous) = self.frame_clock.replace(now) else {
            return;
        };
        let (game_ms, ticks) = std::mem::take(&mut self.last_game);
        let stats = self.last_stats;
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        session.profiler_mut().record(crate::profiler::FrameSample {
            frame_ms: now.duration_since(previous).as_secs_f32() * 1000.0,
            game_ms,
            ticks,
            playing: self.preview.is_some(),
            submitted: count(stats.submitted),
            visible: count(stats.visible),
            draw_calls: count(stats.draw_calls),
            shadow_draw_calls: count(stats.shadow_draw_calls),
            cull_ms: stats.cull_ms as f32,
            encode_ms: stats.encode_submit_ms as f32,
            gpu_ms: stats.gpu_pass_ms.map(|ms| ms as f32),
            particles: count(self.particles.count()),
        });
    }

    /// Edit mode: keep the particle systems in step with the project and
    /// simulate the selected ones (and those under a selected object), like
    /// Unity; the others stay empty. Returns whether any is running.
    /// Show the clip open in the Animation window. Returns whether it plays.
    fn show_animation(&mut self, session: &mut ProjectSession) -> bool {
        let playing = session.animation_tick();
        if self.pose_version != session.pose_version() && self.preview.is_none() {
            self.pose_version = session.pose_version();
            self.edit_animation = None;
            if let Err(error) = self.rebuild(session) {
                self.error = error.to_string();
            }
        }
        playing
    }

    /// Play the Animator clip the inspector previews (Edit mode). Returns
    /// whether the view changes and needs another frame.
    fn edit_animators(&mut self, session: &ProjectSession) -> bool {
        if self.preview.is_some() {
            // The running game animates; the preview starts again after Stop.
            self.edit_animation = None;
            return false;
        }
        let Some((root, clip)) = session.animator_preview() else {
            if self.edit_animation.take().is_some() {
                if let Err(error) = self.rebuild(session) {
                    self.error = error.to_string();
                }
            }
            return false;
        };
        let revision = session.revision();
        let current = self
            .edit_animation
            .as_ref()
            .filter(|edit| edit.root == root && edit.clip == clip);
        if current.is_none_or(|edit| edit.revision != revision) {
            // (Re)build for the current hierarchy; an edit keeps the time.
            let time = current
                .and_then(|edit| edit.animators.status(root))
                .map_or(0.0, |status| status.time);
            self.edit_animation = None;
            let result = (|| -> Result<EditAnimation> {
                let project = session.project();
                let mut settings = project
                    .animators
                    .components
                    .get(&root)
                    .cloned()
                    .ok_or_else(|| Error("the object has no Animator".into()))?;
                // The preview loops the clip from its start.
                settings.looping = true;
                settings.play_on_start = false;
                let mut clips = BTreeMap::new();
                for path in &settings.clips {
                    let clip = session.clip(path);
                    let clip = clip.map_err(|error| Error(format!("{path}: {error}")))?;
                    clips.insert(path.clone(), clip);
                }
                let avatars = project.load_avatars(session.root())?;
                let scene = project.validated_scene()?;
                let mut animators = axiom_game::animators::SceneAnimators::with_avatars(
                    scene.document(),
                    &BTreeMap::from([(root, settings)]),
                    &clips,
                    &avatars,
                )?;
                animators.preview(root, Some(clip))?;
                animators.seek(root, time);
                Ok(EditAnimation {
                    root,
                    clip,
                    revision,
                    animators,
                    clock: Instant::now(),
                })
            })();
            match result {
                Ok(edit) => self.edit_animation = Some(edit),
                Err(error) => {
                    self.notice = format!("Предпросмотр анимации: {error}");
                    return false;
                }
            }
        } else if let Some(edit) = &mut self.edit_animation {
            let now = Instant::now();
            let dt = now.duration_since(edit.clock).as_secs_f32().min(0.1);
            edit.clock = now;
            edit.animators.advance(dt);
        }
        if let Err(error) = self.rebuild(session) {
            self.error = error.to_string();
        }
        true
    }

    /// Keep the effects in step with the project and load projector
    /// images. In edit mode trails follow the selected objects (and those
    /// under them) and Visual Effects play, like Unity; while playing,
    /// `advance_preview` runs them. Returns whether a frame is needed.
    fn edit_effects(&mut self, session: &mut ProjectSession) -> bool {
        let now = Instant::now();
        let dt = now
            .duration_since(self.effect_clock)
            .as_secs_f32()
            .min(0.25);
        self.effect_clock = now;
        // Going through every effect of a big scene is for its changes;
        // image files that were missing are looked for twice a second.
        let scene = (session.document_generation(), session.revision());
        let changed = self.effects_of.is_none_or(|(known, _)| known != scene);
        if changed {
            if let Err(error) = self.effects.sync(&session.shown_project().effects) {
                self.error = error.to_string();
                return false;
            }
            let project = session.shown_project();
            if !project.effects.tilemaps.is_empty() || !project.effects.sorting_groups.is_empty() {
                self.effects.set_parents(project.parents());
            }
            let inactive = project.inactive_objects();
            self.effects_shown = project
                .effects
                .objects()
                .into_iter()
                .filter(|id| !inactive.contains(id))
                .collect();
        }
        if changed
            || self
                .effects_of
                .is_none_or(|(_, at)| now.duration_since(at) > Duration::from_millis(500))
        {
            self.effects_of = Some((scene, now));
            for message in self.effect_textures.sync(
                &mut self.renderer,
                session.root(),
                self.effects.components(),
                axiom_game::particles::images(
                    session.shown_project().particles.components.values(),
                ),
            ) {
                session.log(LogLevel::Warning, "effects", message, None, None);
            }
        }
        if self.preview.is_some() || self.effects.is_empty() {
            if self.preview.is_none() {
                self.effect_worlds.clear();
            }
            return false;
        }
        if std::mem::replace(&mut self.effect_restarts, session.particle_restarts())
            != session.particle_restarts()
        {
            self.effects.restart();
        }
        let project = session.project();
        let selection = session.selection();
        let trails: Vec<u32> = project
            .effects
            .trails
            .keys()
            .copied()
            .filter(|&id| selected_or_under(project, selection, id))
            .collect();
        self.effects
            .restart_where(|id| project.effects.trails.contains_key(&id) && !trails.contains(&id));
        self.effect_worlds.clear();
        for &id in &self.effects_shown {
            if let Some(&matrix) = self.worlds.get(&id) {
                self.effect_worlds.insert(id, matrix);
            }
        }
        let worlds = &self.effect_worlds;
        let running =
            |id: u32| project.effects.visual_effects.contains_key(&id) || trails.contains(&id);
        self.effects
            .update(dt, |id| worlds.get(&id).copied(), running);
        self.effects
            .visual_effect_steps(|id| worlds.get(&id).copied(), &mut self.effect_steps);
        if let Err(error) = self.renderer.step_visual_effects(dt, &self.effect_steps) {
            self.error = error.to_string();
        }
        !self.effect_steps.is_empty() || !trails.is_empty()
    }

    fn edit_particles(&mut self, session: &ProjectSession) -> bool {
        let now = Instant::now();
        let dt = now.duration_since(self.particle_clock).as_secs_f32();
        self.particle_clock = now;
        if self.preview.is_some() {
            return false;
        }
        let project = session.project();
        if let Err(error) = self.particles.sync(&project.particles.components) {
            self.error = error.to_string();
            return false;
        }
        if self.particles.is_empty() {
            return false;
        }
        if std::mem::replace(&mut self.particle_restarts, session.particle_restarts())
            != session.particle_restarts()
        {
            self.particles.restart();
        }
        let selection = session.selection();
        let active = |id: u32| {
            let mut current = Some(id);
            let mut steps = 0;
            while let Some(node) = current {
                if selection.contains(&node) {
                    return true;
                }
                steps += 1;
                if steps > 64 {
                    break;
                }
                current = project
                    .scene
                    .nodes
                    .iter()
                    .find(|item| item.id == node)
                    .and_then(|item| item.parent);
            }
            false
        };
        let ids: Vec<u32> = self.particles.ids().collect();
        let running: Vec<u32> = ids.iter().copied().filter(|&id| active(id)).collect();
        self.particles.restart_where(|id| !running.contains(&id));
        let worlds = &self.worlds;
        self.edit_time += dt;
        self.particles.set_forces(
            self.effects
                .external_forces(|id| worlds.get(&id).copied(), self.edit_time),
        );
        self.particles.update(
            dt,
            |id| worlds.get(&id).copied(),
            |id| running.contains(&id),
        );
        !running.is_empty()
    }
}

/// World matrices of the nodes an Animator moves (and their children).
fn animated_worlds(
    scene: &axiom_scene::Scene,
    local: impl Fn(u32) -> Option<Mat4>,
) -> BTreeMap<u32, Mat4> {
    let mut moved: BTreeMap<u32, Mat4> = BTreeMap::new();
    let mut all: BTreeMap<u32, Mat4> = BTreeMap::new();
    // Parents precede their children in a scene document.
    for (node, authored) in scene.iter() {
        let parent = node.parent.and_then(|parent| all.get(&parent).copied());
        let parent_moved = node
            .parent
            .is_some_and(|parent| moved.contains_key(&parent));
        let world = match (local(node.id), parent) {
            (Some(local), Some(parent)) => Some(parent * local),
            (None, Some(parent)) if parent_moved => {
                Some(parent * node.transform.matrix().unwrap_or(Mat4::IDENTITY))
            }
            _ => None,
        };
        if let Some(world) = world {
            moved.insert(node.id, world);
        }
        all.insert(node.id, world.unwrap_or(*authored));
    }
    moved
}

/// The Tilemap cell under viewport point `uv` (0..1), on the grid's
/// plane through `world`.
fn tile_cell(
    view_projection: Mat4,
    uv: Vec2,
    world: Mat4,
    grid: &axiom_game::effects::GridSettings,
) -> Option<[i32; 2]> {
    let inverse = view_projection.inverse();
    let ndc = Vec2::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = inverse.project_point3(ndc.extend(0.0));
    let far = inverse.project_point3(ndc.extend(1.0));
    let direction = (far - near).normalize_or_zero();
    let origin = world.w_axis.truncate();
    let normal = world
        .transform_vector3(grid.swizzle(Vec3::Z))
        .normalize_or_zero();
    let facing = direction.dot(normal);
    if facing.abs() < 1e-5 || normal == Vec3::ZERO {
        return None;
    }
    let distance = (origin - near).dot(normal) / facing;
    if !(0.0..=100_000.0).contains(&distance) {
        return None;
    }
    let local = world
        .inverse()
        .transform_point3(near + direction * distance);
    let [x, y, _] = grid.cell_of(local);
    Some([x, y])
}

/// Particle icon at a Particle System object.
/// The marker icon of an effect component.
fn effect_icon(kind: axiom_project::EffectKind) -> &'static str {
    use axiom_project::EffectKind;
    match kind {
        EffectKind::Halo => "halo",
        EffectKind::LensFlare => "flare",
        EffectKind::Line => "line",
        EffectKind::Trail => "trail",
        EffectKind::Projector => "projector",
        EffectKind::VisualEffect => "vfx",
        EffectKind::Billboard => "billboard",
        EffectKind::SpriteShape => "sprite_shape",
        EffectKind::SpriteMask => "sprite_mask",
        EffectKind::ForceField => "force_field",
        EffectKind::WindZone => "wind_zone",
        EffectKind::Grid => "grid",
        EffectKind::Volume => "volume",
        EffectKind::Terrain => "terrain",
        EffectKind::Tilemap => "tilemap",
        EffectKind::TilemapRenderer => "tilemap_renderer",
        EffectKind::Video => "video",
        EffectKind::Director => "director",
        EffectKind::UiDocument => "ui_document",
        EffectKind::FlareLayer => "flare",
        EffectKind::LodGroup => "lod",
        EffectKind::LightAnchor => "anchor",
        EffectKind::LightProbeGroup => "light_probe",
        EffectKind::LightProbeProxyVolume => "volume",
        EffectKind::OcclusionArea => "occlusion",
        EffectKind::OcclusionPortal => "portal",
        EffectKind::ReflectionProbe => "reflection",
        EffectKind::Skybox => "sky",
        EffectKind::SortingGroup => "sorting",
        EffectKind::SpriteRenderer => "sprite",
        EffectKind::StreamingController => "streaming",
        EffectKind::DecalProjector => "projector",
        EffectKind::CanvasRenderer => "canvas",
        EffectKind::TextMesh => "ui_text",
    }
}

/// World matrices after the project's constraints (empty without any).
fn constrained_worlds(
    project: &axiom_project::Project,
    scene: &axiom_scene::Scene,
    animated: &BTreeMap<u32, Mat4>,
) -> BTreeMap<u32, Mat4> {
    if project.constraints.is_empty() {
        return BTreeMap::new();
    }
    let nodes: Vec<(u32, Option<u32>, Mat4)> = scene
        .iter()
        .map(|(node, world)| {
            (
                node.id,
                node.parent,
                animated.get(&node.id).copied().unwrap_or(*world),
            )
        })
        .collect();
    let index: BTreeMap<u32, usize> = nodes
        .iter()
        .enumerate()
        .map(|(at, (id, _, _))| (*id, at))
        .collect();
    let ids: Vec<u32> = nodes.iter().map(|node| node.0).collect();
    let parents: Vec<Option<usize>> = nodes
        .iter()
        .map(|node| node.1.and_then(|parent| index.get(&parent).copied()))
        .collect();
    let mut worlds: Vec<Mat4> = nodes.iter().map(|node| node.2).collect();
    let locals: Vec<Mat4> = (0..nodes.len())
        .map(|at| match parents[at] {
            Some(parent) => worlds[parent].inverse() * worlds[at],
            None => worlds[at],
        })
        .collect();
    axiom_game::constraints::apply(
        &project.game_constraints(),
        &ids,
        &parents,
        &|at| locals[at],
        &|_| true,
        &mut worlds,
    );
    ids.into_iter().zip(worlds).collect()
}

/// Whether `id` or one of its parents is selected.
fn selected_or_under(project: &axiom_project::Project, selection: &[u32], id: u32) -> bool {
    let mut current = Some(id);
    let mut steps = 0;
    while let Some(node) = current {
        if selection.contains(&node) {
            return true;
        }
        steps += 1;
        if steps > 64 {
            break;
        }
        current = project
            .scene
            .nodes
            .iter()
            .find(|item| item.id == node)
            .and_then(|item| item.parent);
    }
    false
}

fn draw_effect_marker(
    painter: &egui::Painter,
    view: &gizmo::View,
    matrix: Mat4,
    icon: &str,
    selected: bool,
) {
    let Some(center) = view.screen(matrix.w_axis.truncate()) else {
        return;
    };
    let at = center + egui::vec2(14.0, -14.0);
    if selected {
        painter.circle_filled(
            at,
            12.0,
            egui::Color32::from_rgba_unmultiplied(150, 170, 255, 60),
        );
    }
    crate::wasm_widgets::paint_icon(
        painter,
        egui::Rect::from_center_size(at, egui::vec2(18.0, 18.0)),
        icon,
        &egui::Visuals::dark(),
    );
}

/// The selected projector's frustum (or box), like Unity's gizmo.
fn draw_projector_frustum(
    painter: &egui::Painter,
    view: &gizmo::View,
    matrix: Mat4,
    projector: &axiom_project::ProjectorSettings,
) {
    let inverse = axiom_render::effects::projector_matrix(
        matrix,
        (!projector.orthographic).then_some(projector.fov),
        projector.size,
        projector.aspect,
        projector.near,
        projector.far,
    )
    .inverse();
    let corner = |x: f32, y: f32, z: f32| inverse.project_point3(Vec3::new(x, y, z));
    let near = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| corner(x, y, 0.0));
    let far = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| corner(x, y, 1.0));
    let stroke = egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(200, 170, 240));
    let segment = |a: Vec3, b: Vec3| {
        if let (Some(a), Some(b)) = (view.screen(a), view.screen(b)) {
            painter.line_segment([a, b], stroke);
        }
    };
    for index in 0..4 {
        let next = (index + 1) % 4;
        segment(near[index], near[next]);
        segment(far[index], far[next]);
        segment(near[index], far[index]);
    }
}

fn draw_particles_marker(
    painter: &egui::Painter,
    view: &gizmo::View,
    matrix: Mat4,
    selected: bool,
) {
    let Some(center) = view.screen(matrix.w_axis.truncate()) else {
        return;
    };
    let at = center + egui::vec2(-14.0, -14.0);
    if selected {
        painter.circle_filled(
            at,
            12.0,
            egui::Color32::from_rgba_unmultiplied(250, 190, 90, 60),
        );
    }
    crate::wasm_widgets::paint_icon(
        painter,
        egui::Rect::from_center_size(at, egui::vec2(18.0, 18.0)),
        "particles",
        &egui::Visuals::dark(),
    );
}

fn parent_world(worlds: &BTreeMap<u32, Mat4>, session: &ProjectSession, id: u32) -> Mat4 {
    session
        .project()
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .and_then(|node| node.parent)
        .and_then(|parent| worlds.get(&parent).copied())
        .unwrap_or(Mat4::IDENTITY)
}

/// A local matrix as a scene transform (angles, per-axis scale).
fn decompose(local: Mat4) -> axiom_scene::Transform {
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    let [x, y, z] = axiom_scene::angles(rotation);
    axiom_scene::Transform {
        translation: translation.to_array(),
        rotation: [x, y, z],
        scale: scale.to_array(),
    }
}

/// Centre of the view axes indicator.
fn axes_origin(rect: egui::Rect) -> egui::Pos2 {
    rect.right_top() + egui::vec2(-52.0, 56.0)
}

/// A camera is an editor-only icon and frustum, never a mesh.
/// Light icon at the object, and when selected its reach: parallel rays
/// for the sun, range circles for a point light, a cone for a spot light.
fn draw_light_marker(
    painter: &egui::Painter,
    view: &gizmo::View,
    matrix: Mat4,
    light: axiom_project::LightSettings,
    selected: bool,
) {
    use axiom_project::LightKind;
    let origin = matrix.w_axis.truncate();
    let Some(center) = view.screen(origin) else {
        return;
    };
    let color = egui::Color32::from_rgb(
        (light.color[0] * 255.0) as u8,
        (light.color[1] * 255.0) as u8,
        (light.color[2] * 255.0) as u8,
    );
    let icon = match light.kind {
        LightKind::Directional => "directional_light",
        LightKind::Point => "point_light",
        LightKind::Spot => "spot_light",
    };
    if selected {
        painter.circle_filled(
            center,
            15.0,
            egui::Color32::from_rgba_unmultiplied(250, 220, 90, 60),
        );
    }
    crate::wasm_widgets::paint_icon(
        painter,
        egui::Rect::from_center_size(center, egui::vec2(22.0, 22.0)),
        icon,
        &egui::Visuals::dark(),
    );
    // The light's own colour as a small swatch.
    painter.circle_filled(center + egui::vec2(9.0, 9.0), 3.5, color);
    if !selected {
        return;
    }
    let stroke = egui::Stroke::new(1.4_f32, egui::Color32::from_rgb(250, 220, 90));
    let forward = (-matrix.z_axis.truncate()).normalize_or_zero();
    let right = matrix.x_axis.truncate().normalize_or_zero();
    let up = matrix.y_axis.truncate().normalize_or_zero();
    let line = |a: Vec3, b: Vec3| {
        if let (Some(a), Some(b)) = (view.screen(a), view.screen(b)) {
            painter.line_segment([a, b], stroke);
        }
    };
    let circle = |center: Vec3, u: Vec3, v: Vec3, radius: f32| {
        let point = |step: usize| {
            let angle = step as f32 / 32.0 * std::f32::consts::TAU;
            center + (u * angle.cos() + v * angle.sin()) * radius
        };
        for step in 0..32 {
            line(point(step), point(step + 1));
        }
    };
    match light.kind {
        LightKind::Directional => {
            for (du, dv) in [
                (0.0, 0.0),
                (0.35, 0.0),
                (-0.35, 0.0),
                (0.0, 0.35),
                (0.0, -0.35),
            ] {
                let start = origin + right * du + up * dv;
                line(start, start + forward * 2.0);
            }
            circle(origin, right, up, 0.35);
        }
        LightKind::Point => {
            let range = light.range;
            circle(origin, Vec3::X, Vec3::Y, range);
            circle(origin, Vec3::X, Vec3::Z, range);
            circle(origin, Vec3::Y, Vec3::Z, range);
        }
        LightKind::Spot => {
            let half = (light.spot_angle / 2.0).to_radians();
            let end = origin + forward * light.range;
            let radius = light.range * half.tan();
            circle(end, right, up, radius);
            for (u, v) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                line(origin, end + (right * u + up * v) * radius);
            }
        }
    }
}

/// Speaker icon at an Audio Source; when selected, its 3D range.
fn draw_sound_marker(
    painter: &egui::Painter,
    view: &gizmo::View,
    matrix: Mat4,
    range: Option<f32>,
    selected: bool,
) {
    let origin = matrix.w_axis.truncate();
    let Some(center) = view.screen(origin) else {
        return;
    };
    // Beside a mesh or light icon rather than on top of it.
    let at = center + egui::vec2(14.0, -14.0);
    if selected {
        painter.circle_filled(
            at,
            12.0,
            egui::Color32::from_rgba_unmultiplied(120, 200, 230, 60),
        );
    }
    crate::wasm_widgets::paint_icon(
        painter,
        egui::Rect::from_center_size(at, egui::vec2(18.0, 18.0)),
        "speaker",
        &egui::Visuals::dark(),
    );
    let (true, Some(range)) = (selected, range) else {
        return;
    };
    let stroke = egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(120, 200, 230));
    for (u, v) in [(Vec3::X, Vec3::Z), (Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z)] {
        let point = |step: usize| {
            let angle = step as f32 / 40.0 * std::f32::consts::TAU;
            origin + (u * angle.cos() + v * angle.sin()) * range
        };
        for step in 0..40 {
            if let (Some(a), Some(b)) = (view.screen(point(step)), view.screen(point(step + 1))) {
                painter.line_segment([a, b], stroke);
            }
        }
    }
}

fn draw_camera_marker(
    painter: &egui::Painter,
    rect: egui::Rect,
    vp: Mat4,
    camera: Camera3d,
    selected: bool,
) {
    let eye = Vec3::from_array(camera.eye);
    let Some(uv) = project(vp, eye) else {
        return;
    };
    let screen = |uv: Vec2| rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height());
    let center = screen(uv);
    let color = if selected {
        egui::Color32::YELLOW
    } else {
        egui::Color32::LIGHT_BLUE
    };
    let stroke = egui::Stroke::new(1.5_f32, color);
    painter.rect_stroke(
        egui::Rect::from_center_size(center, egui::vec2(17.0, 12.0)),
        2.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            center + egui::vec2(8.0, -4.0),
            center + egui::vec2(14.0, -7.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(14.0, -7.0),
            center + egui::vec2(14.0, 7.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(14.0, 7.0),
            center + egui::vec2(8.0, 4.0),
        ],
        stroke,
    );
    if selected {
        let forward = (Vec3::from_array(camera.target) - eye).normalize();
        let [right, up] = camera.axes();
        let height = camera.half_height(2.0);
        let target = eye + forward * 2.0;
        let corners = [
            target + up * height - right * height * 1.6,
            target + up * height + right * height * 1.6,
            target - up * height + right * height * 1.6,
            target - up * height - right * height * 1.6,
        ];
        for i in 0..4 {
            if let Some(a) = project(vp, corners[i]) {
                painter.line_segment([center, screen(a)], stroke);
                if let Some(b) = project(vp, corners[(i + 1) % 4]) {
                    painter.line_segment([screen(a), screen(b)], stroke);
                }
            }
        }
    }
}

/// Editor-only bounds outline: no change to materials or saved transforms.
fn draw_selection(
    painter: &egui::Painter,
    rect: egui::Rect,
    vp: Mat4,
    model: Mat4,
    bounds: Bounds,
) {
    let corners: [Option<egui::Pos2>; 8] = std::array::from_fn(|index| {
        let p = Vec3::new(
            if index & 1 == 0 {
                bounds.min.x
            } else {
                bounds.max.x
            },
            if index & 2 == 0 {
                bounds.min.y
            } else {
                bounds.max.y
            },
            if index & 4 == 0 {
                bounds.min.z
            } else {
                bounds.max.z
            },
        );
        let uv = project(vp, model.transform_point3(p))?;
        Some(rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height()))
    });
    let stroke = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(240, 162, 55));
    for (index, start) in corners.iter().enumerate() {
        for axis in [1, 2, 4] {
            if index & axis == 0 {
                if let (Some(a), Some(b)) = (*start, corners[index | axis]) {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
    }
}

/// What the views draw: the instances of every mesh and whose they are.
#[derive(Default)]
struct DrawBatches {
    /// By mesh handle: instances and, as many, their objects.
    meshes: BTreeMap<u32, (Vec<Instance3d>, Vec<u32>)>,
}

impl DrawBatches {
    fn push(&mut self, mesh: u32, node: u32, instance: Instance3d) {
        let (instances, nodes) = self.meshes.entry(mesh).or_default();
        instances.push(instance);
        nodes.push(node);
    }

    /// Empty for the next frame; the memory is kept.
    fn clear(&mut self) {
        // Meshes of the last frame are likely those of the next.
        self.meshes.retain(|_, (instances, nodes)| {
            let used = !instances.is_empty();
            instances.clear();
            nodes.clear();
            used
        });
    }

    /// Empty, the meshes may be gone.
    fn forget(&mut self) {
        self.meshes.clear();
    }

    /// The meshes with an object of `hidden` among theirs: their other
    /// instances.
    fn without(&self, hidden: &std::collections::BTreeSet<u32>) -> BTreeMap<u32, Vec<Instance3d>> {
        if hidden.is_empty() {
            return BTreeMap::new();
        }
        self.meshes
            .iter()
            .filter(|(_, (_, nodes))| nodes.iter().any(|node| hidden.contains(node)))
            .map(|(&mesh, (instances, nodes))| {
                let kept = instances.iter().zip(nodes);
                let kept = kept.filter(|(_, node)| !hidden.contains(node));
                (mesh, kept.map(|(instance, _)| *instance).collect())
            })
            .collect()
    }

    /// Every mesh with its instances, those of `filtered` instead of its own.
    fn drawn<'a>(
        &'a self,
        filtered: &'a BTreeMap<u32, Vec<Instance3d>>,
    ) -> impl Iterator<Item = (u32, &'a [Instance3d])> {
        // One without instances may be gone from the graphics card.
        let used = self.meshes.iter().filter(|(_, (list, _))| !list.is_empty());
        used.map(|(&mesh, (instances, _))| {
            let shown = filtered.get(&mesh).unwrap_or(instances);
            (mesh, shown.as_slice())
        })
    }
}

/// Lines scripts draw while testing (`ctx.draw_line`), as thick on the
/// screen near and far; what stands before them hides them.
fn debug_lines(
    frame: &mut axiom_render::effects::EffectFrame,
    lines: &[axiom_game::DebugLine],
    camera: &Camera3d,
    height: f32,
) {
    use axiom_render::effects::{shape, EffectBlend};
    const PIXELS: f32 = 2.0;
    /// Pieces of all lines together: long ones pass near the camera.
    const PIECES: usize = 16_000;
    let eye = Vec3::from_array(camera.eye);
    let pixel = 2.0 * (camera.fov_degrees.to_radians() * 0.5).tan() / height.max(1.0);
    let most = (PIECES / lines.len().max(1)).clamp(1, 16);
    for line in lines {
        let (from, to) = (Vec3::from_array(line.from), Vec3::from_array(line.to));
        let near = (eye - from).length().min((eye - to).length()).max(0.1);
        let pieces = (from.distance(to) / near).ceil().clamp(1.0, most as f32) as usize;
        let [r, g, b] = line.color.map(|part| part.clamp(0.0, 1.0).powf(2.2));
        let points = (0..pieces + 1).map(|index| {
            let point = from.lerp(to, index as f32 / pieces as f32);
            let away = point.distance(eye);
            // A little toward the eye, or a line on a floor would sink in it.
            let point = point.lerp(eye, 0.002);
            (point, away * pixel * PIXELS, [r, g, b, 1.0])
        });
        frame.ribbon(EffectBlend::Alpha, eye, points, shape::SOLID);
    }
}

/// Tab, the arrows and Escape are the game's while its view has the focus:
/// egui would move the focus to another widget with them, or drop it.
fn keep_game_keys(ui: &egui::Ui, game: egui::Id) {
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            game,
            egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            },
        );
    });
}

/// Outlines of the screen-space UI rectangles over the game view while it
/// is edited, the selected ones highlighted. A running game shows none.
fn ui_outlines(ui: &egui::Ui, rect: egui::Rect, session: &ProjectSession, playing: bool) {
    let project = session.shown_project();
    if playing || project.ui.canvases.is_empty() {
        return;
    }
    let ppp = ui.ctx().pixels_per_point();
    let screen = [rect.width() * ppp, rect.height() * ppp];
    let layout = project.ui_layout_in(session.root(), screen);
    let painter = ui.painter_at(rect);
    let selection = session.selection();
    let to_view = |corner: [f32; 2]| rect.min + egui::vec2(corner[0], corner[1]) / ppp;
    let mut selected = Vec::new();
    let rects = layout.rects.values();
    for item in rects.filter(|item| !project.scaffold.contains(&item.node)) {
        let Some(corners) = item.screen else {
            continue;
        };
        let points: Vec<egui::Pos2> = corners.iter().map(|corner| to_view(*corner)).collect();
        if selection.contains(&item.node) {
            selected.push((item.node, points));
            continue;
        }
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(70)),
        ));
    }
    for (node, points) in selected {
        let color = egui::Color32::from_rgb(255, 170, 60);
        let top_left = points[3];
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(2.0_f32, color),
        ));
        if let Some(name) = project
            .scene
            .nodes
            .iter()
            .find(|object| object.id == node)
            .map(|object| object.name.as_str())
        {
            painter.text(
                top_left + egui::vec2(3.0, 2.0),
                egui::Align2::LEFT_TOP,
                name,
                egui::FontId::proportional(11.0),
                color,
            );
        }
    }
}

/// The topmost element of an interface at a point of the view.
fn element_at(
    ui: &egui::Ui,
    rect: egui::Rect,
    session: &ProjectSession,
    point: egui::Pos2,
) -> Option<u32> {
    let project = session.shown_project();
    if project.ui.canvases.is_empty() {
        return None;
    }
    let ppp = ui.ctx().pixels_per_point();
    let screen = [rect.width() * ppp, rect.height() * ppp];
    let layout = project.ui_layout_in(session.root(), screen);
    let at = (point - rect.min) * ppp;
    // Children are drawn over their parents, later ones over earlier ones.
    let nodes = project.scene.nodes.iter().rev();
    let mut found = None;
    let mut deepest = 0;
    let parents = project.parents();
    for node in nodes.filter(|node| !project.scaffold.contains(&node.id)) {
        let corners = layout.rects.get(&node.id).and_then(|item| item.screen);
        let Some(corners) = corners else {
            continue;
        };
        let side = |i: usize| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            (b[0] - a[0]) * (at.y - a[1]) - (b[1] - a[1]) * (at.x - a[0])
        };
        let sides = [side(0), side(1), side(2), side(3)];
        if !(sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)) {
            continue;
        }
        let above = |id: &u32| parents.get(id).copied();
        let depth = std::iter::successors(above(&node.id), above)
            .take(256)
            .count()
            + 1;
        if depth > deepest {
            (found, deepest) = (Some(node.id), depth);
        }
    }
    found
}

/// Where the running game has every authored object (world matrices).
fn game_worlds(session: &ProjectSession, game: &axiom_game::Game) -> BTreeMap<u32, Mat4> {
    let ids: Vec<u32> = session
        .project()
        .scene
        .nodes
        .iter()
        .map(|node| node.id)
        .collect();
    game.node_worlds(ids).into_iter().collect()
}

/// Where the running game has the selected objects, as local transforms
/// (the authored values where the game has not moved them, so unmoved
/// objects show their exact numbers).
fn live_transforms(
    session: &ProjectSession,
    game: &axiom_game::Game,
) -> BTreeMap<u32, axiom_scene::Transform> {
    let project = session.project();
    let mut live = BTreeMap::new();
    for &id in session.selection().iter().take(64) {
        let Some(node) = project.scene.nodes.iter().find(|node| node.id == id) else {
            continue;
        };
        let Some(world) = game.node_world(id) else {
            continue;
        };
        let parent = match node.parent {
            Some(parent) => match game.node_world(parent) {
                Some(matrix) => matrix,
                None => continue,
            },
            None => Mat4::IDENTITY,
        };
        let local = parent.inverse() * world;
        if !local.is_finite() {
            continue;
        }
        let authored = node.transform.matrix().unwrap_or(Mat4::NAN);
        if local.abs_diff_eq(authored, 1e-4) {
            live.insert(id, node.transform);
            continue;
        }
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        let [x, y, z] = axiom_scene::angles(rotation);
        live.insert(
            id,
            // `+ 0.0` turns −0 into 0 so the Inspector does not show "-0".
            axiom_scene::Transform {
                translation: translation.to_array().map(|v| v + 0.0),
                rotation: [x, y, z].map(|v| v + 0.0),
                scale: scale.to_array().map(|v| v + 0.0),
            },
        );
    }
    live
}

/// The project's Canvas objects at one revision.
struct CanvasSnapshot {
    revision: u64,
    components: axiom_game::ui::UiComponents,
    nodes: Vec<axiom_game::ui::UiNode>,
    /// The layout of the scene that does not run, for a screen of this size.
    layout: std::cell::Cell<Option<([f32; 2], axiom_game::ui::UiLayout)>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_project_key_name_maps_to_an_egui_input() {
        for name in axiom_project::KEY_NAMES {
            // The runtime makes presses of the wheel.
            let mouse = name.starts_with("Mouse") || name.starts_with("Wheel");
            assert!(
                mouse || axiom_game::desktop::key_code(name).is_some(),
                "{name}"
            );
        }
        assert_eq!(egui_key("W"), Some(egui::Key::W));
    }

    #[test]
    fn the_window_tells_keys_apart() {
        use winit::keyboard::KeyCode;
        let context = egui::Context::default();
        assert!(PhysicalKeys::take(&context).is_none());
        let put = |key| {
            context.data_mut(|data| {
                let keys = data.get_temp_mut_or_default::<PhysicalKeys>(PhysicalKeys::id());
                keys.put(key);
            })
        };
        put(Some((KeyCode::ShiftRight, true)));
        put(Some((KeyCode::Numpad7, true)));
        put(Some((KeyCode::Numpad7, false)));
        let keys = GameKeys {
            physical: PhysicalKeys::take(&context),
            ..Default::default()
        };
        let input = egui::InputState::default();
        let held = |name: &str| key_held(&input, &keys, name, false);
        assert!(held("RightShift") && !held("Shift"));
        // A tap between two frames counts.
        assert!(held("Numpad7") && !held("7"));
        put(None);
        let keys = PhysicalKeys::take(&context).unwrap();
        assert_eq!(keys.changed, [(KeyCode::ShiftRight, false)]);
        assert!(keys.held.is_empty());
    }

    /// Files that are gone do not take the scene with them: it opens, is
    /// changed, saved and played, and is whole again once they are back.
    #[test]
    fn a_scene_that_lost_files_opens() {
        let root = std::env::temp_dir().join(format!("axiom-lost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        let files = [
            (
                "Go.rhai",
                "fn fields() { #{ speed: 1.0 } } fn update(ctx) { ctx.x += 1.0; }",
            ),
            (
                "Tri.obj",
                "v 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvn 0 0 1\nf 1/1/1 2/1/1 3/1/1\n",
            ),
            (
                "Tri.json",
                r#"{"mesh":"Tri.obj","texture":"dot.ppm","tint":[1,1,1,1]}"#,
            ),
            ("paint.ppm", "P6 1 1 255 abc"),
            ("dot.ppm", "P6 1 1 255 abc"),
        ];
        files.iter().for_each(|(name, text)| write(name, text));
        let mut session = ProjectSession::new(&root).unwrap();
        for _ in 0..3 {
            session.add_cube().unwrap();
        }
        let ids: Vec<u32> = (session.project().scene.nodes.iter())
            .map(|node| node.id)
            .collect();
        let mut project = session.project().clone();
        project = project
            .stage_script(ids[0], Some("Go.rhai".into()))
            .unwrap();
        let list = project.scripts.get_mut(&ids[0]).unwrap();
        list[0]
            .fields
            .insert("speed".into(), serde_json::json!(7.5));
        for (at, mesh) in [(1, "Tri.json"), (2, "__axiom_builtin__/cube.json")] {
            project.scene.nodes[at].asset = Some(mesh.into());
            let looks = &mut project.visual.materials;
            looks.insert(mesh.into(), Default::default());
        }
        let paint = axiom_assets::surfaces::SurfaceMaterial {
            albedo: Some("paint.ppm".into()),
            tint: [0.0, 1.0, 0.0, 1.0],
            ..Default::default()
        };
        project.surfaces.materials.insert("Paint".into(), paint);
        project.surfaces.assignments.insert(ids[2], "Paint".into());
        let file = root.join("Main.ascene");
        let assets = project.validate_assets(&root).unwrap();
        project.save(&file, &assets).unwrap();

        for name in ["Go.rhai", "Tri.json", "paint.ppm"] {
            std::fs::remove_file(root.join(name)).unwrap();
        }
        session.open(&file, &root).unwrap();
        let told: Vec<String> = session.console().map(|entry| entry.text.clone()).collect();
        for name in ["Go.rhai", "Tri.json", "paint.ppm"] {
            assert!(told.iter().any(|text| text.contains(name)), "{told:?}");
        }
        // What it knew stays: nothing is taken out by saving.
        session.add_cube().unwrap();
        session.save().unwrap();
        session.open(&file, &root).unwrap();
        let kept = session.project();
        assert_eq!(kept.scripts, project.scripts);
        assert_eq!(kept.scene.nodes[1].asset.as_deref(), Some("Tri.json"));
        assert_eq!(kept.surfaces, project.surfaces);
        // Nothing else may get lost.
        let mut worse = kept.clone();
        worse = worse
            .stage_script(ids[1], Some("Never.rhai".into()))
            .unwrap();
        let error = session.check(&worse).unwrap_err();
        assert!(error.0.contains("Never.rhai"), "{error}");
        // A game goes on without.
        session.prepare_play().unwrap();
        let input = axiom_project::ProjectSettings::default();
        let input = input.compile_input().unwrap();
        let shown = session.shown_project();
        let mut game = shown.start_project_game(&root, &input).unwrap();
        game.advance(1.0 / 60.0).unwrap();
        assert!(shown.scripts.is_empty() && shown.scene.nodes[1].asset.is_none());
        session.open(&file, &root).unwrap();

        if let Ok(context) = pollster::block_on(GpuContext::headless()) {
            let mut viewport = Viewport::new(&context, wgpu::TextureFormat::Rgba8Unorm).unwrap();
            viewport.sync(&session);
            assert_eq!(viewport.error, "");
            assert!(!viewport.notice.is_empty());
            let there = |viewport: &Viewport, id: u32| {
                let mut objects = viewport.objects.iter();
                objects.any(|(own, ..)| *own == id)
            };
            // It can be picked, and what lost its picture has its colour.
            assert!(ids.iter().all(|id| there(&viewport, *id)));
            assert_eq!(viewport.node_surfaces[&ids[2]].1, [0.0, 1.0, 0.0, 1.0]);
            files.iter().for_each(|(name, text)| write(name, text));
            session.open(&file, &root).unwrap();
            viewport.sync(&session);
            assert_eq!(
                (viewport.error.as_str(), viewport.notice.as_str()),
                ("", "")
            );
        } else {
            eprintln!("no GPU adapter; the view is skipped");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A model imported again is shown again where it was placed: its size,
    /// its shape and its picture.
    #[test]
    fn a_placed_model_is_shown_as_imported_last() {
        use crate::authoring::{models, prefabs};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let root = root.canonicalize().unwrap();
        let picture = |red: u8| {
            let mut bytes = b"P6 1 1 255 ".to_vec();
            bytes.extend([red, 0, 0]);
            std::fs::write(root.join("Models/skin.ppm"), bytes).unwrap();
        };
        let model = |height: f32| {
            let text = format!(
                "mtllib box.mtl\nv 0 0 0\nv 1 0 0\nv 0 {height} 0\nvt 0 0\nusemtl a\nf 1/1 2/1 3/1\n"
            );
            std::fs::write(root.join("Models/box.obj"), text).unwrap();
        };
        std::fs::write(root.join("Models/box.mtl"), "newmtl a\nmap_Kd skin.ppm\n").unwrap();
        picture(10);
        model(1.0);
        let mut session = ProjectSession::new(&root).unwrap();
        models::import(&mut session, "Models/box.obj").unwrap();
        prefabs::instantiate(&mut session, "Models/box.aprefab", None, None).unwrap();
        let file = root.join("Scenes.ascene");
        session.save_new(&file).unwrap();
        let mut viewport = Viewport::new(&context, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        let shown = |viewport: &mut Viewport, session: &ProjectSession| {
            viewport.sync(session);
            assert_eq!(viewport.error, "");
            let nodes = session.project().scene.nodes.iter();
            let mut paths = nodes.filter_map(|node| node.asset.clone());
            let path = paths.next().unwrap();
            let asset = viewport.assets.asset(session.root(), &path).unwrap();
            let high = asset.mesh.vertices.iter().map(|v| v.position[1]);
            let pixel = asset.texture.pixels().unwrap().rgba[0];
            (high.fold(0.0f32, f32::max), pixel)
        };
        let (high, red) = shown(&mut viewport, &session);
        assert!((high - 1.0).abs() < 1e-4 && red == 10, "{high} {red}");
        // Nothing of the scene is changed, and it has nothing to save.
        let revision = session.revision();
        model(2.0);
        picture(200);
        models::reimport(&mut session, "Models/box.obj").unwrap();
        assert!(session.revision() != revision && !session.is_dirty());
        let (high, red) = shown(&mut viewport, &session);
        assert!((high - 2.0).abs() < 1e-4 && red == 200, "{high} {red}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A model with bones is where they have it, not where its mesh was made.
    #[test]
    fn models_with_bones_are_framed_as_they_stand() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-framed-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/skin.gltf");
        std::fs::copy(source, root.join("Models/skin.gltf")).unwrap();
        use crate::authoring::{models, prefabs};
        let mut session = ProjectSession::new(&root).unwrap();
        let prefab = models::prefab_for(&mut session, "Models/skin.gltf").unwrap();
        let id = prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let mut view = Viewport::new(&context, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        view.sync(&session);
        let (node, joint) = {
            let slot = view.skins.values().next().expect("a mesh with bones");
            (slot.mesh.node, slot.mesh.joints[0])
        };
        let framed = |view: &mut Viewport, session: &ProjectSession| {
            view.sync(session);
            view.frame(session, &[id]);
            let there = view.glide.expect("it goes there").1;
            let worlds = view.worlds.clone();
            let slot = &view.skins[&node];
            let (low, high) = slot
                .mesh
                .posed_bounds(|id| worlds.get(&id).copied())
                .unwrap();
            assert!(
                (there.target - (low + high) * 0.5).length() < 0.01,
                "{:?}",
                there.target
            );
            assert!(there.distance > (high - low).length() * 0.5);
            high
        };
        let before = framed(&mut view, &session);
        // The bones go up; the object of the mesh stays.
        let nodes = &session.project().scene.nodes;
        let node = nodes.iter().find(|node| node.id == joint).unwrap().clone();
        let mut there = node.transform;
        there.translation[1] += 5.0;
        session.edit_node(joint, node.name, there).unwrap();
        let after = framed(&mut view, &session);
        assert!(after.y > before.y + 1.0, "{before} {after}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Wherever a game breaks down with a panic, it ends with an error in the
    /// Console; the scene with its changes stays, and can be played again.
    #[test]
    fn a_game_that_panics_ends_alone() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-panics-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        session.add_cube().unwrap();
        assert!(session.is_dirty());
        let nodes = session.project().scene.nodes.len();
        let mut view = Viewport::new(&context, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        let errors = |session: &ProjectSession| {
            let lines = session.console();
            lines.filter(|line| line.level == LogLevel::Error).count()
        };
        for place in ["start", "tick", "draw"] {
            view.breaks = Some(place);
            let played = view.play(&mut session, PlayCommand::Play);
            assert_eq!(played.is_err(), place == "start");
            if place != "start" {
                std::thread::sleep(std::time::Duration::from_millis(20));
                let done = view.tick(&mut session);
                assert_eq!(done.is_err(), place == "tick", "{done:?}");
            }
            if place == "draw" {
                assert!(view.render_view(ViewKind::Game, [32, 32]).is_err());
                assert!(view.tick(&mut session).is_err());
            }
            assert!(view.play_state() == PlayState::Stopped, "{place}");
            // The tab that asked for the start tells of it itself.
            assert_eq!(errors(&session), usize::from(place != "start"), "{place}");
            let told = session
                .console()
                .any(|line| line.text.contains("остановила игру: broken"));
            assert_eq!(told, place != "start");
            assert!(session.is_dirty());
            assert_eq!(session.project().scene.nodes.len(), nodes);
            view.breaks = None;
            assert!(view.render_view(ViewKind::Scene, [32, 32]).is_ok());
            view.play(&mut session, PlayCommand::Play).unwrap();
            view.tick(&mut session).unwrap();
            assert!(view.render_view(ViewKind::Game, [32, 32]).is_ok());
            view.play(&mut session, PlayCommand::Stop).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn orbit_is_bounded_and_valid() {
        let mut orbit = Orbit::default();
        orbit.rotate(1e5, 1e5);
        orbit.zoom(1e5);
        orbit.pan(500.0, 100.0, 400.0);
        assert!(orbit.camera().view_projection(1.7).is_ok());
        assert_eq!(provider().unwrap().info().role, SCENE_ROLE);
    }

    #[test]
    fn look_keeps_the_eye_and_framing_centres_the_target() {
        let mut orbit = Orbit::default();
        let eye = orbit.eye();
        orbit.look(120.0, -40.0);
        assert!(
            orbit.eye().distance(eye) < 1e-3,
            "look must not move the eye"
        );
        let forward = orbit.forward();
        orbit.translate(forward * 2.0);
        assert!((orbit.eye() - eye - forward * 2.0).length() < 1e-3);
        orbit.frame(Vec3::new(3.0, 1.0, -2.0), 1.0);
        assert_eq!(orbit.target, Vec3::new(3.0, 1.0, -2.0));
        assert!(orbit.distance > 1.0 && orbit.distance < 10.0);
        orbit.align(Vec3::X);
        assert!(orbit.forward().dot(-Vec3::X) > 0.99);
        orbit.align(Vec3::Y);
        assert!(orbit.forward().dot(-Vec3::Y) > 0.99);
        orbit.align(-Vec3::Z);
        assert!(orbit.forward().dot(Vec3::Z) > 0.99);
        assert_eq!(
            axes_origin(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0)
            )),
            egui::pos2(748.0, 56.0)
        );
    }

    /// A knight (an empty root with meshes under it), a lamp, an empty
    /// object and an element of the interface.
    #[test]
    fn objects_are_framed_with_all_under_them() {
        use axiom_scene::{Document, Node, Scene, Transform};
        let node = |id: u32, parent: Option<u32>| Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform::default(),
            asset: None,
        };
        let parents = [
            (1, None),
            (2, Some(1)),
            (3, Some(2)),
            (4, None),
            (5, None),
            (6, None),
        ];
        let nodes = parents.map(|(id, parent)| node(id, parent)).to_vec();
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut project =
            axiom_project::Project::from_scene(Path::new("."), &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 4, 5, 6]);
        project.ui.rect_transforms.insert(6, Default::default());
        let at = |x: f32, y: f32| Mat4::from_translation(Vec3::new(x, y, 0.0));
        let tall = at(5.0, 1.0) * Mat4::from_scale(Vec3::new(1.0, 2.0, 1.0));
        let shapes = [
            (2, at(90.0, 0.0), Bounds::CUBE),
            (3, tall, Bounds::CUBE),
            (
                4,
                at(0.0, 3.0) * Mat4::from_scale(Vec3::splat(0.6)),
                Bounds::CUBE,
            ),
        ];
        let worlds = BTreeMap::from([(5, at(-7.0, 0.0)), (6, at(0.0, 0.0))]);
        let sphere = |ids: &[u32]| sphere_of(&project, ids, &shapes, &worlds);
        // Its icons far away do not count beside a mesh.
        let (center, radius) = sphere(&[1]).unwrap();
        assert!(center.distance(Vec3::new(5.0, 1.0, 0.0)) < 1e-5, "{center}");
        assert!((radius - 6.0_f32.sqrt() / 2.0).abs() < 1e-5, "{radius}");
        assert_eq!(sphere(&[4]).unwrap(), (Vec3::Y * 3.0, 1.0));
        assert_eq!(sphere(&[5]).unwrap(), (Vec3::X * -7.0, 1.0));
        assert_eq!(sphere(&[6]), None);
        assert_eq!(sphere(&[]), None);
        let (_, both) = sphere(&[1, 3]).unwrap();
        assert!((both - radius).abs() < 1e-5);
    }

    #[test]
    fn the_view_glides_the_short_way() {
        let from = Orbit {
            yaw: 6.2,
            ..Orbit::default()
        };
        let mut to = Orbit {
            yaw: 0.1,
            ..Orbit::default()
        };
        to.frame(Vec3::X * 10.0, 1.0);
        let half = from.toward(to, 0.5);
        assert!((half.target.x - 5.0).abs() < 1e-4);
        assert!((half.yaw - 6.29).abs() < 0.02, "{}", half.yaw);
        assert!(half.distance < from.distance && half.distance > to.distance);
        let end = from.toward(to, 1.5);
        assert!(end.eye().distance(to.eye()) < 1e-3);
        assert!(from.toward(to, 0.0).eye().distance(from.eye()) < 1e-3);
    }

    /// The pixels of a 200×200 picture, 1024 bytes a row.
    fn read_target(context: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
        let device = context.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 1024 * 200,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024),
                    rows_per_image: Some(200),
                },
            },
            wgpu::Extent3d {
                width: 200,
                height: 200,
                depth_or_array_layers: 1,
            },
        );
        context.queue().submit(Some(encoder.finish()));
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::Maintain::Wait);
        let bytes = buffer.slice(..).get_mapped_range().to_vec();
        bytes
    }

    /// A font of the project replaces the built-in one once it is read; a
    /// picture that is named later takes the place of the one before it.
    #[test]
    #[allow(clippy::type_complexity)]
    fn fonts_and_pictures_named_by_scripts_are_read_off_the_frame() {
        use axiom_game::ui::{layout, UiComponentKind, UiComponents, UiNode};
        use axiom_game::ui_canvas::{CanvasPainter, CanvasScene};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let root = std::env::temp_dir().join(format!("axiom-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let bytes = egui::FontDefinitions::default();
        let mono = &bytes.font_data["Hack"].font;
        std::fs::write(root.join("Mono.ttf"), mono).unwrap();
        std::fs::write(root.join("Bad.ttf"), "not a font").unwrap();
        for (name, color) in [("a.png", [255, 0, 0, 255]), ("b.png", [0, 255, 0, 255])] {
            let picture = image::RgbaImage::from_pixel(2, 2, image::Rgba(color));
            picture.save(root.join(name)).unwrap();
        }
        let mut components = UiComponents::default();
        for (id, kind) in [
            (1, UiComponentKind::Canvas),
            (2, UiComponentKind::Text),
            (3, UiComponentKind::Image),
        ] {
            components.set(id, kind, Some(None)).unwrap();
        }
        components.texts.get_mut(&2).unwrap().text = "iiii".into();
        components.images.get_mut(&3).unwrap().sprite = "a.png".into();
        let nodes = [(1, None), (2, Some(1)), (3, Some(1))].map(|(node, parent)| UiNode {
            node,
            parent,
            alive: true,
        });
        let widgets = axiom_game::ui_widgets::WidgetRuntime::new(&components);
        let mut painter = CanvasPainter::default();
        painter.set_root(&root);
        // How wide the text is, the picture's texture, and what went wrong.
        let mut draw = |components: &UiComponents| {
            let layout = layout(components, &nodes, [400.0, 300.0]);
            let scene = CanvasScene {
                components,
                layout: &layout,
                widgets: &widgets,
                world: &|_| None,
                stamp: None,
                touched: &|_| None,
            };
            renderer.effects_mut().clear();
            painter.draw(&mut renderer, &scene).unwrap();
            let batches = renderer.effects_mut().screen_layers[0].batches();
            let across = batches[0].vertices.iter().map(|vertex| vertex.position[0]);
            let wide = across.clone().fold(f32::MIN, f32::max) - across.fold(f32::MAX, f32::min);
            let picture = batches.last().unwrap().texture;
            (wide, picture, painter.take_errors())
        };
        let mut until =
            |components: &UiComponents,
             wanted: &dyn Fn(&(f32, Option<u32>, Vec<String>)) -> bool| {
                for _ in 0..500 {
                    let seen = draw(components);
                    if wanted(&seen) {
                        return seen;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                panic!("never came");
            };
        let (narrow, first, errors) = until(&components, &|_| true);
        assert!(first.is_some() && errors.is_empty());
        components.texts.get_mut(&2).unwrap().font = "Mono.ttf".into();
        components.images.get_mut(&3).unwrap().sprite = "b.png".into();
        // Nothing is empty meanwhile.
        let (_, meanwhile, _) = until(&components, &|_| true);
        assert!(meanwhile.is_some());
        until(&components, &|(wide, picture, _)| {
            *wide > narrow * 1.3 && *picture != first
        });
        components.texts.get_mut(&2).unwrap().font = "Bad.ttf".into();
        components.images.get_mut(&3).unwrap().sprite = "none.png".into();
        let mut told = String::new();
        for wanted in ["Bad.ttf: not a TTF or OTF font", "the picture none.png"] {
            if !told.contains(wanted) {
                let (_, _, errors) = until(&components, &|(_, _, errors)| !errors.is_empty());
                told += &errors.join("\n");
            }
        }
        assert!(told.contains("Bad.ttf: not a TTF or OTF font"), "{told}");
        assert!(told.contains("the picture none.png"), "{told}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An interface that stays as it is is drawn from what was painted, and
    /// painted again for every kind of change.
    #[test]
    fn a_canvas_is_painted_again_only_when_it_changes() {
        use axiom_game::ui::{layout, UiComponentKind, UiComponents, UiNode};
        use axiom_game::ui_canvas::{CanvasPainter, CanvasScene};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let mut components = UiComponents::default();
        for (id, kind) in [
            (1, UiComponentKind::Canvas),
            (2, UiComponentKind::RectTransform),
            (2, UiComponentKind::Text),
        ] {
            components.set(id, kind, Some(None)).unwrap();
        }
        components.texts.get_mut(&2).unwrap().text = "Score".into();
        let nodes = [(1, None), (2, Some(1))].map(|(node, parent)| UiNode {
            node,
            parent,
            alive: true,
        });
        let mut widgets = axiom_game::ui_widgets::WidgetRuntime::new(&components);
        let mut kept = CanvasPainter::default();
        let mut draw = |components: &UiComponents,
                        widgets: &axiom_game::ui_widgets::WidgetRuntime,
                        at: Vec3| {
            let layout = layout(components, &nodes, [400.0, 300.0]);
            let world = |_| Some(Mat4::from_translation(at));
            let scene = CanvasScene {
                components,
                layout: &layout,
                widgets,
                world: &world,
                stamp: None,
                touched: &|_| None,
            };
            // The same picture as from a painter that has kept nothing.
            let mut shot = |painter: &mut CanvasPainter| {
                renderer.effects_mut().clear();
                painter.draw(&mut renderer, &scene).unwrap();
                let frame = renderer.effects_mut();
                let screen = frame
                    .screen_layers
                    .iter()
                    .flat_map(|layer| layer.batches())
                    .flat_map(|batch| batch.vertices);
                let world = frame
                    .sprites
                    .iter()
                    .flat_map(|batch| batch.vertices.clone());
                (screen.collect::<Vec<_>>(), world.collect::<Vec<_>>())
            };
            let (first, again) = (shot(&mut kept), shot(&mut kept));
            assert_eq!(first, again);
            let fresh = shot(&mut CanvasPainter::default());
            assert_eq!(first.0.len(), fresh.0.len());
            assert_eq!(first.1.len(), fresh.1.len());
            first
        };
        let score = draw(&components, &widgets, Vec3::ZERO);
        assert_eq!(score.0.len(), 5 * 6);
        widgets.texts.insert(2, "Score 10".into());
        assert_eq!(draw(&components, &widgets, Vec3::ZERO).0.len(), 7 * 6);
        components.texts.get_mut(&2).unwrap().color = [1.0, 0.0, 0.0, 1.0];
        let red = draw(&components, &widgets, Vec3::ZERO);
        assert_eq!(red.0[0].color, [1.0, 0.0, 0.0, 1.0]);
        let canvas = components.canvases.get_mut(&1).unwrap();
        canvas.render_mode = axiom_game::ui::RenderMode::WorldSpace;
        let here = draw(&components, &widgets, Vec3::ZERO);
        let there = draw(&components, &widgets, Vec3::X);
        assert_eq!(there.1[0].position[0], here.1[0].position[0] + 1.0);
    }

    #[test]
    fn script_lines_go_behind_walls_and_keep_their_width() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 10.0],
            target: [0.0; 3],
            fov_degrees: 45.0,
            ..Default::default()
        };
        let line = |from: [f32; 3], to: [f32; 3]| axiom_game::DebugLine {
            from,
            to,
            color: [1.0, 0.0, 0.0],
            until: 0.0,
        };
        // How many rows of a column of the picture are red.
        let wall = [Instance3d {
            model: Mat4::from_scale(Vec3::new(20.0, 20.0, 0.1)).to_cols_array_2d(),
            color: [0.3, 0.3, 0.3, 1.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let mut red = |z: f32| {
            let lines = [line([-90.0, 0.03, z], [90.0, 0.03, z])];
            let frame = renderer.effects_mut();
            frame.clear();
            debug_lines(frame, &lines, &camera, 200.0);
            let mut target = None;
            renderer
                .render_to(&mut target, [200, 200], &[(0, &wall)], &camera)
                .unwrap();
            let texture = target.as_ref().unwrap().texture();
            let pixels = read_target(&context, texture);
            (0..200)
                .filter(|row| {
                    let at = row * 1024 + 100 * 4;
                    pixels[at] > 150 && pixels[at + 1] < 80
                })
                .count()
        };
        let (near, on) = (red(8.0), red(0.05));
        assert!(
            (1..=3).contains(&near) && (1..=3).contains(&on),
            "{near} {on}"
        );
        assert_eq!(red(-5.0), 0, "behind the wall");
        // Thousands of them stay within what a frame can hold.
        let many = vec![line([0.0; 3], [0.0, 0.0, 20.0]); 4096];
        let mut frame = axiom_render::effects::EffectFrame::default();
        debug_lines(&mut frame, &many, &camera, 200.0);
        assert!(frame.validate().is_ok());
        assert!(frame.alpha.len() >= many.len() * 6, "every line is there");
    }

    #[test]
    fn hidden_levels_stay_hidden_while_objects_come_and_go() {
        let mut batches = DrawBatches::default();
        let shown = |batches: &DrawBatches, hidden: &[u32]| {
            let hidden = hidden.iter().copied().collect();
            let filtered = batches.without(&hidden);
            let mut ids: Vec<u32> = batches
                .drawn(&filtered)
                .flat_map(|(_, instances)| instances)
                .map(|instance| instance.color[0] as u32)
                .collect();
            ids.sort_unstable();
            ids
        };
        // Frames of a game: object 2 is switched off and on again.
        for frame in 0..1000 {
            batches.clear();
            for node in 1..=5u32 {
                if node == 2 && (300..600).contains(&frame) {
                    continue;
                }
                let instance = Instance3d {
                    model: Mat4::IDENTITY.to_cols_array_2d(),
                    color: [node as f32, 0.0, 0.0, 1.0],
                    values: [0.0; 4],
                    glow: [0.0; 4],
                };
                batches.push(node % 2, node, instance);
            }
            if [0, 299, 300, 599, 600, 999].contains(&frame) {
                let on = (300..600).contains(&frame);
                let all: Vec<u32> = (1..=5).filter(|&node| !(on && node == 2)).collect();
                assert_eq!(shown(&batches, &[]), all);
                let rest: Vec<u32> = all
                    .into_iter()
                    .filter(|node| ![3, 4].contains(node))
                    .collect();
                assert_eq!(shown(&batches, &[3, 4]), rest, "frame {frame}");
            }
        }
        // The lists do not grow with the frames.
        let nodes: usize = batches.meshes.values().map(|(_, nodes)| nodes.len()).sum();
        assert_eq!(nodes, 5);
        batches.forget();
        assert!(shown(&batches, &[]).is_empty());
    }

    #[test]
    fn the_game_reads_places_of_keys_and_the_wheel_with_any_modifier() {
        use egui::{Event, Key, Modifiers};
        let context = egui::Context::default();
        let mut keys = GameKeys::default();
        let mut frame = |events: Vec<Event>, focused: bool| {
            let mut heard = (Vec::new(), 0.0, false);
            let input = egui::RawInput {
                events,
                focused,
                ..Default::default()
            };
            let _ = context.run(input, |ctx| {
                heard = ctx.input(|input| {
                    let changed = keys.follow(input);
                    let held = key_held(input, &keys, "1", false);
                    (changed, wheel_lines(input, 1.0), held)
                });
            });
            heard
        };
        let key = |key, physical, pressed| Event::Key {
            key,
            physical_key: Some(physical),
            pressed,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        // Shift+1 on an English keyboard and Shift+4 on a Russian one.
        let pressed = vec![
            key(Key::Exclamationmark, Key::Num1, true),
            key(Key::Semicolon, Key::Num4, true),
        ];
        let (changed, _, held) = frame(pressed, true);
        assert_eq!(changed, [(Key::Num1, true), (Key::Num4, true)]);
        assert!(held, "actions read the same");
        // Shift goes first: the key repeats and is released as another.
        let (changed, _, _) = frame(vec![key(Key::Num1, Key::Num1, true)], true);
        assert!(changed.is_empty(), "{changed:?}");
        let (changed, _, held) = frame(vec![key(Key::Num1, Key::Num1, false)], true);
        assert_eq!(changed, [(Key::Num1, false)]);
        assert!(!held);
        let (changed, _, _) = frame(vec![], false);
        assert_eq!(changed, [(Key::Num4, false)], "nothing stays held");
        for modifiers in [
            Modifiers::NONE,
            Modifiers::SHIFT,
            Modifiers::CTRL,
            Modifiers::ALT,
        ] {
            let wheel = |x, y| Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(x, y),
                modifiers,
            };
            assert_eq!(frame(vec![wheel(0.0, -2.0)], true).1, -2.0, "{modifiers:?}");
            let sideways = frame(vec![wheel(1.0, 0.0)], true).1;
            assert_eq!(sideways, if modifiers.shift { 1.0 } else { 0.0 });
        }
    }

    #[test]
    fn tab_and_arrows_stay_with_the_focused_game() {
        // Between two buttons, like the game between the dock's separators.
        // Returns the keys the game heard and whether it kept the focus.
        let run = |keep: bool| {
            let context = egui::Context::default();
            let mut heard = Vec::new();
            let mut focused = true;
            use egui::Key;
            let keys = [
                None,
                None,
                Some(Key::Tab),
                Some(Key::ArrowDown),
                Some(Key::ArrowLeft),
                Some(Key::Escape),
                None,
            ];
            for (frame, key) in keys.into_iter().enumerate() {
                let event = |key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                };
                let input = egui::RawInput {
                    events: key.map(event).into_iter().collect(),
                    ..Default::default()
                };
                let _ = context.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let _ = ui.button("before");
                        let game = ui.allocate_response(
                            egui::vec2(100.0, 100.0),
                            egui::Sense::click_and_drag(),
                        );
                        if frame == 0 {
                            game.request_focus();
                        }
                        if keep {
                            keep_game_keys(ui, game.id);
                        }
                        focused = game.has_focus();
                        if focused {
                            heard.extend(ui.input(|input| {
                                input.keys_down.iter().copied().collect::<Vec<_>>()
                            }));
                        }
                        let _ = ui.button("after");
                    });
                });
            }
            (
                heard.contains(&Key::Tab),
                heard.contains(&Key::ArrowLeft),
                focused,
            )
        };
        assert_eq!(run(false), (false, false, false), "egui takes them");
        assert_eq!(run(true), (true, true, true));
    }

    #[test]
    fn a_running_game_has_no_outlines_over_its_interface() {
        use crate::object_catalog::ObjectType;
        let root = std::env::temp_dir().join(format!("axiom-outlines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let request = crate::object_catalog::AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        session.add_object(request, ObjectType::Canvas).unwrap();
        let shapes = |playing: bool| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            };
            let context = egui::Context::default();
            let output = context.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| ui_outlines(ui, ui.max_rect(), &session, playing));
            });
            let lines = output.shapes.iter();
            lines
                .filter(|shape| matches!(shape.shape, egui::Shape::Path(_)))
                .count()
        };
        assert!(shapes(false) > 0, "while editing");
        assert_eq!(shapes(true), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A scene with more images than a renderer keeps goes on, and there is
    /// still room for the fonts of its texts.
    #[test]
    fn images_over_the_limit_are_left_out_with_one_warning() {
        use axiom_game::effects::{
            EffectComponents, EffectTextures, SpriteRendererSettings, MAX_EFFECT_IMAGES,
        };
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let root = std::env::temp_dir().join(format!("axiom-images-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut components = EffectComponents::default();
        for id in 1..=MAX_EFFECT_IMAGES as u32 + 20 {
            let image = format!("{id}.ppm");
            std::fs::write(root.join(&image), "P3 1 1 255 255 0 0").unwrap();
            let sprite = SpriteRendererSettings {
                image,
                ..Default::default()
            };
            components.sprite_renderers.insert(id, sprite);
        }
        components.text_meshes.insert(1, Default::default());
        let mut textures = EffectTextures::default();
        let messages = textures.sync(&mut renderer, &root, &components, []);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].starts_with("20 images"), "{messages:?}");
        assert!(textures
            .sync(&mut renderer, &root, &components, [])
            .is_empty());
        let mut texts = axiom_game::text_mesh::TextMeshPainter::default();
        let world = |_| Some(Mat4::IDENTITY);
        texts
            .prepare(&mut renderer, &components.text_meshes, world, |_| None)
            .unwrap();
        let batch = texts.batch(1).unwrap();
        renderer.effects_mut().sprites.push(batch);
        renderer
            .render_to(&mut None, [16, 16], &[], &Camera3d::default())
            .unwrap();
        // With fewer images the ones left out come back.
        components.sprite_renderers.retain(|id, _| *id > 20);
        assert!(textures
            .sync(&mut renderer, &root, &components, [])
            .is_empty());
        assert_eq!(textures.sizes().len(), MAX_EFFECT_IMAGES);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
