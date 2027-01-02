//! Authoring host contracts. Project data is independent of its UI provider.
mod animation;
mod controller;
mod prefab_mode;
#[cfg(test)]
mod prefab_tests;
pub use prefab_mode::{Keep, PrefabRequest, PrefabState};
#[cfg(test)]
mod together;

use crate::object_catalog::{AddRequest, DeleteRequest, ObjectType};
use crate::plugins::{OptionalProvider, PluginSettings};
use crate::system_builder::BuilderDriver;
use crate::system_scene::SceneDriver;
pub use animation::{AnimationView, KeyAction, KeyPlace};
use axiom_core::{
    Application, Composition, Error, Plugin, PluginContext, Provider, Requirement, Result, RoleInfo,
};
use axiom_game::BodySpec;
use axiom_project::{CameraSettings, DeletionImpact, ObjectClip, PasteTarget, Project};
use axiom_scene::{Node, Transform};
use std::path::{Path, PathBuf};

pub const UI_ROLE: &str = "ui";
pub const UI_REVISION: u32 = 1;
pub const PROJECT_ROLE: &str = "project_session";
pub const PROJECT_REVISION: u32 = 1;
pub const UI_REQUIREMENTS: &[Requirement] = &[Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

/// One authoritative project and its explicit asset root. Presentation code
/// must not keep an independently editable copy of project data.
/// The background build and the last result.
#[derive(Default)]
pub struct BuildState {
    /// The receiver is behind a lock so the session stays `Sync`.
    job: Option<(
        std::sync::Mutex<crate::system_builder::BuildJob>,
        std::time::Instant,
        bool,
    )>,
    last: Option<BuildOutcome>,
    /// Those of the build that runs.
    warnings: Vec<String>,
}

/// A finished build: the executable, or why it failed.
#[derive(Clone, Debug, serde::Serialize)]
pub struct BuildOutcome {
    pub ok: bool,
    pub path: Option<String>,
    pub error: Option<String>,
    pub seconds: f32,
    /// The game was started after the build.
    pub launched: bool,
    /// Places in scripts whose files the game may lack: "script:line: path".
    pub warnings: Vec<String>,
}

/// What the control channel can ask of the editor's window.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WindowRequest {
    Play,
    Stop,
    /// Build the open scene; true: run the game then.
    Build(bool),
    NewProject(PathBuf),
    Open(PathBuf),
    /// Open a prefab, after a scene that is on its way.
    OpenPrefab(String),
}

#[derive(Debug, Default, PartialEq)]
enum WindowDesk {
    #[default]
    Closed,
    Open,
    Asked(WindowRequest),
}

pub struct ProjectSession {
    project: Project,
    root: PathBuf,
    path: Option<PathBuf>,
    revision: u64,
    document_generation: u64,
    /// Selected objects; the last one is the primary (Inspector, gizmo pivot).
    selection: Vec<u32>,
    selected_file: Option<FileSelection>,
    add_request: Option<AddRequest>,
    /// Where the open Add Object window creates objects (None: closed).
    catalog_target: Option<AddRequest>,
    /// Files that are being copied into the project.
    pub(crate) bringing: Option<crate::authoring::bring::Bringing>,
    /// What the Scene view looks at, and the object it was asked to show.
    view_point: [f32; 3],
    frame_request: Option<u32>,
    delete_request: Option<DeleteRequest>,
    /// Revision of the last open or save; other revisions are unsaved.
    saved_revision: u64,
    /// Scene file the user asked to open (Project browser), absolute.
    open_request: Option<PathBuf>,
    /// What a command of the control channel asks of the editor's window.
    window: WindowDesk,
    /// Resource the user asked to delete, relative to the asset root.
    file_delete_request: Option<String>,
    /// Sections of the Inspector are being asked: lists of objects hold only
    /// the named ones, the editor offers the rest itself.
    brief_lists: std::sync::atomic::AtomicBool,
    /// Cached resource listing for `project_session.files`.
    files: std::sync::Mutex<Option<crate::project_commands::FileListing>>,
    history: History,
    made_terrains: crate::authoring::orphans::MadeTerrains,
    /// Bumped by every change except object transforms, names and
    /// parents, so views can rebuild instances without reloading assets.
    content_revision: u64,
    /// Editor console (kept when another scene is opened).
    console: Console,
    /// Project and revision when Play started; edits made while playing
    /// are reverted on Stop.
    play: Option<(Project, u64)>,
    /// What the game runs: the project with the prefabs scripts create, at
    /// a revision. Only while playing (see [`ProjectSession::shown_project`]).
    shown: Option<(u64, Project)>,
    /// What joined the running game since its start.
    joined: Vec<std::sync::Arc<Project>>,
    /// Another scene is played (`ctx.load_scene`): how long the undo
    /// history was before it.
    other_scene: Option<usize>,
    /// While playing: where the running game has the selected objects
    /// (local transforms), shown by the Inspector like Unity's Play mode.
    live_transforms: std::collections::BTreeMap<u32, axiom_scene::Transform>,
    /// Play-mode sound and clip previews.
    audio: crate::audio::EditorAudio,
    particle_restarts: u64,
    profiler: crate::profiler::Profiler,
    build: BuildState,
    /// Prefab files read for the Inspector, by path: (modified, size, prefab).
    prefab_cache: std::sync::Mutex<std::collections::HashMap<String, CachedPrefab>>,
    /// Animation clips read for the Inspector, by path.
    clip_cache: std::sync::Mutex<std::collections::HashMap<String, CachedClip>>,
    animator_reports: std::sync::Mutex<AnimatorReports>,
    /// The Animator previewed in the Scene view in Edit mode: (object, clip).
    animator_preview: Option<(u32, usize)>,
    /// The clip open in the Animation window.
    animation: Option<animation::ClipEditor>,
    /// Clips as they are after edits, by path, and as their files have them.
    clip_edits:
        std::collections::BTreeMap<String, std::sync::Arc<axiom_animation::model::ModelClip>>,
    clip_saved:
        std::collections::BTreeMap<String, std::sync::Arc<axiom_animation::model::ModelClip>>,
    animation_asked: bool,
    clip_version: u64,
    /// Animator controllers: the open one and changed ones.
    controllers: controller::Controllers,
    pose_version: u64,
    /// ProjectSettings.json as read: (modified, size, settings or error).
    settings_cache: std::sync::Mutex<Option<CachedSettings>>,
    /// Whether an asset manifest names a skin, by path.
    skin_cache: std::sync::Mutex<std::collections::HashMap<String, bool>>,
    /// The baked navigation floors.
    nav_floors: std::sync::Mutex<crate::nav_floors::NavFloors>,
    /// The Scene view's tile brush (Tilemap painting).
    tile_brush: Option<TileBrush>,
    /// Starred and recent scripts of Add Component › Скрипты.
    script_menu: crate::authoring::script_menu::ScriptMenu,
    /// A prefab open for editing, with the scene put aside.
    prefab_mode: Option<Box<prefab_mode::PrefabMode>>,
    /// Changes of prefabs go to their files at once (kept between them).
    prefab_auto_save: bool,
    /// What the window is to do about prefabs, after its questions.
    prefab_request: Option<PrefabRequest>,
    /// A prefab to open once the scene that was asked for is there.
    prefab_next: Option<String>,
    /// How many documents were open beside a scene.
    documents: u64,
    /// What came to the scene that is no edit of it, and how much of that
    /// there was when Play started.
    followed: Vec<prefab_mode::Follow>,
    play_followed: usize,
}

/// Move a Light Anchor's object to its orbit around the target.
fn place_anchored_light(project: &mut axiom_project::Project, id: u32) -> Result<()> {
    let Some(anchor) = project.effects.light_anchors.get(&id).copied() else {
        return Ok(());
    };
    let scene = axiom_scene::Scene::new(project.scene.clone())?;
    let target = match anchor.target {
        Some(target) if target != id => scene.world_matrix(target)?.w_axis.truncate(),
        _ => glam::Vec3::ZERO,
    };
    let (position, rotation) = anchor.pose(target);
    let node = project
        .scene
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| Error("unknown object".into()))?;
    let parent = match node.parent {
        Some(parent) => scene.world_matrix(parent)?,
        None => glam::Mat4::IDENTITY,
    };
    let world = glam::Mat4::from_scale_rotation_translation(
        glam::Vec3::from_array(node.transform.scale),
        rotation,
        position,
    );
    let local = parent.inverse() * world;
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    let transform = axiom_scene::Transform {
        translation: translation.to_array(),
        rotation: axiom_scene::angles(rotation),
        scale: scale.to_array(),
    };
    if !transform.matrix().is_ok_and(|matrix| matrix.is_finite()) {
        return Err(Error("the anchored light cannot be placed there".into()));
    }
    if let Some(node) = project.scene.nodes.iter_mut().find(|node| node.id == id) {
        node.transform = transform;
    }
    Ok(())
}

/// The Scene view paints (or erases) tiles of this Tilemap with clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileBrush {
    pub id: u32,
    pub erase: bool,
}

type CachedSettings = (
    Option<std::time::SystemTime>,
    u64,
    std::result::Result<axiom_project::ProjectSettings, String>,
);

const MAX_CONSOLE: usize = 1000;

/// A prefab file as read: modification time, size and content.
type CachedPrefab = (Option<std::time::SystemTime>, u64, axiom_project::Prefab);
type CachedClip = (
    [Option<(Option<std::time::SystemTime>, u64)>; 2],
    std::result::Result<std::sync::Arc<axiom_animation::model::ModelClip>, String>,
);
/// How each clip of an Animator binds to its object: (project revision,
/// object, one report per clip).
type AnimatorReports = Option<(u64, u32, Vec<axiom_game::animators::ClipReport>)>;

/// What the Inspector shows of an animation clip file.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ClipInfo {
    pub name: String,
    pub duration: f32,
    pub channels: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warning,
    Error,
}

/// One console line.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ConsoleEntry {
    pub seq: u64,
    pub level: LogLevel,
    /// Who wrote it: script, editor, play, plugin or agent.
    pub source: String,
    pub text: String,
    /// Resource the line refers to (a script), relative to the asset root.
    pub path: Option<String>,
    pub line: Option<u32>,
    /// Wall-clock time, HH:MM:SS (UTC).
    pub time: String,
}

struct Console {
    entries: std::collections::VecDeque<ConsoleEntry>,
    next: u64,
    /// Clear when Play starts (Unity's default).
    clear_on_play: bool,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            next: 0,
            clear_on_play: true,
        }
    }
}

fn clock() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// Script path and line in an error such as
/// `Scripts/a.rhai (node 3): Variable not found: x (line 5, position 9)`.
pub fn locate(text: &str) -> (Option<String>, Option<u32>) {
    let path = text
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| matches!(c, ':' | '(' | ')' | ',' | '\'' | '"')))
        .find(|word| word.ends_with(".rhai"))
        .map(str::to_owned);
    let line = text.find("line ").and_then(|start| {
        text[start + 5..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|digits| digits.parse().ok())
    });
    (path, line)
}

const MAX_UNDO: usize = 128;

/// Undo and redo stacks of whole project states (projects are small).
/// What a step back brings back.
enum Step {
    /// With how much had come from outside by then ([`Follow`]).
    Project(Box<Project>, usize),
    /// Animation clips as they were, by path.
    Clips(Vec<(String, std::sync::Arc<axiom_animation::model::ModelClip>)>),
    /// The graph of an animator controller as it was, by path.
    Controller(
        String,
        std::sync::Arc<axiom_animation::controller::Controller>,
    ),
}

#[derive(Default)]
struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Inside an edit group (e.g. a gizmo drag) only the first change is
    /// recorded, so the whole drag is one undo step.
    grouping: bool,
    grouped: bool,
}

impl History {
    /// Another step to undo, the first of its group.
    fn is_empty(&self) -> bool {
        self.undo.is_empty() && self.redo.is_empty()
    }

    fn record(&mut self, step: Step) {
        self.grouped = self.grouping;
        self.undo.push(step);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }
}

/// A validated deletion bound to the exact source document revision.
/// How a selection change combines with the current selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    Replace,
    Toggle,
    Add,
}

pub struct PreparedDeletion {
    candidate: Project,
    impact: DeletionImpact,
    generation: u64,
    revision: u64,
}

impl PreparedDeletion {
    pub fn impact(&self) -> &DeletionImpact {
        &self.impact
    }

    pub fn is_current(&self, session: &ProjectSession) -> bool {
        self.generation == session.document_generation && self.revision == session.revision
    }
}

/// Read-only metadata from a file or folder in the project's resource root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSelection {
    pub relative_path: PathBuf,
    pub size: u64,
    pub directory: bool,
}

fn asset_root(root: &Path) -> Result<PathBuf> {
    let root = root
        .canonicalize()
        .map_err(|error| Error(error.to_string()))?;
    if !root.is_dir() {
        return Err(Error("asset root must be a directory".into()));
    }
    Ok(root)
}

impl ProjectSession {
    pub fn new(root: &Path) -> Result<Self> {
        let root = asset_root(root)?;
        let project = Project::new_scene(&root)?;
        Ok(Self {
            project,
            root,
            path: None,
            revision: 0,
            document_generation: 0,
            selection: Vec::new(),
            selected_file: None,
            add_request: None,
            catalog_target: None,
            bringing: None,
            view_point: [0.0; 3],
            frame_request: None,
            delete_request: None,
            saved_revision: 0,
            open_request: None,
            window: Default::default(),
            file_delete_request: None,
            files: Default::default(),
            brief_lists: Default::default(),
            history: History::default(),
            made_terrains: Default::default(),
            content_revision: 0,
            console: Console::default(),
            play: None,
            shown: None,
            joined: Vec::new(),
            other_scene: None,
            live_transforms: Default::default(),
            audio: Default::default(),
            prefab_cache: Default::default(),
            clip_cache: Default::default(),
            animator_reports: Default::default(),
            animator_preview: None,
            animation: None,
            clip_edits: Default::default(),
            clip_saved: Default::default(),
            animation_asked: false,
            clip_version: 0,
            controllers: Default::default(),
            pose_version: 0,
            settings_cache: Default::default(),
            skin_cache: Default::default(),
            nav_floors: Default::default(),
            tile_brush: None,
            script_menu: Default::default(),
            prefab_mode: None,
            prefab_auto_save: false,
            prefab_request: None,
            prefab_next: None,
            documents: 0,
            followed: Vec::new(),
            play_followed: 0,
            particle_restarts: 0,
            profiler: Default::default(),
            build: BuildState::default(),
        })
    }

    /// The project's settings (ProjectSettings.json in the asset root, or
    /// defaults), read again only when the file changed.
    pub fn project_settings(&self) -> Result<axiom_project::ProjectSettings> {
        let file = self.root.join(axiom_project::SETTINGS_FILE);
        let stamp = std::fs::metadata(&file)
            .map(|metadata| (metadata.modified().ok(), metadata.len()))
            .unwrap_or((None, 0));
        let mut cache = self
            .settings_cache
            .lock()
            .map_err(|_| Error("settings cache poisoned".into()))?;
        match &*cache {
            Some((modified, len, settings)) if (*modified, *len) == stamp => {}
            _ => {
                let settings =
                    axiom_project::ProjectSettings::load(&self.root).map_err(|error| error.0);
                *cache = Some((stamp.0, stamp.1, settings));
            }
        }
        match cache.as_ref().map(|(_, _, settings)| settings) {
            Some(Ok(settings)) => Ok(settings.clone()),
            Some(Err(error)) => Err(Error(error.clone())),
            None => Err(Error("settings cache empty".into())),
        }
    }

    /// Validate and write ProjectSettings.json (not part of scene undo).
    pub fn set_project_settings(&mut self, settings: axiom_project::ProjectSettings) -> Result<()> {
        if self.game_runs() {
            return Err(Error("stop the game to change project settings".into()));
        }
        settings.save(&self.root)?;
        if let Ok(mut cache) = self.settings_cache.lock() {
            *cache = None;
        }
        self.files_changed();
        Ok(())
    }

    /// Publish a prefab edit (one undo step).
    pub(crate) fn commit_prefab(&mut self, candidate: Project, content: bool) -> Result<()> {
        self.publish(candidate, content)
    }

    /// A prefab file, read again only when it changed on disk.
    pub(crate) fn cached_prefab(&self, path: &str) -> Result<axiom_project::Prefab> {
        let file = self.root.join(axiom_project::check_prefab_path(path)?);
        let metadata =
            std::fs::metadata(&file).map_err(|_| Error(format!("prefab {path} not found")))?;
        let stamp = (metadata.modified().ok(), metadata.len());
        let mut cache = self
            .prefab_cache
            .lock()
            .map_err(|_| Error("prefab cache poisoned".into()))?;
        if let Some((modified, len, prefab)) = cache.get(path) {
            if (*modified, *len) == stamp {
                return Ok(prefab.clone());
            }
        }
        let prefab = axiom_project::Prefab::load(&self.root, path)?;
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(path.to_owned(), (stamp.0, stamp.1, prefab.clone()));
        Ok(prefab)
    }

    pub fn audio(&self) -> &crate::audio::EditorAudio {
        &self.audio
    }

    pub fn audio_mut(&mut self) -> &mut crate::audio::EditorAudio {
        &mut self.audio
    }

    /// Audio problems (no device, a clip that fails) into the Console.
    pub fn report_audio(&mut self) {
        for text in self.audio.take_errors() {
            self.log(LogLevel::Warning, "audio", text, None, None);
        }
    }

    /// Start the scene's Audio Sources for Play mode.
    pub fn start_audio(&mut self) {
        let project = self.shown_project();
        let clips = project
            .audio
            .clips()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let sources = project.scene_audio_sources();
        let listener = project.scene_audio_listener();
        let root = self.root.clone();
        self.audio.start(root, clips, sources, listener);
    }

    /// Add (Some), replace or remove (None) an object's Audio Source.
    pub fn set_audio(
        &mut self,
        id: u32,
        settings: Option<axiom_project::AudioSourceSettings>,
    ) -> Result<()> {
        if self.project.audio.components.get(&id) == settings.as_ref() {
            return Ok(());
        }
        let candidate = self.project.stage_audio(id, settings)?;
        self.publish(candidate, false)
    }

    /// Replace an object's Audio Listener, Reverb Zone and audio filters
    /// (empty settings remove them).
    pub fn set_audio_effects(
        &mut self,
        id: u32,
        settings: axiom_project::AudioEffectSettings,
    ) -> Result<()> {
        let current = self
            .project
            .audio_effects
            .components
            .get(&id)
            .copied()
            .unwrap_or_default();
        if current == settings {
            return Ok(());
        }
        let candidate = self.project.stage_audio_effects(id, settings)?;
        self.publish(candidate, false)
    }

    /// Add (`on`) or remove an audio component (`listener`, `reverb_zone`,
    /// `chorus`, `distortion`, `echo`, `high_pass`, `low_pass`, `reverb`)
    /// on each object, as one undo step.
    pub fn set_audio_component(&mut self, ids: &[u32], kind: &str, on: bool) -> Result<()> {
        if ids.is_empty() || ids.len() > axiom_project::MAX_AUDIO_EFFECT_OBJECTS {
            return Err(Error("select objects for the audio component".into()));
        }
        if on && kind == "listener" && ids.len() > 1 {
            return Err(Error(
                "a scene has one Audio Listener: select one object".into(),
            ));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            let mut settings = candidate
                .audio_effects
                .components
                .get(&id)
                .copied()
                .unwrap_or_default();
            if settings.has(kind) == on {
                if on {
                    return Err(Error(format!(
                        "the object already has this component ({kind})"
                    )));
                }
                continue;
            }
            settings.set(kind, on)?;
            candidate = candidate.stage_audio_effects(id, settings)?;
        }
        if candidate.audio_effects == self.project.audio_effects {
            return Ok(());
        }
        self.publish(candidate, false)
    }

    /// Replace the settings of an object's effect component (Halo, Lens
    /// Flare, Line/Trail Renderer, Projector, Visual Effect) from JSON.
    pub fn set_effect(
        &mut self,
        id: u32,
        kind: axiom_project::EffectKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.effects.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let mut candidate = self.project.stage_effect(id, kind, Some(Some(settings)))?;
        if candidate.effects == self.project.effects {
            return Ok(());
        }
        // A Light Anchor places its light around the target.
        if kind == axiom_project::EffectKind::LightAnchor {
            place_anchored_light(&mut candidate, id)?;
        }
        // A Terrain's mesh is generated from its settings.
        let content = kind == axiom_project::EffectKind::Terrain;
        if content {
            self.make_terrain(&mut candidate, id)?;
            self.check(&candidate)?;
            self.files_changed();
        }
        self.publish(candidate, content)
    }

    /// Add an effect component with its defaults to each object, as one
    /// undo step.
    pub fn add_effect(&mut self, ids: &[u32], kind: axiom_project::EffectKind) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        use axiom_project::EffectKind;
        let mut candidate = self.project.clone();
        for &id in ids {
            let terrain = kind == EffectKind::Terrain;
            if candidate.effects.has(id, kind) || terrain && candidate.terrain_of(id).is_some() {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            // A Terrain makes a mesh of its own: beside another one it is on
            // a hidden node.
            let mut id = id;
            if terrain && has_own_mesh(&candidate, id) {
                let kind = axiom_project::Repeatable::Effect(kind);
                (candidate, id) = candidate.stage_extra(id, kind)?;
            }
            candidate = candidate.stage_effect(id, kind, Some(None))?;
            // A Tilemap and its Tilemap Renderer come together.
            let partner = match kind {
                EffectKind::Tilemap => Some(EffectKind::TilemapRenderer),
                EffectKind::TilemapRenderer => Some(EffectKind::Tilemap),
                _ => None,
            };
            if let Some(partner) = partner.filter(|partner| !candidate.effects.has(id, *partner)) {
                candidate = candidate.stage_effect(id, partner, Some(None))?;
            }
            if kind == axiom_project::EffectKind::Terrain {
                self.make_terrain(&mut candidate, id)?;
            }
        }
        let content = kind == axiom_project::EffectKind::Terrain;
        if content {
            self.check(&candidate)?;
            self.files_changed();
        }
        self.publish(candidate, content)
    }

    /// The Scene view's tile brush.
    pub fn tile_brush(&self) -> Option<TileBrush> {
        self.tile_brush
            .filter(|brush| self.project.effects.tilemaps.contains_key(&brush.id))
    }

    /// Turn the Scene view's tile brush on for a Tilemap (painting its
    /// brush tile, or erasing) or off.
    pub fn set_tile_brush(&mut self, brush: Option<TileBrush>) -> Result<()> {
        if let Some(brush) = brush {
            if !self.project.effects.tilemaps.contains_key(&brush.id) {
                return Err(Error("the object has no Tilemap".into()));
            }
        }
        self.tile_brush = brush;
        Ok(())
    }

    /// Paint (the Tilemap's brush tile) or erase cells of a Tilemap; a
    /// stroke in an edit group undoes as one step. Returns whether a cell
    /// changed.
    pub fn paint_tiles(&mut self, id: u32, cells: &[[i32; 2]], erase: bool) -> Result<bool> {
        let mut tilemap = self
            .project
            .effects
            .tilemaps
            .get(&id)
            .cloned()
            .ok_or_else(|| Error("the object has no Tilemap".into()))?;
        if cells.len() > 4096 {
            return Err(Error("at most 4096 cells per stroke".into()));
        }
        if !erase && tilemap.brush as usize >= tilemap.palette.len() {
            return Err(Error("add a tile to the palette first".into()));
        }
        let tile = (!erase).then_some(tilemap.brush);
        let mut changed = false;
        for &[x, y] in cells {
            if x.abs() > 100_000 || y.abs() > 100_000 {
                return Err(Error("cell out of range".into()));
            }
            changed |= tilemap.paint(x, y, tile);
        }
        if !changed {
            return Ok(false);
        }
        let settings = serde_json::to_value(&tilemap).map_err(|e| Error(e.to_string()))?;
        let candidate = self.project.stage_effect(
            id,
            axiom_project::EffectKind::Tilemap,
            Some(Some(settings)),
        )?;
        self.publish(candidate, false)?;
        Ok(true)
    }

    /// Write a starter UI Toolkit document (`UI/<name>.uxml` and its
    /// `.uss`) and point the UI Document on `id` at it. Returns the path.
    pub fn create_ui_document(&mut self, id: u32) -> Result<String> {
        if !self.project.effects.ui_documents.contains_key(&id) {
            return Err(Error("the object has no UI Document".into()));
        }
        let folder = self.root.join("UI");
        std::fs::create_dir_all(&folder).map_err(|e| Error(e.to_string()))?;
        let mut index = 1;
        let name = loop {
            let name = if index == 1 {
                "Document".to_owned()
            } else {
                format!("Document{index}")
            };
            if !folder.join(format!("{name}.uxml")).exists()
                && !folder.join(format!("{name}.uss")).exists()
            {
                break name;
            }
            index += 1;
            if index > 999 {
                return Err(Error("too many UI documents".into()));
            }
        };
        let uxml = format!(
            "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n    <Style src=\"{name}.uss\" />\n    <ui:VisualElement name=\"panel\" class=\"panel\">\n        <ui:Label name=\"title\" text=\"Axiom\" class=\"title\" />\n        <ui:Label name=\"score\" text=\"0\" />\n        <ui:ProgressBar name=\"health\" title=\"HP\" value=\"100\" high-value=\"100\" />\n        <ui:Button name=\"start\" text=\"Start\" />\n        <ui:Toggle name=\"sound\" label=\"Sound\" value=\"true\" />\n    </ui:VisualElement>\n</ui:UXML>\n"
        );
        let uss = ".panel {\n    position: absolute;\n    left: 20px;\n    top: 20px;\n    width: 260px;\n    padding: 12px;\n    background-color: rgba(20, 24, 32, 0.8);\n    border-radius: 6px;\n}\n\n.title {\n    font-size: 28px;\n    color: #ffffff;\n}\n\nLabel {\n    color: #e0e6f0;\n    font-size: 18px;\n}\n\nButton {\n    height: 36px;\n    font-size: 18px;\n}\n\nButton:hover {\n    background-color: #4a78c8;\n}\n\nToggle {\n    color: #e0e6f0;\n}\n";
        std::fs::write(folder.join(format!("{name}.uxml")), uxml)
            .map_err(|e| Error(e.to_string()))?;
        std::fs::write(folder.join(format!("{name}.uss")), uss)
            .map_err(|e| Error(e.to_string()))?;
        self.files_changed();
        let path = format!("UI/{name}.uxml");
        let mut settings = self.project.effects.ui_documents[&id].clone();
        settings.source = path.clone();
        let settings = serde_json::to_value(&settings).map_err(|e| Error(e.to_string()))?;
        self.set_effect(id, axiom_project::EffectKind::UiDocument, settings)?;
        Ok(path)
    }

    /// Remove an object's effect component.
    pub fn remove_effect(&mut self, id: u32, kind: axiom_project::EffectKind) -> Result<()> {
        let mut candidate = self.project.stage_effect(id, kind, None)?;
        // The Tilemap Renderer has nothing to draw without its Tilemap.
        if kind == axiom_project::EffectKind::Tilemap
            && candidate
                .effects
                .has(id, axiom_project::EffectKind::TilemapRenderer)
        {
            candidate =
                candidate.stage_effect(id, axiom_project::EffectKind::TilemapRenderer, None)?;
        }
        if kind == axiom_project::EffectKind::Tilemap
            && self.tile_brush.is_some_and(|brush| brush.id == id)
        {
            self.tile_brush = None;
        }
        // Without its Terrain the object no longer has the terrain mesh.
        let content = kind == axiom_project::EffectKind::Terrain;
        if content {
            if let Some(node) = candidate.scene.nodes.iter_mut().find(|node| {
                node.id == id
                    && node
                        .asset
                        .as_deref()
                        .is_some_and(|a| a.starts_with("Terrains/"))
            }) {
                node.asset = None;
                candidate.empty_nodes.insert(id);
            }
        }
        self.publish(candidate, content)
    }

    /// Replace the settings of an object's event component (Event System,
    /// Standalone Input Module, Physics/Graphic Raycaster, Event Trigger).
    pub fn set_event_component(
        &mut self,
        id: u32,
        kind: axiom_project::EventComponentKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.events.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let candidate = self.project.stage_event(id, kind, Some(Some(settings)))?;
        if candidate.events == self.project.events {
            return Ok(());
        }
        self.publish(candidate, false)
    }

    /// Add an event component with its defaults to each object, as one
    /// undo step. Like Unity, a Standalone Input Module brings the Event
    /// System it needs.
    pub fn add_event_component(
        &mut self,
        ids: &[u32],
        kind: axiom_project::EventComponentKind,
    ) -> Result<()> {
        use axiom_project::EventComponentKind;
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.events.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            if kind == EventComponentKind::InputModule
                && !candidate.events.has(id, EventComponentKind::EventSystem)
            {
                candidate =
                    candidate.stage_event(id, EventComponentKind::EventSystem, Some(None))?;
            }
            // It casts its rays through a camera.
            if kind == EventComponentKind::PhysicsRaycaster
                && !candidate.cameras.components.contains_key(&id)
            {
                give_camera(&mut candidate, id);
            }
            candidate = candidate.stage_event(id, kind, Some(None))?;
        }
        self.publish(candidate, false)
    }

    /// Remove an object's event component.
    pub fn remove_event_component(
        &mut self,
        id: u32,
        kind: axiom_project::EventComponentKind,
    ) -> Result<()> {
        let candidate = self.project.stage_event(id, kind, None)?;
        self.publish(candidate, false)
    }

    /// Replace a layout component's settings (Canvas, Rect Transform, …).
    pub fn set_ui_component(
        &mut self,
        id: u32,
        kind: axiom_project::UiComponentKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.ui.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let candidate = self.project.stage_ui(id, kind, Some(Some(settings)))?;
        if candidate.ui == self.project.ui {
            return Ok(());
        }
        self.publish(candidate, false)
    }

    /// Add a layout component with its defaults to each object, as one undo
    /// step. Like Unity, a Canvas Scaler brings the Canvas it needs.
    pub fn add_ui_component(
        &mut self,
        ids: &[u32],
        kind: axiom_project::UiComponentKind,
    ) -> Result<()> {
        use axiom_project::UiComponentKind;
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.ui.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            if kind == UiComponentKind::CanvasScaler
                && !candidate.ui.has(id, UiComponentKind::Canvas)
            {
                candidate = candidate.stage_ui(id, UiComponentKind::Canvas, Some(None))?;
            }
            candidate = candidate.stage_ui(id, kind, Some(None))?;
        }
        self.publish(candidate, false)
    }

    pub fn remove_ui_component(
        &mut self,
        id: u32,
        kind: axiom_project::UiComponentKind,
    ) -> Result<()> {
        let candidate = self.project.stage_ui(id, kind, None)?;
        self.publish(candidate, false)
    }

    /// Whether the mesh at `path` is skinned (its manifest names a skin).
    pub fn is_skinned(&self, path: &str) -> bool {
        if axiom_assets::builtin::Primitive::from_path(Path::new(path)).is_some() {
            return false;
        }
        if let Some(known) = self
            .skin_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(path).copied())
        {
            return known;
        }
        let skinned = axiom_assets::resolve_file(&self.root, Path::new(path))
            .ok()
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|own| own["skin"].is_string() || own["shapes"].is_string());
        if let Ok(mut cache) = self.skin_cache.lock() {
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(path.to_owned(), skinned);
        }
        skinned
    }

    /// Which mesh components an object has: (Mesh Filter, Mesh Renderer,
    /// Skinned Mesh Renderer).
    pub fn mesh_components(&self, id: u32) -> (bool, bool, bool) {
        let project = &self.project;
        let Some(node) = project.scene.nodes.iter().find(|node| node.id == id) else {
            return (false, false, false);
        };
        let meshes = &project.meshes;
        let removed = meshes.without_renderer.contains(&id);
        match node.asset.as_deref() {
            Some(path) if self.is_skinned(path) => (false, false, !removed),
            Some(_) => (true, !removed, false),
            None => (
                meshes.empty_filters.contains(&id),
                meshes.renderers.contains_key(&id),
                false,
            ),
        }
    }

    /// Give an object a mesh (Mesh Filter): a built-in primitive or a
    /// model's mesh manifest, not a skinned one; `None` empties the filter.
    pub fn set_mesh(&mut self, id: u32, mesh: Option<&str>) -> Result<()> {
        let (filter, renderer, skinned) = self.mesh_components(id);
        if skinned {
            return Err(Error(
                "the object's mesh is skinned: its Skinned Mesh Renderer holds it".into(),
            ));
        }
        if !filter {
            return Err(Error("the object has no Mesh Filter".into()));
        }
        let mut candidate = self.project.clone();
        let node = candidate
            .scene
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or_else(|| Error(format!("no object {id}")))?;
        match mesh {
            Some(path) => {
                if self.is_skinned(path) {
                    return Err(Error(
                        "a skinned mesh needs its model's bones: place the model instead".into(),
                    ));
                }
                node.asset = Some(path.to_owned());
                candidate.empty_nodes.remove(&id);
                candidate.meshes.empty_filters.remove(&id);
                if !candidate.visual.materials.contains_key(path) {
                    let settings =
                        match axiom_assets::builtin::Primitive::from_path(Path::new(path)) {
                            Some(_) => {
                                axiom_assets::surfaces::SurfaceMaterial::default().settings()
                            }
                            None => {
                                let mut store = axiom_assets::AssetStore::default();
                                let loaded = store.load(&self.root, Path::new(path))?;
                                axiom_assets::MaterialSettings::from_manifest(
                                    &store.get(loaded)?.material,
                                )
                            }
                        };
                    candidate.visual.materials.insert(path.to_owned(), settings);
                }
                // A renderer added to the empty object stays as it was.
                if !renderer {
                    candidate.meshes.without_renderer.insert(id);
                }
            }
            None => {
                node.asset = None;
                candidate.empty_nodes.insert(id);
                candidate.meshes.empty_filters.insert(id);
                if renderer {
                    candidate.meshes.renderers.entry(id).or_default();
                }
                candidate.meshes.without_renderer.remove(&id);
            }
        }
        self.check(&candidate)?;
        self.publish(candidate, true)
    }

    /// Replace a Mesh Renderer's or Skinned Mesh Renderer's settings.
    pub fn set_mesh_renderer(
        &mut self,
        id: u32,
        skinned: bool,
        settings: serde_json::Value,
    ) -> Result<()> {
        let (_, renderer, skin) = self.mesh_components(id);
        let mut candidate = self.project.clone();
        if skinned {
            if !skin {
                return Err(Error("the object has no Skinned Mesh Renderer".into()));
            }
            let settings: axiom_project::SkinnedMeshRendererSettings =
                serde_json::from_value(settings).map_err(|error| Error(error.to_string()))?;
            candidate.meshes.skinned.insert(id, settings);
        } else {
            if !renderer {
                return Err(Error("the object has no Mesh Renderer".into()));
            }
            let settings: axiom_project::MeshRendererSettings =
                serde_json::from_value(settings).map_err(|error| Error(error.to_string()))?;
            candidate.meshes.renderers.insert(id, settings);
        }
        if candidate.meshes == self.project.meshes {
            return Ok(());
        }
        self.check(&candidate)?;
        self.publish(candidate, true)
    }

    /// How much of a shape of its mesh an object has; None: as the model
    /// says.
    pub fn set_mesh_shape(&mut self, id: u32, name: &str, weight: Option<f32>) -> Result<()> {
        let mut nodes = self.project.scene.nodes.iter();
        let node = nodes.find(|node| node.id == id);
        let node = node.ok_or_else(|| Error(format!("no object {id}")))?;
        let path = node.asset.as_deref().unwrap_or_default();
        let known = crate::project_commands::shapes_of(&self.root, path);
        if !known.iter().any(|(own, _)| own == name) {
            return Err(Error(format!("the mesh of the object has no shape {name}")));
        }
        let mut candidate = self.project.clone();
        let own = candidate.meshes.shapes.entry(id).or_default();
        match weight {
            Some(weight) => own.insert(name.to_owned(), weight),
            None => own.remove(name),
        };
        candidate.meshes.shapes.retain(|_, own| !own.is_empty());
        if candidate.meshes == self.project.meshes {
            return Ok(());
        }
        self.check(&candidate)?;
        self.publish(candidate, true)
    }

    /// Add a Mesh Filter (`"mesh_filter"`), Mesh Renderer
    /// (`"mesh_renderer"`) or Skinned Mesh Renderer
    /// (`"skinned_mesh_renderer"`) to each object, as one undo step.
    pub fn add_mesh_component(&mut self, ids: &[u32], kind: &str) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error("select objects for the component".into()));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            let (filter, renderer, skinned) = self.mesh_components(id);
            let has_mesh = candidate
                .scene
                .nodes
                .iter()
                .any(|node| node.id == id && node.asset.is_some());
            match kind {
                "mesh_filter" => {
                    if skinned {
                        return Err(Error(
                            "a skinned mesh is held by its Skinned Mesh Renderer".into(),
                        ));
                    }
                    if filter {
                        return Err(Error("the object already has a Mesh Filter".into()));
                    }
                    candidate.meshes.empty_filters.insert(id);
                }
                "mesh_renderer" => {
                    if skinned {
                        return Err(Error(
                            "the object's mesh is skinned: add a Skinned Mesh Renderer".into(),
                        ));
                    }
                    if renderer {
                        return Err(Error("the object already has a Mesh Renderer".into()));
                    }
                    if has_mesh {
                        candidate.meshes.without_renderer.remove(&id);
                    } else {
                        candidate.meshes.renderers.insert(id, Default::default());
                    }
                }
                "skinned_mesh_renderer" => {
                    let skinned_mesh = candidate
                        .scene
                        .nodes
                        .iter()
                        .find(|node| node.id == id)
                        .and_then(|node| node.asset.as_deref())
                        .is_some_and(|path| self.is_skinned(path));
                    if !skinned_mesh {
                        return Err(Error(
                            "a Skinned Mesh Renderer needs a mesh with bones: drop a rigged model (FBX, glTF) into the scene".into(),
                        ));
                    }
                    if skinned {
                        return Err(Error(
                            "the object already has a Skinned Mesh Renderer".into(),
                        ));
                    }
                    candidate.meshes.without_renderer.remove(&id);
                }
                other => return Err(Error(format!("unknown mesh component {other}"))),
            }
        }
        self.check(&candidate)?;
        self.publish(candidate, true)
    }

    pub fn remove_mesh_component(&mut self, id: u32, kind: &str) -> Result<()> {
        let (filter, renderer, skinned) = self.mesh_components(id);
        let mut candidate = self.project.clone();
        let has_mesh = candidate
            .scene
            .nodes
            .iter()
            .any(|node| node.id == id && node.asset.is_some());
        match kind {
            "mesh_filter" if filter => {
                if has_mesh {
                    if let Some(node) = candidate.scene.nodes.iter_mut().find(|node| node.id == id)
                    {
                        node.asset = None;
                    }
                    candidate.empty_nodes.insert(id);
                    if renderer {
                        candidate.meshes.renderers.entry(id).or_default();
                    }
                    candidate.meshes.without_renderer.remove(&id);
                }
                candidate.meshes.empty_filters.remove(&id);
            }
            "mesh_renderer" if renderer => {
                candidate.meshes.renderers.remove(&id);
                if has_mesh {
                    candidate.meshes.without_renderer.insert(id);
                }
            }
            "skinned_mesh_renderer" if skinned => {
                candidate.meshes.skinned.remove(&id);
                candidate.meshes.shapes.remove(&id);
                candidate.meshes.without_renderer.insert(id);
            }
            "mesh_filter" | "mesh_renderer" | "skinned_mesh_renderer" => {
                return Err(Error("the object has no such component".into()))
            }
            other => return Err(Error(format!("unknown mesh component {other}"))),
        }
        self.check(&candidate)?;
        self.publish(candidate, true)
    }

    /// Replace a navigation component's settings.
    pub fn set_nav_component(
        &mut self,
        id: u32,
        kind: axiom_project::NavComponentKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.navigation.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let candidate = self
            .project
            .stage_navigation(id, kind, Some(Some(settings)))?;
        if candidate.navigation == self.project.navigation {
            return Ok(());
        }
        self.publish(candidate, true)
    }

    /// Add a navigation component with its defaults to each object, as one
    /// undo step. An agent's base offset puts its mesh's bottom on the
    /// floor.
    pub fn add_nav_component(
        &mut self,
        ids: &[u32],
        kind: axiom_project::NavComponentKind,
    ) -> Result<()> {
        use axiom_project::NavComponentKind;
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.navigation.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            let mut settings = None;
            if kind == NavComponentKind::NavMeshAgent {
                let node = candidate.scene.nodes.iter().find(|node| node.id == id);
                if let Some(path) = node.and_then(|node| node.asset.clone()) {
                    let mut store = axiom_assets::AssetStore::default();
                    if let Ok(loaded) = store.load(&self.root, Path::new(&path)) {
                        let lowest = store
                            .get(loaded)
                            .map(|asset| {
                                asset
                                    .mesh
                                    .vertices
                                    .iter()
                                    .map(|vertex| vertex.position[1])
                                    .fold(f32::INFINITY, f32::min)
                            })
                            .unwrap_or(0.0);
                        let scale = node.map_or(1.0, |node| node.transform.scale[1].abs());
                        if lowest.is_finite() && lowest < 0.0 {
                            settings = Some(serde_json::json!({
                                "base_offset": (-lowest * scale).min(100.0)
                            }));
                        }
                    }
                }
            }
            candidate = candidate.stage_navigation(id, kind, Some(settings))?;
        }
        self.publish(candidate, true)
    }

    pub fn remove_nav_component(
        &mut self,
        id: u32,
        kind: axiom_project::NavComponentKind,
    ) -> Result<()> {
        let candidate = self.project.stage_navigation(id, kind, None)?;
        self.publish(candidate, true)
    }

    /// The floors agents walk on, baked for the current revision (None
    /// without navigation components).
    pub fn nav_mesh(&self) -> Option<std::sync::Arc<axiom_project::NavMesh>> {
        self.nav_floors
            .lock()
            .ok()?
            .mesh(&self.root, &self.project, self.revision)
    }

    /// Replace a Player Input's or the Player Input Manager's settings.
    pub fn set_player_component(
        &mut self,
        id: u32,
        kind: axiom_project::PlayerComponentKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.players.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let candidate = self.project.stage_player(id, kind, Some(Some(settings)))?;
        if candidate.players == self.project.players {
            return Ok(());
        }
        self.publish(candidate, false)
    }

    /// Add a Player Input or the Player Input Manager to each object, as
    /// one undo step.
    pub fn add_player_component(
        &mut self,
        ids: &[u32],
        kind: axiom_project::PlayerComponentKind,
    ) -> Result<()> {
        if ids.is_empty() || ids.len() > 4 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.players.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            candidate = candidate.stage_player(id, kind, Some(None))?;
        }
        self.publish(candidate, false)
    }

    pub fn remove_player_component(
        &mut self,
        id: u32,
        kind: axiom_project::PlayerComponentKind,
    ) -> Result<()> {
        let candidate = self.project.stage_player(id, kind, None)?;
        self.publish(candidate, false)
    }

    /// Add (Some), replace or remove (None) an object's Particle System.
    pub fn set_particles(
        &mut self,
        id: u32,
        settings: Option<axiom_project::ParticleSettings>,
    ) -> Result<()> {
        if self.project.particles.components.get(&id) == settings.as_ref() {
            return Ok(());
        }
        let candidate = self.project.stage_particles(id, settings)?;
        self.publish(candidate, false)
    }

    /// Add (Some), replace or remove (None) an object's Animator.
    pub fn set_animator(
        &mut self,
        id: u32,
        settings: Option<axiom_project::AnimatorSettings>,
    ) -> Result<()> {
        if self.project.animators.components.get(&id) == settings.as_ref() {
            return Ok(());
        }
        if settings.is_none() && self.animator_preview.is_some_and(|(root, _)| root == id) {
            self.animator_preview = None;
        }
        let candidate = self.project.stage_animator(id, settings)?;
        self.publish(candidate, false)
    }

    /// Add (`Some`), replace or remove (`None`) a legacy Animation.
    pub fn set_animation(
        &mut self,
        id: u32,
        settings: Option<axiom_project::AnimatorSettings>,
    ) -> Result<()> {
        if self.project.animators.legacy.get(&id) == settings.as_ref() {
            return Ok(());
        }
        let candidate = self.project.stage_animation(id, settings)?;
        self.publish(candidate, false)
    }

    /// Add a legacy Animation with its defaults to each object (one undo
    /// step).
    pub fn add_animation(&mut self, ids: &[u32]) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error("select objects for the Animation".into()));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.animators.legacy.contains_key(&id) {
                return Err(Error("the object already has an Animation".into()));
            }
            candidate = candidate.stage_animation(id, Some(Default::default()))?;
        }
        self.publish(candidate, false)
    }

    /// Authored world matrices of every object, by id.
    pub fn world_matrices(&self) -> std::collections::BTreeMap<u32, glam::Mat4> {
        axiom_scene::Scene::new(self.project.scene.clone())
            .map(|scene| {
                scene
                    .iter()
                    .map(|(node, matrix)| (node.id, *matrix))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replace a physics component's settings (joints, Articulation Body,
    /// Constant Force, Character Controller, Wheel Collider, Cloth).
    pub fn set_physics(
        &mut self,
        id: u32,
        kind: axiom_project::PhysicsKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.physics.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        candidate.physics.set(id, kind, Some(settings))?;
        if candidate.physics == self.project.physics {
            return Ok(());
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    /// Add a physics component with its defaults to each object (one undo
    /// step). Joints and Constant Forces bring a Rigidbody when missing,
    /// as in Unity.
    pub fn add_physics(&mut self, ids: &[u32], kind: axiom_project::PhysicsKind) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if !candidate.scene.nodes.iter().any(|node| node.id == id) {
                return Err(Error(format!("no object {id}")));
            }
            if candidate.physics.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            match kind {
                // A further joint acts on its object's Rigidbody.
                kind if kind.needs_rigidbody()
                    && !candidate
                        .collider(candidate.owner_of(id))
                        .is_some_and(|spec| spec.dynamic) =>
                {
                    let id = candidate.owner_of(id);
                    let spec = crate::authoring::colliders::rigidbody_spec(self, id)?;
                    candidate = candidate.stage_collider(id, Some(spec))?;
                }
                _ => {}
            }
            candidate.physics.set(id, kind, Some(kind.defaults()))?;
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    pub fn remove_physics(&mut self, id: u32, kind: axiom_project::PhysicsKind) -> Result<()> {
        if !self.project.physics.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        candidate.physics.set(id, kind, None)?;
        self.publish(candidate, false)
    }

    /// Replace a constraint's settings.
    pub fn set_constraint(
        &mut self,
        id: u32,
        kind: axiom_project::ConstraintKind,
        settings: serde_json::Value,
    ) -> Result<()> {
        if !self.project.constraints.has(id, kind) {
            return Err(Error(format!("the object has no {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        candidate.constraints.set(id, kind, Some(Some(settings)))?;
        candidate
            .constraints
            .validate(|id| candidate.scene.nodes.iter().any(|node| node.id == id))?;
        if candidate.constraints == self.project.constraints {
            return Ok(());
        }
        self.publish(candidate, false)
    }

    /// Add a constraint with its defaults to each object (one undo step).
    pub fn add_constraint(
        &mut self,
        ids: &[u32],
        kind: axiom_project::ConstraintKind,
    ) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error(format!("select objects for the {}", kind.title())));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if !candidate.scene.nodes.iter().any(|node| node.id == id) {
                return Err(Error(format!("no object {id}")));
            }
            if candidate.constraints.has(id, kind) {
                return Err(Error(format!("the object already has a {}", kind.title())));
            }
            candidate.constraints.set(id, kind, Some(None))?;
        }
        self.publish(candidate, false)
    }

    pub fn remove_constraint(
        &mut self,
        id: u32,
        kind: axiom_project::ConstraintKind,
    ) -> Result<()> {
        let mut candidate = self.project.clone();
        candidate.constraints.set(id, kind, None)?;
        self.publish(candidate, false)
    }

    /// Unity's Activate: set the offsets so the object stays where it is
    /// now (`zero`: Unity's Zero — offsets cleared, the object snaps).
    pub fn activate_constraint(
        &mut self,
        id: u32,
        kind: axiom_project::ConstraintKind,
        zero: bool,
    ) -> Result<()> {
        let worlds = self.world_matrices();
        let mut candidate = self.project.clone();
        let settings = candidate
            .constraints
            .settings_mut(id, kind)
            .ok_or_else(|| Error(format!("the object has no {}", kind.title())))?;
        if zero {
            settings.offset = if kind == axiom_project::ConstraintKind::Scale {
                [1.0; 3]
            } else {
                [0.0; 3]
            };
            for source in &mut settings.sources {
                source.translation_offset = [0.0; 3];
                source.rotation_offset = [0.0; 3];
            }
        } else {
            let current = *worlds
                .get(&id)
                .ok_or_else(|| Error(format!("no object {id}")))?;
            axiom_game::constraints::activate(kind, settings, current, &|other| {
                worlds.get(&other).copied()
            });
        }
        settings.active = true;
        self.publish(candidate, false)
    }

    /// The Animator clip previewed in the Scene view (Edit mode).
    pub fn animator_preview(&self) -> Option<(u32, usize)> {
        self.animator_preview.filter(|(id, clip)| {
            self.project
                .animators
                .components
                .get(id)
                .is_some_and(|settings| *clip < settings.clips.len())
        })
    }

    /// Preview clip `clip` of the Animator on `id` in the Scene view, or
    /// stop the preview (None). Nothing is saved.
    pub fn set_animator_preview(&mut self, preview: Option<(u32, usize)>) -> Result<()> {
        if let Some((id, clip)) = preview {
            let settings = self
                .project
                .animators
                .components
                .get(&id)
                .ok_or_else(|| Error("the object has no Animator".into()))?;
            if clip >= settings.clips.len() {
                return Err(Error("the Animator has no such clip".into()));
            }
        }
        if preview.is_some() && self.animation.is_some() {
            self.open_animation(None)?;
        }
        self.animator_preview = preview;
        Ok(())
    }

    /// Name and length of a clip file, read again only when it changed.
    /// A clip file, read again only when it changed (shared, so previews
    /// and reports do not parse large clips on every edit).
    pub fn clip(
        &self,
        path: &str,
    ) -> std::result::Result<std::sync::Arc<axiom_animation::model::ModelClip>, String> {
        if let Some(clip) = self.clip_edits.get(path) {
            return Ok(clip.clone());
        }
        let file = axiom_assets::resolve_file(&self.root, std::path::Path::new(path))
            .map_err(|error| error.0)?;
        let metadata = std::fs::metadata(&file).map_err(|error| error.to_string())?;
        // Its avatar is read with it.
        let avatar = axiom_animation::model::ModelClip::avatar_file(&file);
        let avatar = avatar.and_then(|file| std::fs::metadata(file).ok());
        let stamp = [Some(metadata), avatar]
            .map(|file| file.map(|file| (file.modified().ok(), file.len())));
        let Ok(mut cache) = self.clip_cache.lock() else {
            return Err("clip cache poisoned".into());
        };
        if let Some((known, clip)) = cache.get(path) {
            if *known == stamp {
                return clip.clone();
            }
        }
        let clip = axiom_animation::model::ModelClip::load(&file)
            .map(std::sync::Arc::new)
            .map_err(|error| error.0);
        if cache.len() > 64 {
            cache.clear();
        }
        cache.insert(path.to_owned(), (stamp, clip.clone()));
        clip
    }

    /// Name and length of a clip file.
    pub fn clip_info(&self, path: &str) -> std::result::Result<ClipInfo, String> {
        self.clip(path).map(|clip| ClipInfo {
            name: clip.name.clone(),
            duration: clip.duration,
            channels: clip.channels.len(),
        })
    }

    /// How each clip of the Animator on `id` binds to its hierarchy:
    /// played as is or retargeted, bones driven, channels without a bone.
    pub fn animator_reports(&self, id: u32) -> Vec<axiom_game::animators::ClipReport> {
        let revision = self.revision();
        if let Ok(cache) = self.animator_reports.lock() {
            if let Some((at, object, reports)) = cache.as_ref() {
                if (*at, *object) == (revision, id) {
                    return reports.clone();
                }
            }
        }
        let Some(settings) = self.project.animators.components.get(&id) else {
            return Vec::new();
        };
        let clips: std::collections::BTreeMap<_, _> = settings
            .clips
            .iter()
            .filter_map(|path| Some((path.clone(), self.clip(path).ok()?)))
            .collect();
        let reports = self
            .project
            .validated_scene()
            .ok()
            .map(|scene| {
                let avatars = self.project.load_avatars(&self.root).unwrap_or_default();
                let document = scene.document();
                axiom_game::animators::clip_reports(document, id, settings, &clips, &avatars)
            })
            .unwrap_or_default();
        if let Ok(mut cache) = self.animator_reports.lock() {
            *cache = Some((revision, id, reports.clone()));
        }
        reports
    }

    /// Ask the Scene view to start the Particle Systems, trails and Visual
    /// Effects over (Restart).
    pub fn restart_particles(&mut self) {
        self.particle_restarts = self.particle_restarts.wrapping_add(1);
    }

    /// Start building the game in the background (Build Settings decide
    /// the profile and sound); `run` starts it when the build succeeds.
    pub fn start_build(&mut self, driver: BuilderDriver, run: bool) -> Result<()> {
        if self.in_prefab() {
            return self.with_scene(|session| session.start_build(driver, run));
        }
        if self.build.job.is_some() {
            return Err(Error("a build is already running".into()));
        }
        let job = (driver.start)(self)?;
        self.build.job = Some((std::sync::Mutex::new(job), std::time::Instant::now(), run));
        Ok(())
    }

    pub fn is_building(&self) -> bool {
        self.build.job.is_some()
    }

    /// Collect a finished build (called every editor frame). A requested
    /// run starts the freshly built player, the engine's own executable,
    /// with no arguments, in its package folder.
    pub fn poll_build(&mut self) -> Option<BuildOutcome> {
        let glued = self.build.job.as_ref().and_then(|(job, ..)| {
            let job = job.lock().ok()?;
            job.warnings.try_recv().ok()
        });
        for glued in glued.into_iter().flatten() {
            let text = format!("{}:{}: {}", glued.script, glued.line, glued.text);
            self.build.warnings.push(text);
            let hint = crate::i18n::t("Путь к файлу складывается из частей, сборка не знает, какой файл понадобится. Назовите его целиком или впишите папку в «Папки в сборку»");
            let line = u32::try_from(glued.line).ok();
            let text = format!("{hint}: {}", glued.text);
            self.log(LogLevel::Warning, "build", text, Some(glued.script), line);
        }
        let (job, started, run) = self.build.job.as_ref()?;
        let received = match job.lock() {
            Ok(job) => job.result.try_recv(),
            Err(_) => Err(std::sync::mpsc::TryRecvError::Disconnected),
        };
        let result = match received {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(Error("the build stopped unexpectedly".into()))
            }
        };
        let seconds = started.elapsed().as_secs_f32();
        let run = *run;
        self.build.job = None;
        let mut outcome = BuildOutcome {
            ok: result.is_ok(),
            path: result
                .as_ref()
                .ok()
                .map(|path| path.to_string_lossy().into_owned()),
            error: result.as_ref().err().map(|error| error.0.clone()),
            seconds,
            launched: false,
            warnings: std::mem::take(&mut self.build.warnings),
        };
        if let (true, Ok(executable)) = (run, &result) {
            let launched = std::process::Command::new(executable)
                .current_dir(executable.parent().unwrap_or(Path::new(".")))
                .spawn();
            match launched {
                Ok(_) => outcome.launched = true,
                Err(error) => {
                    outcome.error = Some(format!("the game did not start: {error}"));
                }
            }
        }
        let message = match (&outcome.path, &outcome.error) {
            (Some(path), None) if outcome.launched => {
                format!("Сборка готова за {seconds:.0} с и запущена: {path}")
            }
            (Some(path), None) => format!("Сборка готова за {seconds:.0} с: {path}"),
            (_, Some(error)) => format!("Ошибка сборки: {error}"),
            (None, None) => "Сборка завершена".into(),
        };
        let level = if outcome.error.is_some() {
            LogLevel::Error
        } else {
            LogLevel::Info
        };
        self.log(level, "build", message, None, None);
        let long = |error: &String| crate::system_builder::path_too_long(error);
        if outcome.error.as_ref().is_some_and(long) {
            let hint = "Похоже, путь слишком длинный для сборки в Windows. Перенесите движок и проект в папку покороче, например C:\\axiom, и соберите снова.";
            self.log(LogLevel::Warning, "build", hint, None, None);
        }
        self.build.last = Some(outcome.clone());
        Some(outcome)
    }

    /// The running build (seconds so far) and the last result.
    pub fn build_status(&self) -> (Option<f32>, Option<&BuildOutcome>) {
        (
            self.build
                .job
                .as_ref()
                .map(|(_, started, _)| started.elapsed().as_secs_f32()),
            self.build.last.as_ref(),
        )
    }

    /// Frame samples of the Profiler panel.
    pub fn profiler(&self) -> &crate::profiler::Profiler {
        &self.profiler
    }

    pub fn profiler_mut(&mut self) -> &mut crate::profiler::Profiler {
        &mut self.profiler
    }

    /// Bumped by [`Self::restart_particles`].
    pub fn particle_restarts(&self) -> u64 {
        self.particle_restarts
    }

    pub fn project(&self) -> &Project {
        &self.project
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Monotonic document change counter for authoring view caches.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes only when another project is opened, not on normal scene edits.
    pub fn document_generation(&self) -> u64 {
        self.document_generation
    }

    /// Shared authoring selection; never serialized into the game snapshot.
    pub fn selected(&self) -> Option<u32> {
        self.selection.last().copied()
    }

    /// A further component's node selects its object.
    pub fn select(&mut self, selected: Option<u32>) -> Result<()> {
        let selected = selected.map(|id| self.project.owner_of(id));
        if selected.is_some_and(|id| !self.project.scene.nodes.iter().any(|node| node.id == id)) {
            return Err(Error("unknown selected node".into()));
        }
        self.selection = selected.into_iter().collect();
        self.selected_file = None;
        Ok(())
    }

    /// All selected objects in selection order; the last is the primary.
    pub fn selection(&self) -> &[u32] {
        &self.selection
    }

    /// Change the selection like Unity: replace it, toggle objects
    /// (Ctrl+click) or add objects keeping the order (Shift+click ranges).
    pub fn select_with(&mut self, ids: &[u32], mode: SelectMode) -> Result<()> {
        let ids: Vec<u32> = ids.iter().map(|&id| self.project.owner_of(id)).collect();
        let ids = ids.as_slice();
        use std::collections::HashSet;
        let nodes = &self.project.scene.nodes;
        let known: HashSet<u32> = nodes.iter().map(|node| node.id).collect();
        if let Some(id) = ids.iter().find(|id| !known.contains(id)) {
            return Err(Error(format!("unknown selected node {id}")));
        }
        match mode {
            SelectMode::Replace => {
                let mut seen = HashSet::new();
                self.selection = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
            }
            SelectMode::Add => {
                // An object chosen again moves to the end.
                let mut seen = HashSet::new();
                let last = ids.iter().rev().filter(|id| seen.insert(**id));
                let mut last: Vec<u32> = last.copied().collect();
                last.reverse();
                self.selection.retain(|id| !seen.contains(id));
                self.selection.extend(last);
            }
            SelectMode::Toggle => {
                for &id in ids {
                    if self.selection.contains(&id) {
                        self.selection.retain(|selected| *selected != id);
                    } else {
                        self.selection.push(id);
                    }
                }
            }
        }
        if !self.selection.is_empty() {
            self.selected_file = None;
        }
        Ok(())
    }

    /// Copy objects (default: the selection) with children and components.
    pub fn copy_objects(&self, ids: Option<&[u32]>) -> Result<ObjectClip> {
        let clip = self
            .project
            .export_objects(ids.unwrap_or(&self.selection))?;
        let assets = clip.objects.iter().filter_map(|own| own.asset.as_deref());
        self.made_terrains.copied(assets);
        Ok(clip)
    }

    /// Write the files of a Terrain and remember that they are new.
    fn make_terrain(&mut self, candidate: &mut Project, id: u32) -> Result<()> {
        let folder = crate::authoring::terrain::folder(candidate, id);
        if !self.root.join(&folder).exists() {
            self.made_terrains.note(&self.root, folder);
        }
        crate::authoring::terrain::generate(&self.root, candidate, id)
    }

    /// Remove files of Terrains that no undo, redo or saved scene leads to.
    fn sweep_terrains(&mut self) {
        if self.made_terrains.is_empty() {
            return;
        }
        let mut made = std::mem::take(&mut self.made_terrains);
        let steps = self.history.undo.iter().chain(&self.history.redo);
        let steps = steps.filter_map(|step| match step {
            Step::Project(project, _) => Some(project.as_ref()),
            Step::Clips(_) | Step::Controller(..) => None,
        });
        let played = self.play.as_ref().map(|(project, _)| project);
        let all = [&self.project].into_iter().chain(played).chain(steps);
        let nodes = all.flat_map(|project| &project.scene.nodes);
        let swept = made.sweep(nodes.filter_map(|node| node.asset.as_deref()));
        self.made_terrains = made;
        if swept {
            self.files_changed();
        }
    }

    /// Paste a clip; the pasted roots become the selection (one undo step).
    pub fn paste_objects(&mut self, clip: &ObjectClip, target: PasteTarget) -> Result<Vec<u32>> {
        let (candidate, roots) = self.project.stage_paste(clip, target)?;
        self.check(&candidate)?;
        self.publish(candidate, true)?;
        self.selection = roots.clone();
        self.selected_file = None;
        Ok(roots)
    }

    /// Duplicate objects (default: the selection) next to the originals.
    pub fn duplicate(&mut self, ids: Option<&[u32]>) -> Result<Vec<u32>> {
        let clip = self.copy_objects(ids)?;
        self.paste_objects(&clip, PasteTarget::Beside)
    }

    pub fn selected_file(&self) -> Option<&FileSelection> {
        self.selected_file.as_ref()
    }

    /// Whether the project changed since it was last opened or saved.
    /// Changed animation clips count too.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
            || self.aside_is_dirty()
            || !self.unsaved_clips().is_empty()
            || !self.unsaved_controllers().is_empty()
    }

    /// Changes only on edits other than object transforms, names and
    /// parents (components, materials, added or deleted objects, undo).
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }

    /// Publish a validated candidate as a new revision and record the
    /// previous state for undo.
    fn publish(&mut self, mut candidate: Project, content: bool) -> Result<()> {
        candidate.settle_extras();
        self.keep_prefab_whole(&mut candidate)?;
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("project revision exhausted".into()))?;
        let previous = std::mem::replace(&mut self.project, candidate);
        let history = &mut self.history;
        let within = history.grouping && history.grouped;
        if !(within && matches!(history.undo.last(), Some(Step::Project(..)))) {
            history.record(Step::Project(Box::new(previous), self.followed.len()));
        }
        history.redo.clear();
        self.revision = revision;
        if content {
            self.content_revision = self.content_revision.wrapping_add(1);
        }
        self.sweep_terrains();
        self.share_materials();
        Ok(())
    }

    /// Add components of `kind` to objects with `add` (one at a time). An
    /// object that already has one gets another on a hidden node of its
    /// own; everything is one undo step, or nothing changes on an error.
    pub(crate) fn add_repeatable(
        &mut self,
        ids: &[u32],
        kind: axiom_project::Repeatable,
        mut add: impl FnMut(&mut Self, u32) -> Result<()>,
    ) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error("select objects for the component".into()));
        }
        let before = self.project.clone();
        let (revision, content) = (self.revision, self.content_revision);
        // The steps inside (an empty node, then its component) are not
        // undone on their own.
        let history = std::mem::take(&mut self.history);
        let result = ids.iter().try_for_each(|&id| {
            let id = self.project.owner_of(id);
            if !self.project.has_component(id, kind) {
                return add(self, id);
            }
            let (candidate, node) = self.project.stage_extra(id, kind)?;
            self.project = candidate;
            add(self, node)
        });
        self.history = history;
        let added = std::mem::replace(&mut self.project, before);
        (self.revision, self.content_revision) = (revision, content);
        result?;
        added.validated_scene()?;
        self.publish(added, true)
    }

    /// The selected objects, each followed by the nodes of its further
    /// components (gizmos and collider outlines).
    pub fn selection_parts(&self) -> Vec<u32> {
        self.selection
            .iter()
            .flat_map(|&id| std::iter::once(id).chain(self.project.extras_of(id)))
            .collect()
    }

    /// Start an edit group: following changes undo as one step (a gizmo
    /// drag). Groups do not nest; `end_edit_group` closes it.
    pub fn begin_edit_group(&mut self) {
        self.history.grouping = true;
        self.history.grouped = false;
    }

    pub fn end_edit_group(&mut self) {
        self.history.grouping = false;
        self.history.grouped = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    /// Where among the nodes of the scene each object is.
    fn places(&self) -> std::collections::HashMap<u32, usize> {
        let nodes = self.project.scene.nodes.iter().enumerate();
        nodes.map(|(place, node)| (node.id, place)).collect()
    }

    fn restore(&mut self, project: Project) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("project revision exhausted".into()))?;
        self.project = project;
        self.content_revision = self.content_revision.wrapping_add(1);
        let places = self.places();
        self.selection.retain(|id| places.contains_key(id));
        self.add_request = None;
        self.delete_request = None;
        Ok(())
    }

    /// Undo the last project change; false when there is nothing to undo.
    pub fn undo(&mut self) -> Result<bool> {
        self.end_edit_group();
        let Some(previous) = self.history.undo.pop() else {
            return Ok(false);
        };
        let current = self.step_to(previous)?;
        self.history.redo.push(current);
        Ok(true)
    }

    /// Go to another state; returns the one there was.
    fn step_to(&mut self, step: Step) -> Result<Step> {
        match step {
            Step::Project(project, since) => {
                let project = self.caught_up(*project, since);
                let current = std::mem::replace(&mut self.project, project.clone());
                self.restore(project)?;
                self.write_material_files();
                self.share_materials();
                Ok(Step::Project(Box::new(current), self.followed.len()))
            }
            Step::Clips(clips) => Ok(Step::Clips(self.swap_clips(clips))),
            Step::Controller(path, graph) => {
                let before = self.swap_controller(&path, graph)?;
                Ok(Step::Controller(path, before))
            }
        }
    }

    /// Redo the last undone change; false when there is nothing to redo.
    pub fn redo(&mut self) -> Result<bool> {
        self.end_edit_group();
        let Some(next) = self.history.redo.pop() else {
            return Ok(false);
        };
        let current = self.step_to(next)?;
        self.history.undo.push(current);
        Ok(true)
    }

    /// After undo/redo: material files used by the scene get the restored
    /// definitions, so a file and its objects never disagree.
    fn write_material_files(&mut self) {
        use axiom_assets::surfaces::MaterialFile;
        let mut written = false;
        let mut errors = Vec::new();
        for path in self.project.material_files() {
            let Some(material) = self.project.surfaces.materials.get(path) else {
                continue;
            };
            if MaterialFile::load(&self.root, path).ok().as_ref() == Some(material) {
                continue;
            }
            if let Err(error) = MaterialFile::save(&self.root, path, material) {
                errors.push((path.to_owned(), error));
            }
            written = true;
        }
        for (path, error) in errors {
            self.log(
                LogLevel::Error,
                "editor",
                format!("Материал {path} не записан: {error}"),
                Some(path),
                None,
            );
        }
        if written {
            self.files_changed();
        }
    }

    /// Create a material file with default settings; returns its path.
    pub fn create_material_file(&mut self, folder: &str, name: &str) -> Result<String> {
        use axiom_assets::surfaces::{validate_name, MaterialFile, SurfaceMaterial};
        validate_name(name)?;
        let folder = folder.trim_matches('/');
        let path = if folder.is_empty() {
            format!("{name}.amat")
        } else {
            format!("{folder}/{name}.amat")
        };
        axiom_assets::surfaces::validate_path(&path)?;
        std::fs::create_dir_all(self.root.join(folder))
            .map_err(|error| Error(error.to_string()))?;
        crate::authoring::files::resolve(&self.root, folder, true)?;
        if self.root.join(&path).exists() {
            return Err(Error(format!("{path} already exists")));
        }
        MaterialFile::save(&self.root, &path, &SurfaceMaterial::default())?;
        self.files_changed();
        Ok(path)
    }

    /// Save a named material as `Materials/<name>.amat`; its objects use the
    /// file from now on.
    pub fn export_material(&mut self, name: &str) -> Result<String> {
        std::fs::create_dir_all(self.root.join("Materials"))
            .map_err(|error| Error(error.to_string()))?;
        let path = format!("Materials/{name}.amat");
        let candidate = self
            .project
            .stage_export_material(&self.root, name, &path)?;
        self.files_changed();
        self.commit_component(candidate)?;
        Ok(path)
    }

    /// Ask the editor to open a scene file of the asset root. The UI asks
    /// about unsaved changes first; then this is true. The control channel
    /// may discard them, and its reply comes once the scene is open.
    pub fn request_open(&mut self, relative: &str, discard: bool) -> Result<bool> {
        let path = crate::authoring::files::resolve(&self.root, relative, false)?;
        if !path.is_file() || crate::authoring::files::kind(relative, false) != "scene" {
            return Err(Error("not a scene file (.ascene, .axiom.json)".into()));
        }
        let direct = self.window == WindowDesk::Open;
        if discard && !direct {
            return Err(Error(
                "only the editor's control channel (--control-stdio) may discard changes".into(),
            ));
        }
        let waits = self.is_dirty() && !discard;
        if direct && !waits {
            self.open_request = None;
            self.ask_window(WindowRequest::Open(path))?;
        } else {
            self.open_request = Some(path);
        }
        Ok(waits)
    }

    /// Let the next command ask the window for something
    /// ([`Self::ask_window`]). The control channel does so for each request
    /// and then takes what was asked.
    pub(crate) fn receive_window_request(&mut self) {
        self.window = WindowDesk::Open;
    }

    pub(crate) fn take_window_request(&mut self) -> Option<WindowRequest> {
        match std::mem::take(&mut self.window) {
            WindowDesk::Asked(request) => Some(request),
            _ => None,
        }
    }

    /// Whether the control channel asks now.
    pub(crate) fn hears_control(&self) -> bool {
        self.window == WindowDesk::Open
    }

    /// Ask the editor's window for something only it can do. Refused for
    /// callers other than the control channel (plugins, the agent).
    pub(crate) fn ask_window(&mut self, request: WindowRequest) -> Result<()> {
        if self.window != WindowDesk::Open {
            return Err(Error(
                "only the editor's control channel (--control-stdio) can do this".into(),
            ));
        }
        self.window = WindowDesk::Asked(request);
        Ok(())
    }

    pub fn take_open_request(&mut self) -> Option<PathBuf> {
        self.open_request.take()
    }

    /// Ask the editor to delete a resource; the UI shows a confirmation.
    pub fn request_delete_file(&mut self, relative: &str) -> Result<()> {
        crate::authoring::files::resolve(&self.root, relative, false)?;
        self.file_delete_request = Some(relative.to_owned());
        Ok(())
    }

    pub fn take_file_delete_request(&mut self) -> Option<String> {
        self.file_delete_request.take()
    }

    pub(crate) fn file_listing(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<crate::project_commands::FileListing>> {
        self.files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Forget the cached listing after a file operation.
    pub(crate) fn files_changed(&self) {
        *self.file_listing() = None;
    }

    /// Files the scene shows were written anew: it is read again, though the
    /// project did not change.
    pub(crate) fn show_again(&mut self) {
        let clean = self.revision == self.saved_revision;
        self.revision = self.revision.wrapping_add(1);
        self.content_revision = self.content_revision.wrapping_add(1);
        if clean {
            self.saved_revision = self.revision;
        }
    }

    /// Publish the project after a resource moved from `from` to `to`
    /// (both relative); the active scene path and selection follow it.
    pub(crate) fn relocated(
        &mut self,
        candidate: Option<Project>,
        from: &Path,
        to: &Path,
    ) -> Result<()> {
        if let Some(candidate) = candidate {
            self.commit_component(candidate)?;
            // Earlier states refer to files that no longer exist there.
            self.history = History::default();
        }
        let (old, new) = (self.root.join(from), self.root.join(to));
        if let Some(path) = &self.path {
            if let Ok(rest) = path.strip_prefix(&old) {
                self.path = Some(new.join(rest));
            }
        }
        if let Some(file) = &mut self.selected_file {
            if let Ok(rest) = file.relative_path.strip_prefix(from) {
                file.relative_path = to.join(rest);
            }
        }
        self.prefab_moved(from, to);
        if let Err(error) = self.script_menu.moved(&self.root, from, to) {
            self.log_script_menu(error);
        }
        self.files_changed();
        Ok(())
    }

    /// Starred and recent scripts of this project (Add Component).
    pub(crate) fn script_menu(&self) -> &crate::authoring::script_menu::ScriptMenu {
        &self.script_menu
    }

    pub(crate) fn set_script_favorite(&mut self, path: &str, favorite: bool) -> Result<()> {
        if favorite {
            Project::script_asset_path(&self.root, path)?;
        }
        self.script_menu.set_favorite(&self.root, path, favorite)
    }

    pub(crate) fn set_script_sort(
        &mut self,
        sort: crate::authoring::script_menu::Sort,
    ) -> Result<()> {
        self.script_menu.set_sort(&self.root, sort)
    }

    /// A script was added from Add Component: list it under Недавние.
    pub(crate) fn script_used(&mut self, path: &str) {
        if let Err(error) = self.script_menu.used(&self.root, path) {
            self.log_script_menu(error);
        }
    }

    /// The lists are a convenience: failing to keep them stops nothing.
    fn log_script_menu(&mut self, error: Error) {
        self.log(
            LogLevel::Warning,
            "editor",
            format!("Списки скриптов не сохранены: {error}"),
            None,
            None,
        );
    }

    /// A resource (relative path) was deleted.
    pub(crate) fn file_removed(&mut self, relative: &Path) {
        if self
            .selected_file
            .as_ref()
            .is_some_and(|file| file.relative_path.starts_with(relative))
        {
            self.selected_file = None;
        }
        self.files_changed();
    }

    /// Select a real resource without opening, parsing or executing it.
    pub fn select_file(&mut self, relative: &Path) -> Result<()> {
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(Error("expected a relative resource path".into()));
        }
        let canonical = self
            .root
            .join(relative)
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let relative_path = canonical
            .strip_prefix(&self.root)
            .map_err(|_| Error("resource is outside project root".into()))?
            .to_path_buf();
        let metadata = canonical
            .metadata()
            .map_err(|error| Error(error.to_string()))?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(Error("resource is not a file or folder".into()));
        }
        self.selection.clear();
        self.selected_file = Some(FileSelection {
            relative_path,
            size: if metadata.is_file() {
                metadata.len()
            } else {
                0
            },
            directory: metadata.is_dir(),
        });
        Ok(())
    }

    /// Edit one authoritative node atomically. The scene and native rules
    /// validate the candidate before its revision is published.
    pub fn edit_node(&mut self, id: u32, name: String, transform: Transform) -> Result<()> {
        let node = self
            .project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .ok_or_else(|| Error("unknown node".into()))?;
        if node.name == name && self.records(id)? {
            return self.pose_node(id, transform);
        }
        if node.name == name && node.transform == transform {
            return Ok(());
        }
        let mut candidate = self.project.clone();
        let node = candidate
            .scene
            .nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or_else(|| Error("unknown node".into()))?;
        node.name = name;
        node.transform = transform;
        candidate.validated_scene()?;
        self.publish(candidate, false)?;
        Ok(())
    }

    /// Switch an object on or off at the start.
    pub fn set_active(&mut self, id: u32, active: bool) -> Result<()> {
        if self.project.inactive.contains(&id) != active {
            return Ok(());
        }
        let candidate = self.project.stage_active(id, active)?;
        self.publish(candidate, false)
    }

    /// Give an object a tag, or take it away (empty).
    pub fn set_tag(&mut self, id: u32, tag: &str) -> Result<()> {
        if self.project.tags.get(&id).map_or("", String::as_str) == tag.trim() {
            return Ok(());
        }
        let candidate = self.project.stage_tag(id, tag)?;
        self.publish(candidate, false)
    }

    /// Set several objects' local transforms as one change.
    pub fn edit_transforms(&mut self, items: Vec<(u32, Transform)>) -> Result<()> {
        if items.is_empty() || items.len() > axiom_scene::MAX_NODES {
            return Err(Error(format!(
                "expected 1 to {} transforms",
                axiom_scene::MAX_NODES
            )));
        }
        let mut candidate = self.project.clone();
        let mut changed = false;
        let places = self.places();
        let mut recorded = Vec::new();
        for (id, transform) in items {
            if self.records(id)? {
                recorded.push((id, transform));
                continue;
            }
            let place = places
                .get(&id)
                .ok_or_else(|| Error(format!("no object {id}")))?;
            let node = &mut candidate.scene.nodes[*place];
            changed |= node.transform != transform;
            node.transform = transform;
        }
        if !recorded.is_empty() {
            self.pose_nodes(recorded)?;
        }
        if !changed {
            return Ok(());
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    /// One transient action queue shared by the scene and hierarchy.
    pub fn request_add_object(&mut self, parent: Option<u32>) {
        self.add_request = Some(AddRequest {
            parent,
            generation: self.document_generation,
        });
    }

    pub fn take_add_request(&mut self) -> Option<AddRequest> {
        self.add_request.take()
    }

    /// The open Add Object window's target, shared with its WASM provider.
    pub fn catalog_target(&self) -> Option<AddRequest> {
        self.catalog_target
    }

    /// Set by the window host on open; cleared on close (also by the
    /// provider through `project_session.close_add_object`).
    pub fn set_catalog_target(&mut self, target: Option<AddRequest>) {
        self.catalog_target = target;
    }

    /// Where the Scene view looks, for new objects of the Add Object window.
    pub fn view_point(&self) -> [f32; 3] {
        self.view_point
    }

    pub(crate) fn set_view_point(&mut self, point: glam::Vec3) {
        if point.is_finite() {
            // Neat numbers in the Inspector.
            self.view_point = point.to_array().map(|v| (v * 1000.0).round() / 1000.0);
        }
    }

    /// Ask the Scene view to show an object whole.
    pub fn request_frame(&mut self, id: u32) -> Result<()> {
        if !self.project.objects().any(|node| node.id == id) {
            return Err(Error(format!("no object {id}")));
        }
        self.frame_request = Some(id);
        Ok(())
    }

    pub(crate) fn take_frame_request(&mut self) -> Option<u32> {
        self.frame_request.take()
    }

    /// [`Self::add_object_at`] where such an object always is at first.
    pub fn add_object(&mut self, request: AddRequest, kind: ObjectType) -> Result<u32> {
        self.add_object_at(request, kind, None)
    }

    /// Create an object and select it. `at` is a point of the world, above
    /// which cameras and lamps are put; for a child it is a place in its
    /// parent, taken as it is. Objects of the interface have their own places.
    pub fn add_object_at(
        &mut self,
        request: AddRequest,
        kind: ObjectType,
        at: Option<[f32; 3]>,
    ) -> Result<u32> {
        if at.is_some_and(|at| !at.iter().all(|v| v.is_finite() && v.abs() <= 1e5)) {
            return Err(Error(
                "the place of an object is three numbers up to 100000".into(),
            ));
        }
        if request.generation != self.document_generation {
            return Err(Error("the project changed; reopen Add Object".into()));
        }
        if request
            .parent
            .is_some_and(|id| !self.project.scene.nodes.iter().any(|node| node.id == id))
        {
            return Err(Error("unknown object parent".into()));
        }
        let id = self
            .project
            .high_id
            .checked_add(1)
            .ok_or_else(|| Error("node IDs exhausted".into()))?;
        if let ObjectType::Interface(element) = kind {
            return self.add_element(element, request.parent);
        }
        let mut candidate = self.project.clone();
        let mut transform = Transform::default();
        let asset = match kind {
            ObjectType::Camera => {
                transform.translation = [0.0, 2.0, 8.0];
                candidate.empty_nodes.insert(id);
                candidate
                    .cameras
                    .components
                    .insert(id, CameraSettings::default());
                if candidate.cameras.main.is_none() {
                    candidate.cameras.main = Some(id);
                }
                None
            }
            ObjectType::Empty => {
                candidate.empty_nodes.insert(id);
                None
            }
            ObjectType::Light(light) => {
                let degrees = |x: f32, y: f32| [x.to_radians(), y.to_radians(), 0.0];
                (transform.translation, transform.rotation) = match light {
                    // Like Unity's default sun: from above, at an angle.
                    axiom_project::LightKind::Directional => {
                        ([0.0, 3.0, 0.0], degrees(-50.0, -30.0))
                    }
                    axiom_project::LightKind::Point => ([0.0, 2.0, 0.0], [0.0; 3]),
                    axiom_project::LightKind::Spot => ([0.0, 4.0, 0.0], degrees(-90.0, 0.0)),
                };
                candidate.empty_nodes.insert(id);
                candidate
                    .lights
                    .components
                    .insert(id, axiom_project::LightSettings::new(light));
                None
            }
            ObjectType::Particles => {
                transform.translation = [0.0, 0.5, 0.0];
                candidate.empty_nodes.insert(id);
                candidate
                    .particles
                    .components
                    .insert(id, axiom_project::ParticleSettings::default());
                None
            }
            ObjectType::EventSystem => {
                if let Some(other) = candidate.events.event_system() {
                    return Err(Error(format!(
                        "the scene already has an Event System (object {other})"
                    )));
                }
                candidate.empty_nodes.insert(id);
                candidate
                    .events
                    .event_systems
                    .insert(id, axiom_project::EventSystemSettings::default());
                candidate
                    .events
                    .input_modules
                    .insert(id, axiom_project::InputModuleSettings::default());
                None
            }
            ObjectType::Canvas | ObjectType::Interface(_) => {
                give_canvas(&mut candidate, id);
                None
            }
            ObjectType::Audio => {
                transform.translation = [0.0, 1.0, 0.0];
                candidate.empty_nodes.insert(id);
                candidate
                    .audio
                    .components
                    .insert(id, axiom_project::AudioSourceSettings::default());
                None
            }
            ObjectType::Mesh(primitive) => {
                let path = primitive.path().to_owned();
                candidate
                    .visual
                    .materials
                    .entry(path.clone())
                    .or_insert_with(|| {
                        axiom_assets::surfaces::SurfaceMaterial::default().settings()
                    });
                Some(path)
            }
        };
        let interface =
            matches!(kind, ObjectType::Canvas) || under_canvas(&candidate, request.parent);
        if let Some(at) = at.filter(|_| !interface) {
            transform.translation = match request.parent {
                Some(_) => at,
                None => std::array::from_fn(|axis| at[axis] + transform.translation[axis]),
            };
        }
        candidate.high_id = id;
        candidate.scene.nodes.push(Node {
            id,
            name: format!("{} {id}", crate::i18n::t(kind.name())),
            parent: request.parent,
            transform,
            asset,
        });
        match kind {
            // Like Unity: a Canvas brings an Event System when there is none.
            ObjectType::Canvas => add_event_system(&mut candidate)?,
            // An empty object under a Canvas is a UI object.
            ObjectType::Empty if under_canvas(&candidate, request.parent) => {
                candidate.ui.rect_transforms.insert(id, Default::default());
            }
            _ => {}
        }
        // It names no file of the project, so none has to be read.
        candidate.validated_scene()?;
        self.publish(candidate, true)?;
        self.selection = vec![id];
        self.selected_file = None;
        Ok(id)
    }

    /// A ready element of the interface: in the parent when that is on a
    /// canvas, or on the first canvas, or on a new one. One undo step.
    fn add_element(
        &mut self,
        element: crate::interface_objects::Element,
        parent: Option<u32>,
    ) -> Result<u32> {
        let mut candidate = self.project.clone();
        let inactive = candidate.inactive_objects();
        let screen = |id: &u32| {
            let canvas = candidate.ui.canvases.get(id);
            canvas.is_some_and(|own| own.render_mode != axiom_game::ui::RenderMode::WorldSpace)
                && !inactive.contains(id)
        };
        let nodes = candidate.scene.nodes.iter().map(|node| node.id);
        let first = nodes.into_iter().find(screen);
        let parent = match parent
            .filter(|_| under_canvas(&candidate, parent))
            .or(first)
        {
            Some(parent) => parent,
            None => {
                let id = candidate.high_id.checked_add(1);
                let id = id.ok_or_else(|| Error("node IDs exhausted".into()))?;
                candidate.high_id = id;
                give_canvas(&mut candidate, id);
                candidate.scene.nodes.push(Node {
                    id,
                    name: format!("{} {id}", crate::i18n::t(ObjectType::Canvas.name())),
                    parent: None,
                    transform: Transform::default(),
                    asset: None,
                });
                id
            }
        };
        add_event_system(&mut candidate)?;
        let id = crate::interface_objects::add(&mut candidate, element, parent)?;
        candidate.validated_scene()?;
        self.publish(candidate, true)?;
        self.selection = vec![id];
        self.selected_file = None;
        Ok(id)
    }

    /// Move an object in the hierarchy. The payload is guarded against stale project
    /// revisions and the candidate preserves world transforms before validation.
    pub fn reparent_object(
        &mut self,
        id: u32,
        parent: Option<u32>,
        generation: u64,
        revision: u64,
    ) -> Result<()> {
        if generation != self.document_generation || revision != self.revision {
            return Err(Error("the project changed; drag the object again".into()));
        }
        let candidate = self.project.stage_reparent(id, parent)?;
        if candidate.scene == self.project.scene {
            self.selection = vec![id];
            self.selected_file = None;
            return Ok(());
        }
        self.publish(candidate, false)?;
        self.selection = vec![id];
        self.selected_file = None;
        Ok(())
    }

    /// Edit camera settings through the same validated document transaction.
    pub fn edit_camera(&mut self, id: u32, settings: CameraSettings, main: bool) -> Result<()> {
        let mut candidate = self.project.clone();
        let current = candidate
            .cameras
            .components
            .get_mut(&id)
            .ok_or_else(|| Error("unknown camera".into()))?;
        *current = settings;
        if main {
            candidate.cameras.main = Some(id);
        } else if candidate.cameras.main == Some(id) {
            candidate.cameras.main = None;
        }
        if candidate.cameras == self.project.cameras {
            return Ok(());
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)?;
        Ok(())
    }

    /// Give objects a Camera (Add Component › Рендеринг › Camera);
    /// one undo step.
    pub fn add_camera(&mut self, ids: &[u32]) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error("select objects for the Camera".into()));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.cameras.components.contains_key(&id) {
                return Err(Error("the object already has a Camera".into()));
            }
            give_camera(&mut candidate, id);
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    pub fn remove_camera(&mut self, id: u32) -> Result<()> {
        let mut candidate = self.project.clone();
        if candidate.cameras.components.remove(&id).is_none() {
            return Err(Error("the object has no Camera".into()));
        }
        if candidate.cameras.main == Some(id) {
            candidate.cameras.main = None;
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    /// Give objects a (point) Light; one undo step.
    pub fn add_light(&mut self, ids: &[u32]) -> Result<()> {
        if ids.is_empty() || ids.len() > 64 {
            return Err(Error("select objects for the Light".into()));
        }
        let mut candidate = self.project.clone();
        for &id in ids {
            if candidate.lights.components.contains_key(&id) {
                return Err(Error("the object already has a Light".into()));
            }
            candidate.lights.components.insert(
                id,
                axiom_project::LightSettings::new(axiom_project::LightKind::Point),
            );
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    pub fn remove_light(&mut self, id: u32) -> Result<()> {
        let mut candidate = self.project.clone();
        if candidate.lights.components.remove(&id).is_none() {
            return Err(Error("the object has no Light".into()));
        }
        candidate.validated_scene()?;
        self.publish(candidate, false)
    }

    /// Edit an object's Light component.
    pub fn edit_light(&mut self, id: u32, settings: axiom_project::LightSettings) -> Result<()> {
        if self.project.lights.components.get(&id) == Some(&settings) {
            return Ok(());
        }
        let candidate = self.project.stage_light(id, settings)?;
        self.publish(candidate, false)
    }

    /// Apply Lighting-window settings (sun, environment, post, shadows).
    pub fn set_lighting(&mut self, settings: axiom_project::LightingSettings) -> Result<()> {
        if self.project.lighting_settings() == settings {
            return Ok(());
        }
        let candidate = self.project.stage_lighting(settings)?;
        self.publish(candidate, false)
    }

    /// Add or edit the authoritative collider, retaining the object itself.
    pub fn set_collider(&mut self, id: u32, spec: BodySpec) -> Result<()> {
        if self.project.collider(id) == Some(&spec) {
            return Ok(());
        }
        let candidate = self.project.stage_collider(id, Some(spec))?;
        self.commit_component(candidate)
    }

    /// Removal is bound to the exact revision confirmed in Inspector.
    pub fn remove_collider(&mut self, id: u32, generation: u64, revision: u64) -> Result<()> {
        if generation != self.document_generation || revision != self.revision {
            return Err(Error(
                "the project changed; confirm collider removal again".into(),
            ));
        }
        let candidate = self.project.stage_collider(id, None)?;
        self.commit_component(candidate)
    }

    fn commit_component(&mut self, candidate: Project) -> Result<()> {
        self.publish(candidate, true)?;
        Ok(())
    }

    pub fn set_script(&mut self, id: u32, path: Option<String>) -> Result<()> {
        let candidate = self.project.stage_script(id, path)?;
        if let Some(first) = candidate.scripts_of(id).first() {
            self.check_script(&first.path)?;
        }
        self.commit_component(candidate)
    }

    /// A script file that loads (valid source, fields and order).
    fn check_script(&self, path: &str) -> Result<axiom_game::script_fields::ScriptInfo> {
        let source = Project::read_script(&self.root, path)?;
        Project::read_libraries(&self.root, path, &source)?;
        axiom_game::behaviors::script_info(&source)
            .map_err(|error| Error(format!("{path}: {error}")))
    }

    /// Add a script component at the end of the object's scripts; the same
    /// script may be added several times. One undo step.
    pub fn add_script(&mut self, id: u32, path: String) -> Result<()> {
        self.check_script(&path)?;
        let candidate = self.project.stage_add_script(id, path)?;
        self.commit_component(candidate)
    }

    /// Remove the script component in `slot`.
    pub fn remove_script(&mut self, id: u32, slot: usize) -> Result<()> {
        let candidate = self.project.stage_script_slot(id, slot, None)?;
        self.commit_component(candidate)
    }

    /// Move a script component among the object's scripts.
    pub fn move_script(&mut self, id: u32, slot: usize, to: usize) -> Result<()> {
        let candidate = self.project.stage_move_script(id, slot, to)?;
        self.commit_component(candidate)
    }

    fn script_component(&self, id: u32, slot: usize) -> Result<axiom_project::ScriptComponent> {
        self.project
            .scripts_of(id)
            .get(slot)
            .cloned()
            .ok_or_else(|| Error(format!("object {id} has no script {slot}")))
    }

    /// Turn a script component on or off (Unity's checkbox).
    pub fn set_script_enabled(&mut self, id: u32, slot: usize, enabled: bool) -> Result<()> {
        let mut component = self.script_component(id, slot)?;
        component.enabled = enabled;
        let candidate = self.project.stage_script_slot(id, slot, Some(component))?;
        self.commit_component(candidate)
    }

    /// Replace the script of a component; field values whose field the
    /// new script also declares (with a fitting value) are kept.
    pub fn set_script_path(&mut self, id: u32, slot: usize, path: String) -> Result<()> {
        let info = self.check_script(&path)?;
        let mut component = self.script_component(id, slot)?;
        component.path = path;
        component.fields.retain(|name, value| {
            info.fields.iter().any(|spec| {
                spec.name == *name
                    && axiom_game::script_fields::check_value(spec, &stored_to_runtime(value))
                        .is_ok()
            })
        });
        let candidate = self.project.stage_script_slot(id, slot, Some(component))?;
        self.commit_component(candidate)
    }

    /// Set a public field of a script component on this object (checked
    /// against the field's type); None returns it to the script's default.
    pub fn set_script_field(
        &mut self,
        id: u32,
        slot: usize,
        name: &str,
        value: Option<serde_json::Value>,
    ) -> Result<()> {
        let mut component = self.script_component(id, slot)?;
        let info = self.check_script(&component.path)?;
        let spec = info
            .fields
            .iter()
            .find(|spec| spec.name == name)
            .ok_or_else(|| Error(format!("{} has no field {name}", component.path)))?;
        match value {
            None => {
                component.fields.remove(name);
            }
            Some(value) => {
                let value =
                    axiom_game::script_fields::check_value(spec, &stored_to_runtime(&value))?;
                // A data field takes a data asset of its script.
                if let (axiom_game::script_fields::FieldKind::Data, Some(path)) =
                    (spec.kind, value.as_str().filter(|path| !path.is_empty()))
                {
                    let asset = Project::read_data_asset(&self.root, path)?;
                    let script = asset.script.rsplit('/').next().unwrap_or(&asset.script);
                    let wanted = spec.asset.as_deref().unwrap_or_default();
                    if script.trim_end_matches(".rhai") != wanted {
                        return Err(Error(format!(
                            "{path} holds {}, not {wanted}",
                            asset.script
                        )));
                    }
                }
                // Object references are stored as {"id": n} so copies and
                // prefabs can remap them.
                let value = match (spec.kind, value.as_u64()) {
                    (axiom_game::script_fields::FieldKind::Object, Some(object)) => {
                        let object =
                            u32::try_from(object).map_err(|_| Error("bad object id".into()))?;
                        if !self
                            .project
                            .scene
                            .nodes
                            .iter()
                            .any(|node| node.id == object)
                        {
                            return Err(Error(format!("no object {object}")));
                        }
                        serde_json::json!({ "id": object })
                    }
                    _ => value,
                };
                component.fields.insert(name.to_owned(), value);
            }
        }
        let candidate = self.project.stage_script_slot(id, slot, Some(component))?;
        self.commit_component(candidate)
    }

    pub fn convert_legacy_gameplay(&mut self, generation: u64, revision: u64) -> Result<()> {
        if generation != self.document_generation || revision != self.revision {
            return Err(Error("project changed; confirm conversion again".into()));
        }
        let candidate = self.project.stage_script_conversion()?;
        self.commit_component(candidate)
    }

    pub fn script_source_changed(&mut self) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("project revision exhausted".into()))?;
        Ok(())
    }

    pub fn new_material(&mut self, id: u32, name: String) -> Result<()> {
        let candidate = self.project.stage_new_material(
            id,
            name,
            axiom_assets::surfaces::SurfaceMaterial::default(),
        )?;
        self.check(&candidate)?;
        self.commit_component(candidate)
    }

    /// Assign a named material or a material file (`.amat` path, read now).
    pub fn assign_material(&mut self, id: u32, name: Option<String>) -> Result<()> {
        use axiom_assets::surfaces::{is_material_file, MaterialFile};
        let candidate = match name {
            Some(path) if is_material_file(&path) => {
                let material = MaterialFile::load(&self.root, &path)?;
                self.project
                    .stage_assign_material_file(id, &path, material)?
            }
            name => self.project.stage_assign_material(id, name)?,
        };
        self.check(&candidate)?;
        self.commit_component(candidate)
    }

    /// Edit a material by name. A material file (`.amat` path) is written
    /// at once; objects using it update in the same undo step.
    pub fn edit_material(
        &mut self,
        name: &str,
        material: axiom_assets::surfaces::SurfaceMaterial,
    ) -> Result<()> {
        use axiom_assets::surfaces::{is_material_file, MaterialFile};
        if is_material_file(name) {
            crate::authoring::files::resolve(&self.root, name, false)?;
            let candidate = match self.project.stage_edit_material(name, material.clone()) {
                Ok(candidate) => Some(candidate),
                // Not used by this scene: only the file changes.
                Err(_) if !self.project.surfaces.materials.contains_key(name) => None,
                Err(error) => return Err(error),
            };
            if let Some(candidate) = &candidate {
                self.check(candidate)?;
            } else {
                material.load_textures(&self.root)?;
            }
            MaterialFile::save(&self.root, name, &material)?;
            self.files_changed();
            let result = match candidate {
                Some(candidate) if candidate.surfaces != self.project.surfaces => {
                    self.commit_component(candidate)
                }
                _ => Ok(()),
            };
            self.with_scene(|session| session.material_in_game(name, &material));
            return result;
        }
        let candidate = self.project.stage_edit_material(name, material)?;
        if candidate.surfaces == self.project.surfaces {
            return Ok(());
        }
        self.check(&candidate)?;
        self.commit_component(candidate)
    }

    /// A material file was written while the game runs: what scripts made has
    /// it too, though the scene may not.
    fn material_in_game(&mut self, name: &str, material: &axiom_assets::surfaces::SurfaceMaterial) {
        let differs = |project: &Project| {
            let own = project.surfaces.materials.get(name);
            own.is_some_and(|own| own != material)
        };
        for joined in &mut self.joined {
            if differs(joined) {
                let project = std::sync::Arc::make_mut(joined);
                let materials = &mut project.surfaces.materials;
                materials.insert(name.to_owned(), material.clone());
            }
        }
        // One that the scene has came with its own change.
        let shown = self.shown.as_ref();
        if shown.is_some_and(|(revision, shown)| *revision == self.revision && differs(shown)) {
            self.show_again();
        }
    }

    pub fn request_delete(&mut self, id: u32) {
        self.request_delete_many(vec![id]);
    }

    /// Ask the host to delete objects (confirming gameplay changes).
    pub fn request_delete_many(&mut self, ids: Vec<u32>) {
        if ids.is_empty() {
            return;
        }
        self.delete_request = Some(DeleteRequest {
            ids,
            generation: self.document_generation,
        });
    }

    pub fn take_delete_request(&mut self) -> Option<DeleteRequest> {
        self.delete_request.take()
    }

    pub fn prepare_delete(&self, request: DeleteRequest) -> Result<PreparedDeletion> {
        if request.generation != self.document_generation {
            return Err(Error("the project changed; select the object again".into()));
        }
        // Delete each object in turn; descendants of an earlier one are gone.
        let mut candidate = self.project.clone();
        let mut impact = DeletionImpact::default();
        if request.ids.is_empty() {
            return Err(Error("nothing to delete".into()));
        }
        for id in request.ids {
            if !self.project.scene.nodes.iter().any(|node| node.id == id) {
                return Err(Error(format!("unknown object {id}")));
            }
            // Already removed with an ancestor earlier in the request.
            if !candidate.scene.nodes.iter().any(|node| node.id == id) {
                continue;
            }
            let (next, step) = candidate.stage_delete(id)?;
            candidate = next;
            impact.nodes.extend(step.nodes);
            impact.bodies += step.bodies;
            impact.animation_tracks += step.animation_tracks;
            impact.pickups += step.pickups;
            impact.script_rules.extend(step.script_rules);
            impact.player_removed |= step.player_removed;
            impact.physics_only |= step.physics_only;
            impact.native_bindings |= step.native_bindings;
        }
        Ok(PreparedDeletion {
            candidate,
            impact,
            generation: self.document_generation,
            revision: self.revision,
        })
    }

    /// The non-interactive path must not silently discard gameplay logic.
    pub fn delete_object(&mut self, request: DeleteRequest) -> Result<()> {
        let prepared = self.prepare_delete(request)?;
        if prepared.impact().requires_confirmation() {
            return Err(Error(
                "deletion changes gameplay; confirmation required".into(),
            ));
        }
        self.commit_delete(prepared)
    }

    /// Publish the exact staged candidate after any necessary confirmation.
    pub fn commit_delete(&mut self, prepared: PreparedDeletion) -> Result<()> {
        if !prepared.is_current(self) {
            return Err(Error("the project changed; retry deletion".into()));
        }
        let removed = prepared.impact.nodes;
        self.publish(prepared.candidate, true)?;
        if self.selection.iter().any(|id| removed.contains(id)) {
            self.selection.retain(|id| !removed.contains(id));
        }
        if self
            .add_request
            .is_some_and(|request| request.parent.is_some_and(|id| removed.contains(&id)))
        {
            self.add_request = None;
        }
        Ok(())
    }

    /// Add a native cube to the authoritative project, not a viewport-only object.
    pub fn add_cube(&mut self) -> Result<u32> {
        let id = self
            .project
            .high_id
            .checked_add(1)
            .ok_or_else(|| Error("node IDs exhausted".into()))?;
        let mut candidate = self.project.clone();
        candidate.high_id = id;
        candidate.scene.nodes.push(Node {
            id,
            name: format!("Cube {id}"),
            parent: None,
            transform: Transform {
                translation: [0.0, 0.5, 0.0],
                ..Default::default()
            },
            asset: None,
        });
        candidate.validated_scene()?;
        self.publish(candidate, true)?;
        Ok(id)
    }

    /// Validate the complete candidate and its real assets before publication.
    pub fn open(&mut self, path: &Path, root: &Path) -> Result<()> {
        let root = asset_root(root)?;
        let path = path
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let project = Project::load(&path)?.renewed(&root);
        // Prefabs may have been edited since.
        let (project, prefab_errors) = project.follow_prefabs(&root);
        // Material files may have changed since the scene was saved.
        let (project, material_errors) = project.refresh_material_files(&root);
        // Files that are gone do not take the scene with them.
        project.validate_but(&root, || project.lost_files(&root))?;
        let lost = project.lost_files(&root);
        self.replace(project, root, Some(path), material_errors)?;
        for error in prefab_errors {
            let text = format!("Экземпляры префаба не обновлены: {error}");
            self.log(LogLevel::Error, "editor", text, None, None);
        }
        for lost in lost {
            let text = lost.error;
            self.log(LogLevel::Error, "editor", text, Some(lost.path), None);
        }
        Ok(())
    }

    /// Write down how instances belong to their prefabs, for the time the
    /// scene is closed. No edit: nothing that is seen changes.
    fn record_links(&mut self) {
        let mut project = self.project.clone();
        project.record_prefab_links(&mut |path| self.cached_prefab(path).ok());
        self.project = project;
    }

    /// The files of a changed scene: all there and in order, but for those
    /// the scene had lost before. What [`Project::save`] wants to know.
    pub(crate) fn check(
        &self,
        candidate: &Project,
    ) -> Result<std::collections::BTreeMap<String, bool>> {
        candidate.validate_but(&self.root, || self.project.lost_files(&self.root))
    }

    /// Switch to a new, unsaved empty scene in the asset root `root`
    /// (opening a project that has no scene yet).
    pub fn open_empty(&mut self, root: &Path) -> Result<()> {
        let root = asset_root(root)?;
        let project = Project::new_scene(&root)?;
        self.replace(project, root, None, Vec::new())
    }

    fn replace(
        &mut self,
        project: Project,
        root: PathBuf,
        path: Option<PathBuf>,
        material_errors: Vec<String>,
    ) -> Result<()> {
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error("project revision exhausted".into()))?;
        let document_generation = self
            .document_generation
            .checked_add(1)
            .ok_or_else(|| Error("document generation exhausted".into()))?;
        *self = Self {
            project,
            root,
            path,
            revision,
            document_generation,
            selection: Vec::new(),
            selected_file: None,
            add_request: None,
            catalog_target: None,
            bringing: None,
            view_point: [0.0; 3],
            frame_request: None,
            delete_request: None,
            saved_revision: revision,
            open_request: None,
            window: Default::default(),
            file_delete_request: None,
            files: Default::default(),
            brief_lists: Default::default(),
            history: History::default(),
            made_terrains: Default::default(),
            content_revision: self.content_revision.wrapping_add(1),
            console: std::mem::take(&mut self.console),
            play: None,
            shown: None,
            joined: Vec::new(),
            other_scene: None,
            live_transforms: Default::default(),
            prefab_cache: Default::default(),
            clip_cache: Default::default(),
            animator_reports: Default::default(),
            animator_preview: None,
            animation: None,
            clip_edits: Default::default(),
            clip_saved: Default::default(),
            animation_asked: false,
            clip_version: 0,
            controllers: Default::default(),
            pose_version: 0,
            settings_cache: Default::default(),
            skin_cache: Default::default(),
            nav_floors: Default::default(),
            tile_brush: None,
            script_menu: std::mem::take(&mut self.script_menu),
            prefab_mode: None,
            prefab_auto_save: self.prefab_auto_save,
            prefab_request: None,
            prefab_next: self.prefab_next.take(),
            documents: self.documents,
            followed: Vec::new(),
            play_followed: 0,
            particle_restarts: self.particle_restarts,
            profiler: std::mem::take(&mut self.profiler),
            // A running build finishes and reports for the new scene.
            build: std::mem::take(&mut self.build),
            // The audio thread stays; a preview of the old scene stops.
            audio: {
                let mut audio = std::mem::take(&mut self.audio);
                audio.stop();
                audio.stop_preview();
                audio
            },
        };
        for error in material_errors {
            self.log(
                LogLevel::Warning,
                "editor",
                format!("Материал из файла не обновлён: {error}"),
                None,
                None,
            );
        }
        Ok(())
    }

    /// Persistent WASM plugin data stored with the project.
    pub fn plugin_data(&self) -> &std::collections::BTreeMap<String, serde_json::Value> {
        &self.project.plugin_data
    }

    /// Replace the project's plugin data blocks (validated like a load).
    pub fn set_plugin_data(
        &mut self,
        data: std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Result<()> {
        if self.in_prefab() {
            return self.with_scene(|session| session.set_plugin_data(data));
        }
        if data == self.project.plugin_data {
            return Ok(());
        }
        let mut candidate = self.project.clone();
        candidate.plugin_data = data;
        candidate.validated_scene()?;
        self.project = candidate;
        Ok(())
    }

    /// First-shell save uses the engine's non-overwriting snapshot contract.
    /// The active path changes only after a successful new-file save.
    /// Save over the open scene file (Ctrl+S). Fails when the scene has
    /// never been saved; use `save_as` then.
    pub fn save(&mut self) -> Result<()> {
        if self.in_prefab() {
            return self.save_prefab();
        }
        let path = self
            .path
            .clone()
            .ok_or_else(|| Error("the scene has no file yet; use Save As".into()))?;
        self.refuse_other_scene()?;
        self.save_clips()?;
        self.save_controllers()?;
        self.record_links();
        let assets = self.check(&self.project)?;
        self.project.save(&path, &assets)?;
        self.saved_revision = self.revision;
        self.files_changed();
        self.warn_near_limits(axiom_scene::MAX_NODES, axiom_project::MAX_BYTES);
        Ok(())
    }

    /// Save to `path`, replacing it if it exists (the file dialog asked).
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        if self.in_prefab() {
            return self.with_scene(|session| session.save_as(path));
        }
        self.refuse_other_scene()?;
        self.save_clips()?;
        self.save_controllers()?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let name = path
            .file_name()
            .ok_or_else(|| Error("missing project filename".into()))?;
        let path = parent.join(name);
        self.record_links();
        let assets = self.check(&self.project)?;
        self.project.save(&path, &assets)?;
        self.path = Some(path);
        self.saved_revision = self.revision;
        self.files_changed();
        self.warn_near_limits(axiom_scene::MAX_NODES, axiom_project::MAX_BYTES);
        Ok(())
    }

    /// After saving: tell when the scene comes near what it may hold, while
    /// there is still room.
    fn warn_near_limits(&mut self, objects: usize, bytes: u64) {
        let count = self.project.scene.nodes.len();
        if count > objects / 10 * 9 {
            let text = format!(
                "В сцене {count} объектов из {objects} возможных: разделите её на несколько"
            );
            self.log(LogLevel::Warning, "editor", text, None, None);
        }
        let path = self.path.as_deref();
        let size = path.and_then(|path| std::fs::metadata(path).ok());
        let size = size.map_or(0, |size| size.len());
        if size > bytes / 4 * 3 {
            let (size, bytes) = (size >> 20, bytes >> 20);
            let text = format!(
                "Файл сцены занимает {size} МиБ из {bytes} возможных: разделите сцену на несколько"
            );
            self.log(LogLevel::Warning, "editor", text, None, None);
        }
    }

    /// Write a console line.
    pub fn log(
        &mut self,
        level: LogLevel,
        source: &str,
        text: impl Into<String>,
        path: Option<String>,
        line: Option<u32>,
    ) {
        let mut text: String = text.into();
        if text.len() > 4096 {
            let mut cut = 4096;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
        }
        self.console.next += 1;
        self.console.entries.push_back(ConsoleEntry {
            seq: self.console.next,
            level,
            source: source.chars().take(32).collect(),
            text,
            path,
            line,
            time: clock(),
        });
        while self.console.entries.len() > MAX_CONSOLE {
            // Much talk does not drive out warnings and errors.
            let entries = &mut self.console.entries;
            let plain = |entry: &ConsoleEntry| entry.level == LogLevel::Info;
            let many = entries.iter().filter(|entry| plain(entry)).count() > MAX_CONSOLE / 2;
            let oldest = entries.iter().position(|entry| !many || plain(entry));
            entries.remove(oldest.unwrap_or(0));
        }
    }

    pub fn console(&self) -> impl DoubleEndedIterator<Item = &ConsoleEntry> {
        self.console.entries.iter()
    }

    pub fn clear_console(&mut self) {
        self.console.entries.clear();
    }

    pub fn clear_on_play(&self) -> bool {
        self.console.clear_on_play
    }

    pub fn set_clear_on_play(&mut self, on: bool) {
        self.console.clear_on_play = on;
    }

    pub(crate) fn brief_lists(&self) -> bool {
        let flag = &self.brief_lists;
        flag.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn set_brief_lists(&self, on: bool) {
        let flag = &self.brief_lists;
        flag.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_playing(&self) -> bool {
        self.play.is_some()
    }

    /// The project the views draw and the game runs: while playing it also
    /// holds the prefab instances scripts may create.
    pub fn shown_project(&self) -> &Project {
        self.shown
            .as_ref()
            .map_or(&self.project, |(_, project)| project)
    }

    /// Prepare the project for a game: the prefabs its scripts create.
    pub fn prepare_play(&mut self) -> Result<()> {
        let playable = self.project.for_play(&self.root)?;
        for warning in playable.warnings {
            self.log(LogLevel::Warning, "play", warning, None, None);
        }
        self.shown = Some((self.revision, playable.project));
        self.joined.clear();
        Ok(())
    }

    /// Keep the running game's project in step with edits made while
    /// playing; a project that cannot be played keeps the last one.
    pub fn follow_edits(&mut self) {
        let Some((revision, _)) = &self.shown else {
            return;
        };
        if *revision == self.revision {
            return;
        }
        let mut project = match self.project.for_play(&self.root) {
            Ok(playable) => playable.project,
            Err(_) => return,
        };
        for joined in &self.joined {
            project.join(joined);
        }
        self.shown = Some((self.revision, project));
    }

    /// Objects a script created joined the running game.
    pub fn join_play(&mut self, objects: std::sync::Arc<Project>) {
        if let Some((_, shown)) = &mut self.shown {
            shown.join(&objects);
            self.joined.push(objects);
        }
    }

    /// Objects left the running game for good.
    pub fn leave_play(&mut self, gone: &std::collections::BTreeSet<u32>) {
        if let Some((_, shown)) = &mut self.shown {
            shown.part_with(gone);
        }
        self.joined.retain_mut(|joined| {
            let nodes = &joined.scene.nodes;
            if nodes.iter().any(|node| gone.contains(&node.id)) {
                std::sync::Arc::make_mut(joined).part_with(gone);
            }
            !joined.scene.nodes.is_empty()
        });
    }

    /// Forget the game's project when Play did not start.
    pub fn abandon_play(&mut self) {
        self.shown = None;
        self.joined.clear();
    }

    /// Play another scene of the project instead of the open one; Stop
    /// brings the open one back.
    pub fn play_scene(&mut self, name: &str) -> Result<()> {
        if self.play.is_none() {
            return Err(Error("the game is not running".into()));
        }
        let project = Project::load_named_scene(&self.root, name)?;
        let playable = project.for_play(&self.root)?;
        self.play_loaded(project, playable)
    }

    /// [`Self::play_scene`] with the scene already read.
    pub fn play_loaded(
        &mut self,
        project: Project,
        playable: axiom_project::Playable,
    ) -> Result<()> {
        if self.play.is_none() {
            return Err(Error("the game is not running".into()));
        }
        self.end_edit_group();
        self.other_scene.get_or_insert(self.history.undo.len());
        self.project = project;
        self.revision = self.revision.wrapping_add(1);
        self.content_revision = self.content_revision.wrapping_add(1);
        self.selection.clear();
        self.live_transforms.clear();
        self.shown = Some((self.revision, playable.project));
        self.joined.clear();
        for warning in playable.warnings {
            self.log(LogLevel::Warning, "play", warning, None, None);
        }
        Ok(())
    }

    /// Where the values scripts save (`ctx.save`) are kept for this
    /// project while testing in the editor.
    pub fn saves_file(&self) -> Option<PathBuf> {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in self.root.to_string_lossy().bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        let config = crate::authoring::projects::config_path()?;
        Some(
            config
                .parent()?
                .join("saves")
                .join(format!("{hash:016x}.json")),
        )
    }

    fn refuse_other_scene(&self) -> Result<()> {
        if self.other_scene.is_some() {
            return Err(Error(
                "the game is playing another scene; stop it before saving".into(),
            ));
        }
        Ok(())
    }

    /// Play started: remember the project so Stop can revert edits.
    pub fn begin_play(&mut self) {
        self.end_edit_group();
        if self.console.clear_on_play {
            self.clear_console();
        }
        self.play = Some((self.project.clone(), self.revision));
        self.play_followed = self.followed.len();
        self.live_transforms.clear();
    }

    /// Where the running game has objects now (local transforms): the
    /// Inspector shows these while playing. Does not change the project.
    pub fn set_live_transforms(
        &mut self,
        transforms: std::collections::BTreeMap<u32, axiom_scene::Transform>,
    ) {
        if self.play.is_some() {
            self.live_transforms = transforms;
        }
    }

    /// The transform the Inspector shows: the running game's while playing,
    /// otherwise the scene's.
    pub fn shown_transform(&self, id: u32) -> Option<axiom_scene::Transform> {
        self.live_transforms.get(&id).copied().or_else(|| {
            self.project
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.transform)
        })
    }

    /// The selected objects with the transforms the Inspector shows, in
    /// selection order.
    pub(crate) fn selected_transforms(&self) -> Vec<(&Node, Transform)> {
        let nodes = self.project.scene.nodes.iter();
        let nodes: std::collections::HashMap<u32, &Node> =
            nodes.map(|node| (node.id, node)).collect();
        let chosen = self.selection.iter().filter_map(|id| nodes.get(id));
        chosen
            .map(|node| {
                let live = self.live_transforms.get(&node.id).copied();
                (*node, live.unwrap_or(node.transform))
            })
            .collect()
    }

    /// Play stopped: edits made while playing are reverted (as one undoable
    /// step, so Ctrl+Z brings them back). Returns whether anything changed.
    pub fn end_play(&mut self) -> Result<bool> {
        self.live_transforms.clear();
        self.shown = None;
        self.joined.clear();
        let Some((project, revision)) = self.play.take() else {
            return Ok(false);
        };
        let project = self.caught_up(project, self.play_followed);
        if let Some(length) = self.other_scene.take() {
            // Edits of the scene the game went on to go with it.
            self.end_edit_group();
            self.history.undo.truncate(length);
            self.history.redo.clear();
            self.project = project;
            // The same project as before Play: saved if it was then.
            let saved = self.saved_revision == revision;
            self.revision = self.revision.wrapping_add(1);
            if saved {
                self.saved_revision = self.revision;
            }
            self.content_revision = self.content_revision.wrapping_add(1);
            self.selection.clear();
            return Ok(false);
        }
        if revision == self.revision {
            return Ok(false);
        }
        self.publish(project, true)?;
        let exists = |id: u32| self.project.scene.nodes.iter().any(|node| node.id == id);
        if self.selection.iter().any(|id| !exists(*id)) {
            self.selection.retain(|id| exists(*id));
        }
        Ok(true)
    }

    pub fn save_new(&mut self, path: &Path) -> Result<()> {
        if self.in_prefab() {
            return self.with_scene(|session| session.save_new(path));
        }
        self.refuse_other_scene()?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent = parent
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let name = path
            .file_name()
            .ok_or_else(|| Error("missing project filename".into()))?;
        let path = parent.join(name);
        self.record_links();
        let assets = self.check(&self.project)?;
        self.project.save_new(&path, &assets)?;
        self.path = Some(path);
        self.saved_revision = self.revision;
        self.files_changed();
        Ok(())
    }
}

const PROJECT_INFO: RoleInfo = RoleInfo {
    role: PROJECT_ROLE,
    revision: PROJECT_REVISION,
    implementation: "native_project",
    implementation_version: 1,
    requires: &[],
};

struct ProjectProvider<'a> {
    root: &'a Path,
    settings: std::cell::RefCell<Option<PluginSettings>>,
}
impl Plugin for ProjectProvider<'_> {
    fn name(&self) -> &'static str {
        PROJECT_ROLE
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(ProjectSession::new(self.root)?)?;
        crate::project_commands::register(context)?;
        context.service(
            self.settings
                .borrow_mut()
                .take()
                .ok_or_else(|| Error("missing plugin inventory".into()))?,
        )
    }
}

/// A selected UI provider owns the actual native window/event loop. The
/// authoring host retains Application lifecycle and the project service.
#[derive(Clone, Copy)]
pub struct UiDriver {
    pub run: fn(&mut Application) -> Result<()>,
}

pub fn build(root: &Path, replacement: Option<Provider<'_>>) -> Result<Application> {
    build_with_plugins(root, replacement, Vec::new(), None)
}

/// Compose the explicit inventory of trusted native plugins. Disabled
/// optional providers are listed but never built or registered in Engine.
pub fn build_with_plugins(
    root: &Path,
    replacement: Option<Provider<'_>>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: Option<&Path>,
) -> Result<Application> {
    build_with_system_plugins(root, replacement, None, optional, preferences)
}

/// The host selects compatible replacements independently before startup.
pub fn build_with_system_plugins(
    root: &Path,
    replacement: Option<Provider<'_>>,
    replacement_scene: Option<Provider<'_>>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: Option<&Path>,
) -> Result<Application> {
    let replacements: Vec<_> = [replacement, replacement_scene]
        .into_iter()
        .flatten()
        .collect();
    build_with_authoring_plugins(root, replacements, optional, preferences)
}

/// Select system replacements independently by stable role. Future tool
/// roles can extend the default catalog without changing this entry point.
pub fn build_with_authoring_plugins(
    root: &Path,
    replacements: Vec<Provider<'_>>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: Option<&Path>,
) -> Result<Application> {
    build_with_wasm_plugins(root, replacements, optional, preferences, None)
}

/// Like build_with_authoring_plugins, then installs sandboxed WASM plugins
/// from `wasm` before the engine is sealed. Plugins that fail checks are
/// skipped and reported on stderr and in the editor's plugin menu; role
/// contracts are checked structurally here (run `axiom plugin check` for
/// behavioural contract tests).
pub fn build_with_wasm_plugins(
    root: &Path,
    replacements: Vec<Provider<'_>>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: Option<&Path>,
    wasm: Option<&Path>,
) -> Result<Application> {
    // Only the system plugins that need native access stay compiled in.
    // Editor tools (hierarchy, inspector and its sections, explorer) are
    // sandboxed WASM plugins loaded from `wasm`.
    let mut defaults = vec![
        crate::system_ui::provider()?,
        crate::system_scene::provider()?,
        crate::system_builder::provider()?,
        crate::system_agent::provider()?,
    ];
    let mut seen = std::collections::BTreeSet::new();
    for replacement in replacements {
        let info = replacement.info();
        if !seen.insert(info.role) {
            return Err(Error("duplicate system replacement".into()));
        }
        let default = defaults
            .iter_mut()
            .find(|default| {
                default.info().role == info.role && default.info().revision == info.revision
            })
            .ok_or_else(|| Error(format!("incompatible system replacement: {}", info.role)))?;
        *default = replacement;
    }
    let mut systems = vec![PROJECT_INFO];
    systems.extend(defaults.iter().map(Provider::info));
    let settings = PluginSettings::new(&systems, &optional, preferences)?;
    let mut composition = Composition::new();
    composition.require(Requirement::new(PROJECT_ROLE, PROJECT_REVISION))?;
    for provider in defaults {
        let info = provider.info();
        composition.require(Requirement::new(info.role, info.revision))?;
        composition.select(provider)?;
    }
    for entry in optional {
        if settings.enabled(entry.provider.info().role) {
            composition.select(entry.provider)?;
        }
    }
    let project = Provider::new(
        ProjectProvider {
            root,
            settings: std::cell::RefCell::new(Some(settings)),
        },
        PROJECT_REVISION,
        PROJECT_INFO.implementation,
        PROJECT_INFO.implementation_version,
        PROJECT_INFO.requires,
    )?;
    composition.select(project)?;
    let mut engine = composition.build()?;
    if let Some(dir) = wasm {
        let mut options = axiom_wasm::LoadOptions::new(dir);
        if let Some(parent) = dir.parent() {
            options.contract_dirs.push(parent.join("contracts"));
        }
        let report = axiom_wasm::load(&mut engine, options)?;
        for plugin in &report.plugins {
            if let Some(reason) = &plugin.reason {
                eprintln!("wasm plugin {}: {reason}", plugin.id);
            }
        }
    }
    if engine.services().get::<UiDriver>().is_none() {
        return Err(Error("UI provider did not register UiDriver".into()));
    }
    if engine.services().get::<SceneDriver>().is_none() {
        return Err(Error("scene provider did not register SceneDriver".into()));
    }
    if engine.services().get::<BuilderDriver>().is_none() {
        return Err(Error(
            "builder provider did not register BuilderDriver".into(),
        ));
    }
    Ok(Application::new(engine))
}

pub fn run(root: PathBuf, replacement: Option<Provider<'_>>) -> Result<()> {
    launch(build(&root, replacement)?)
}

pub fn run_with_plugins(
    root: PathBuf,
    replacement: Option<Provider<'_>>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: &Path,
) -> Result<()> {
    launch(build_with_plugins(
        &root,
        replacement,
        optional,
        Some(preferences),
    )?)
}

/// Launch the editor with sandboxed WASM plugins from `wasm` (if it exists).
pub fn run_with_wasm_plugins(
    root: PathBuf,
    optional: Vec<OptionalProvider<'_>>,
    preferences: &Path,
    wasm: &Path,
) -> Result<()> {
    launch(build_with_wasm_plugins(
        &root,
        Vec::new(),
        optional,
        Some(preferences),
        Some(wasm),
    )?)
}

/// Like `run_with_wasm_plugins`, opening `scene` (inside `root`) once the
/// editor window is up, as File → Open Project does.
pub fn run_project(
    root: PathBuf,
    scene: Option<PathBuf>,
    optional: Vec<OptionalProvider<'_>>,
    preferences: &Path,
    wasm: &Path,
) -> Result<()> {
    if let Some(folder) = axiom_project::cache_folder() {
        axiom_render::gpu::keep_shaders(Vec::new(), Some(folder.join("shaders")));
        axiom_game::modules::keep_compiled_in(folder);
    }
    let mut app =
        build_with_wasm_plugins(&root, Vec::new(), optional, Some(preferences), Some(wasm))?;
    if let (Some(config), Some(session)) = (
        crate::authoring::projects::config_path(),
        app.engine_mut().services_mut().get_mut::<ProjectSession>(),
    ) {
        session.script_menu =
            crate::authoring::script_menu::ScriptMenu::load(config.with_file_name("scripts.json"));
    }
    if let (Some(scene), Some(session)) = (
        scene,
        app.engine_mut().services_mut().get_mut::<ProjectSession>(),
    ) {
        let scene = scene.canonicalize().unwrap_or(scene);
        let relative = scene
            .strip_prefix(&session.root)
            .ok()
            .map(|path| path.to_string_lossy().replace('\\', "/"));
        if let Some(relative) = relative {
            if let Err(error) = session.request_open(&relative, false) {
                session.log(
                    LogLevel::Warning,
                    "editor",
                    format!("Сцена не открыта: {error}"),
                    None,
                    None,
                );
            }
        }
    }
    launch(app)
}

fn launch(mut app: Application) -> Result<()> {
    let driver = *app
        .engine()
        .services()
        .get::<UiDriver>()
        .ok_or_else(|| Error("missing UI driver".into()))?;
    app.start()?;
    let result = (driver.run)(&mut app);
    let shutdown = app.shutdown();
    result?;
    shutdown
}

/// Whether an object has a mesh that no Terrain made.
fn has_own_mesh(project: &Project, id: u32) -> bool {
    let mut nodes = project.scene.nodes.iter();
    let mesh = nodes.find(|node| node.id == id);
    let mesh = mesh.and_then(|node| node.asset.as_deref());
    mesh.is_some_and(|path| !path.starts_with("Terrains/"))
}

/// A Camera with its defaults, the main one when there is none.
fn give_camera(project: &mut Project, id: u32) {
    let settings = axiom_project::CameraSettings::default();
    project.cameras.components.insert(id, settings);
    project.cameras.main.get_or_insert(id);
}

/// Whether `parent` is a Canvas or lies under one.
/// What makes an object a canvas of the screen that takes the pointer.
fn give_canvas(project: &mut Project, id: u32) {
    project.empty_nodes.insert(id);
    project.ui.rect_transforms.insert(id, Default::default());
    project.ui.canvases.insert(id, Default::default());
    project.ui.canvas_scalers.insert(id, Default::default());
    let raycasters = &mut project.events.graphic_raycasters;
    raycasters.insert(id, Default::default());
}

/// Like Unity: a Canvas brings an Event System when there is none.
fn add_event_system(project: &mut Project) -> Result<()> {
    if project.events.event_system().is_some() {
        return Ok(());
    }
    let id = project.high_id.checked_add(1);
    let id = id.ok_or_else(|| Error("node IDs exhausted".into()))?;
    project.high_id = id;
    project.empty_nodes.insert(id);
    let events = &mut project.events;
    events.event_systems.insert(id, Default::default());
    events.input_modules.insert(id, Default::default());
    project.scene.nodes.push(Node {
        id,
        name: "EventSystem".into(),
        parent: None,
        transform: Transform::default(),
        asset: None,
    });
    Ok(())
}

fn under_canvas(project: &Project, parent: Option<u32>) -> bool {
    let mut current = parent;
    for _ in 0..256 {
        let Some(id) = current else {
            return false;
        };
        if project.ui.canvases.contains_key(&id) {
            return true;
        }
        current = project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.parent);
    }
    false
}

/// A stored field value as scripts see it (an object reference `{"id": n}`
/// is the id).
pub(crate) fn stored_to_runtime(value: &serde_json::Value) -> serde_json::Value {
    axiom_project::object_ref(value).map_or_else(|| value.clone(), |id| id.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_scene::SCENE_ROLE;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "axiom-shell-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn undo_redo_and_grouped_drags() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        assert!(!session.can_undo() && !session.undo().unwrap());
        let id = session.add_cube().unwrap();
        let content = session.content_revision();
        let name = |session: &ProjectSession| session.project().scene.nodes[0].name.clone();
        let mut transform = session.project().scene.nodes[0].transform;
        // A drag of many edits undoes as one step and keeps the content
        // revision (no asset reload).
        session.begin_edit_group();
        for step in 1..=5 {
            transform.translation[0] = step as f32;
            session.edit_node(id, name(&session), transform).unwrap();
        }
        session.end_edit_group();
        assert_eq!(session.content_revision(), content);
        session.edit_node(id, "Box".into(), transform).unwrap();
        assert!(session.undo().unwrap());
        assert_eq!(name(&session), format!("Cube {id}"));
        assert_eq!(
            session.project().scene.nodes[0].transform.translation[0],
            5.0
        );
        assert!(session.undo().unwrap());
        assert_eq!(
            session.project().scene.nodes[0].transform.translation[0],
            0.0
        );
        assert!(session.content_revision() > content);
        session.select(Some(id)).unwrap();
        assert!(session.undo().unwrap());
        assert!(session.project().scene.nodes.is_empty());
        assert_eq!(
            session.selected(),
            None,
            "selection of a removed object clears"
        );
        assert!(session.redo().unwrap() && session.redo().unwrap());
        assert_eq!(
            session.project().scene.nodes[0].transform.translation[0],
            5.0
        );
        // A new change drops the redo stack.
        session.edit_node(id, "Other".into(), transform).unwrap();
        assert!(!session.can_redo());
    }

    #[test]
    fn the_test_game_opens() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/orb-run");
        let mut session = ProjectSession::new(&assets).unwrap();
        session
            .open(&assets.join("Scenes/orb-run-scripted.ascene"), &assets)
            .unwrap();
        let project = session.project();
        assert!(!project.scene.nodes.is_empty());
        assert!(!project.scripts.is_empty());
        for (_, script) in project.script_paths() {
            Project::read_script(&assets, script).unwrap();
        }
    }

    #[test]
    fn project_commands_drive_the_same_session_as_native_tools() {
        use serde_json::json;
        let root = Temp::new();
        let mut app = build(&root.0, None).unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let parent = session.add_cube().unwrap();
        let child = session.add_cube().unwrap();
        let listed = engine.observe("project_session.nodes", json!({})).unwrap();
        assert_eq!(listed["nodes"].as_array().unwrap().len(), 2);
        engine
            .invoke("project_session.select", json!({"id": child}))
            .unwrap();
        engine
            .invoke(
                "project_session.rename",
                json!({"id": child, "name": "Wheel"}),
            )
            .unwrap();
        // Stale guards are rejected; current ones (or none) succeed.
        assert!(engine
            .invoke(
                "project_session.reparent",
                json!({"id": child, "parent": parent, "generation": 999, "revision": 0})
            )
            .is_err());
        engine
            .invoke(
                "project_session.reparent",
                json!({"id": child, "parent": parent}),
            )
            .unwrap();
        let listed = engine.observe("project_session.nodes", json!({})).unwrap();
        let wheel = listed["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == child)
            .unwrap();
        assert_eq!(wheel["name"], "Wheel");
        assert_eq!(wheel["parent"], parent);
        assert_eq!(listed["selected"], child);
        // Deletion and adding only raise requests for the editor's dialogs.
        engine
            .invoke("project_session.request_delete", json!({"id": child}))
            .unwrap();
        assert!(engine
            .invoke("project_session.request_delete", json!({"id": 9999}))
            .is_err());
        engine
            .invoke("project_session.request_add", json!({"parent": parent}))
            .unwrap();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        assert!(session.take_delete_request().is_some());
        assert!(session.take_add_request().is_some());
        assert_eq!(session.project().scene.nodes.len(), 2);
        assert!(engine
            .invoke("project_session.select", json!({"id": "x"}))
            .is_err());
    }

    #[test]
    fn editor_hosts_wasm_plugins_and_project_plugin_data() {
        let root = Temp::new();
        let plugins = root.0.join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        let mut app =
            build_with_wasm_plugins(&root.0, Vec::new(), Vec::new(), None, Some(&plugins)).unwrap();
        let engine = app.engine_mut();
        assert_eq!(
            engine
                .observe("wasm.plugins", serde_json::json!({}))
                .unwrap(),
            serde_json::json!([])
        );
        let data: std::collections::BTreeMap<String, serde_json::Value> = [(
            "absent_tool".to_string(),
            serde_json::json!({"schema": 1, "value": {"kept": true}}),
        )]
        .into();
        engine
            .invoke("wasm.data_import", serde_json::json!(data))
            .unwrap();
        let exported = crate::wasm_panels::export_data(engine).unwrap();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        session.set_plugin_data(exported).unwrap();
        let path = root.0.join("with-data.ascene");
        session.save_new(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.plugin_data, data);
        let mut invalid = data.clone();
        invalid.insert("Bad".into(), serde_json::json!({"schema": 1, "value": 0}));
        assert!(session.set_plugin_data(invalid).is_err());
        assert_eq!(session.plugin_data(), &data);
    }

    /// As many objects as a scene may have, each with a collider and a
    /// material, are saved, opened, edited, played and saved for a build.
    #[test]
    fn a_full_scene_of_cubes_with_colliders_and_a_material_is_kept() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let cube = ObjectType::Mesh(axiom_assets::builtin::Primitive::Cube);
        let id = session.add_object(request, cube).unwrap();
        let spec: BodySpec = serde_json::from_value(
            serde_json::json!({"node": id, "half_extents": [0.5, 0.5, 0.5]}),
        )
        .unwrap();
        session.set_collider(id, spec).unwrap();
        session.new_material(id, "Brick".into()).unwrap();
        let mut file = serde_json::to_value(session.project()).unwrap();
        let count = axiom_scene::MAX_NODES as u32;
        let mut copy = |list: &str, field: &str| {
            let list = file.pointer_mut(list).unwrap().as_array_mut().unwrap();
            for at in 1..count {
                let mut item = list[0].clone();
                item[field] = (id + at).into();
                if item.get("transform").is_some() {
                    item["name"] = format!("Стена {at}").into();
                    item["transform"]["translation"] =
                        serde_json::json!([at % 128, 0.123_456_7, at / 128]);
                }
                list.push(item);
            }
        };
        copy("/scene/nodes", "id");
        copy("/rules/bodies", "node");
        file["high_id"] = (id + count - 1).into();
        let materials = file.pointer_mut("/surfaces/assignments").unwrap();
        for at in 1..count {
            materials[(id + at).to_string()] = "Brick".into();
        }
        let project: Project = serde_json::from_value(file).unwrap();
        let path = root.0.join("Full.ascene");
        let mut clock = std::time::Instant::now();
        let mut lap = |what: &str| {
            println!("{what}: {:?}", clock.elapsed());
            clock = std::time::Instant::now();
        };
        project
            .save(&path, &project.validate_assets(&root.0).unwrap())
            .unwrap();
        lap("saved");
        assert!(std::fs::metadata(&path).unwrap().len() > 8 << 20);
        session.open(&path, &root.0).unwrap();
        lap("opened");
        assert_eq!(session.project().scene.nodes.len(), count as usize);
        // One more is refused at once, with the reason, not when saving.
        let error = session.add_cube().unwrap_err();
        assert!(error.0.contains("100000"), "{error}");
        lap("refused");
        session.assign_material(id, None).unwrap();
        lap("material taken off");
        let node = session.project().scene.nodes[5].clone();
        let mut transform = node.transform;
        transform.translation[0] += 1.0;
        session.edit_node(node.id, node.name, transform).unwrap();
        lap("moved");
        session.save().unwrap();
        lap("saved again");
        let told = |session: &ProjectSession| -> Vec<String> {
            session.console().map(|entry| entry.text.clone()).collect()
        };
        let said = told(&session);
        assert!(said[0].contains("100000 объектов из 100000"));
        // Colliders and materials of all leave little of the file as well.
        assert!(said[1].contains("МиБ из 64"), "{said:?}");
        session.warn_near_limits(1_000_000, 1 << 30);
        assert_eq!(told(&session).len(), said.len());
        session.prepare_play().unwrap();
        lap("ready to play");
        let mut game = session.project().start_game(&root.0).unwrap();
        lap("started");
        for _ in 0..3 {
            game.advance(1.0 / 60.0).unwrap();
        }
        lap("three ticks");
        let package = root.0.join("Package");
        std::fs::create_dir(&package).unwrap();
        crate::system_builder::stage(session.project(), &root.0, &package).unwrap();
        lap("packed for a build");
    }

    #[test]
    fn inspector_edits_are_atomic_persisted_and_selection_is_shared() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let id = session.add_cube().unwrap();
        session.select(Some(id)).unwrap();
        let transform = Transform {
            translation: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.5, 0.0],
            scale: [2.0; 3],
        };
        session.edit_node(id, "Edited".into(), transform).unwrap();
        let revision = session.revision();
        assert!(session.edit_node(id, String::new(), transform).is_err());
        assert!(session
            .edit_node(
                id,
                "Invalid".into(),
                Transform {
                    scale: [0.0; 3],
                    ..transform
                }
            )
            .is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.project().scene.nodes[0].name, "Edited");
        let path = root.0.join("edited.axiom.json");
        session.save_new(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.scene.nodes[0].transform, transform);
        assert!(session.select_file(Path::new("../outside")).is_err());
        assert_eq!(session.selected(), Some(id));
        session.select_file(Path::new("edited.axiom.json")).unwrap();
        assert!(session.selected().is_none());
        assert!(session.selected_file().unwrap().size > 0);
        session.select(Some(id)).unwrap();
        assert!(session.selected_file().is_none());
        build(&root.0, None).unwrap();
    }

    #[test]
    fn catalog_creates_real_saved_objects_and_rejects_stale_requests() {
        use axiom_assets::builtin::Primitive;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let empty = session.add_object(request, ObjectType::Empty).unwrap();
        session.request_add_object(Some(empty));
        let child = session.take_add_request().unwrap();
        let sphere = session
            .add_object(child, ObjectType::Mesh(Primitive::Sphere))
            .unwrap();
        assert_eq!(session.selected(), Some(sphere));
        assert!(session.project().empty_nodes.contains(&empty));
        assert_eq!(session.project().scene.nodes[1].parent, Some(empty));
        let path = root.0.join("objects.axiom.json");
        session.save_new(&path).unwrap();
        session.open(&path, &root.0).unwrap();
        assert_eq!(
            session.project().scene.nodes[1].asset.as_deref(),
            Some(Primitive::Sphere.path())
        );
        assert!(session.add_object(request, ObjectType::Empty).is_err());
        assert_eq!(session.project().scene.nodes.len(), 2);
    }

    #[test]
    fn new_objects_come_where_the_view_looks() {
        use axiom_assets::builtin::Primitive;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.set_view_point(glam::Vec3::new(4.00004, 0.0, -2.0));
        assert_eq!(session.view_point(), [4.0, 0.0, -2.0]);
        session.set_view_point(glam::Vec3::NAN);
        let at = Some(session.view_point());
        let mut add = |parent: Option<u32>, kind: ObjectType, at: Option<[f32; 3]>| {
            let generation = session.document_generation();
            let id = session.add_object_at(AddRequest { parent, generation }, kind, at)?;
            let nodes = &session.project().scene.nodes;
            let node = nodes.iter().find(|node| node.id == id).unwrap();
            Ok::<_, Error>((id, node.transform.translation))
        };
        let cube = ObjectType::Mesh(Primitive::Cube);
        let lamp = ObjectType::Light(axiom_project::LightKind::Point);
        let (parent, place) = add(None, cube, at).unwrap();
        assert_eq!(place, [4.0, 0.0, -2.0]);
        assert_eq!(add(None, lamp, at).unwrap().1, [4.0, 2.0, -2.0]);
        assert_eq!(
            add(None, ObjectType::Camera, at).unwrap().1,
            [4.0, 2.0, 6.0]
        );
        // A child is in the middle of its parent, a lamp too.
        assert_eq!(add(Some(parent), lamp, Some([0.0; 3])).unwrap().1, [0.0; 3]);
        // Nobody said where: as it always was.
        assert_eq!(add(None, cube, None).unwrap().1, [0.0; 3]);
        assert_eq!(add(None, lamp, None).unwrap().1, [0.0, 2.0, 0.0]);
        // The interface has places of its own.
        let (canvas, place) = add(None, ObjectType::Canvas, at).unwrap();
        assert_eq!(place, [0.0; 3]);
        assert_eq!(
            add(Some(canvas), ObjectType::Empty, at).unwrap().1,
            [0.0; 3]
        );
        for wrong in [[f32::NAN, 0.0, 0.0], [0.0, 1e6, 0.0]] {
            assert!(add(None, cube, Some(wrong)).is_err());
        }
        assert!(session.request_frame(999).is_err());
        session.request_frame(parent).unwrap();
        assert_eq!(session.take_frame_request(), Some(parent));
        assert_eq!(session.take_frame_request(), None);
    }

    #[test]
    fn collider_component_roundtrip_and_confirmed_removal() {
        use axiom_assets::builtin::Primitive;
        use axiom_game::{ColliderShape, CollisionFilter};
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let id = session
            .add_object(request, ObjectType::Mesh(Primitive::Cube))
            .unwrap();
        let spec = BodySpec {
            collider: Default::default(),
            physics: Default::default(),
            node: id,
            half_extents: [0.5; 3],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: true,
        };
        session.set_collider(id, spec.clone()).unwrap();
        let revision = session.revision();
        assert!(session
            .set_collider(
                id,
                BodySpec {
                    physics: Default::default(),
                    half_extents: [0.0; 3],
                    ..spec.clone()
                }
            )
            .is_err());
        assert_eq!(session.revision(), revision);
        let mut runtime = session.project().start_portable_game(&root.0).unwrap();
        for _ in 0..12 {
            runtime.advance(axiom_game::FIXED_DT).unwrap();
        }
        assert!(runtime.game().node_position(id).unwrap()[1] < 0.0);
        runtime.shutdown().unwrap();
        let path = root.0.join("collider.ascene");
        session.save_new(&path).unwrap();
        session.open(&path, &root.0).unwrap();
        assert_eq!(session.project().collider(id), Some(&spec));
        let generation = session.document_generation();
        let revision = session.revision();
        session
            .set_collider(
                id,
                BodySpec {
                    physics: Default::default(),
                    dynamic: false,
                    ..spec
                },
            )
            .unwrap();
        assert!(session.remove_collider(id, generation, revision).is_err());
        session
            .remove_collider(id, generation, session.revision())
            .unwrap();
        assert!(session.project().collider(id).is_none());
        assert_eq!(session.project().scene.nodes.len(), 1);
        assert!(session.project().scene.nodes[0].asset.is_some());
    }

    #[test]
    fn gameplay_deletion_is_explicit_and_revision_bound() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut session = ProjectSession::new(&root).unwrap();
        session
            .open(&root.join("projects/orb-run.ascene"), &root)
            .unwrap();
        session.select(Some(3)).unwrap();
        let request = DeleteRequest {
            ids: vec![3],
            generation: session.document_generation(),
        };
        let revision = session.revision();
        assert!(session.delete_object(request.clone()).is_err());
        assert_eq!(session.revision(), revision);
        let pending = session.prepare_delete(request.clone()).unwrap();
        assert!(pending.impact().requires_confirmation());
        session.add_cube().unwrap();
        assert!(session.commit_delete(pending).is_err());
        assert!(session
            .project()
            .scene
            .nodes
            .iter()
            .any(|node| node.id == 3));
        let pending = session.prepare_delete(request).unwrap();
        session.commit_delete(pending).unwrap();
        assert!(session.selected().is_none());
        assert!(!session
            .project()
            .scene
            .nodes
            .iter()
            .any(|node| node.id == 3));
    }

    #[test]
    fn camera_components_persist_and_deletion_cleans_the_subtree() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let parent = session.add_object(request, ObjectType::Empty).unwrap();
        session.request_add_object(Some(parent));
        let request = session.take_add_request().unwrap();
        let camera = session.add_object(request, ObjectType::Camera).unwrap();
        assert_eq!(session.project().cameras.main, Some(camera));
        assert_eq!(
            session.project().game_camera().unwrap().eye,
            [0.0, 2.0, 8.0]
        );
        session
            .edit_camera(
                camera,
                CameraSettings {
                    fov_degrees: 75.0,
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let revision = session.revision();
        assert!(session
            .edit_camera(
                camera,
                CameraSettings {
                    fov_degrees: 0.5,
                    ..Default::default()
                },
                true
            )
            .is_err());
        assert_eq!(session.revision(), revision);
        let path = root.0.join("camera.ascene");
        session.save_new(&path).unwrap();
        session.open(&path, &root.0).unwrap();
        assert_eq!(session.project().game_camera().unwrap().fov_degrees, 75.0);
        session.select(Some(camera)).unwrap();
        session.request_delete(parent);
        let request = session.take_delete_request().unwrap();
        session.delete_object(request.clone()).unwrap();
        assert!(session.project().scene.nodes.is_empty());
        assert!(session.project().empty_nodes.is_empty());
        assert!(session.project().cameras.is_empty());
        assert!(session.selected().is_none());
        assert!(session.add_cube().unwrap() > camera);
        assert!(session.delete_object(request).is_err());
        build(&root.0, None).unwrap();
    }

    #[test]
    fn hierarchy_reparent_is_revision_guarded_preserves_world_and_rejects_cycles() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let a = session.add_object(request, ObjectType::Empty).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let b = session.add_object(request, ObjectType::Empty).unwrap();
        session.request_add_object(Some(a));
        let request = session.take_add_request().unwrap();
        let child = session.add_object(request, ObjectType::Empty).unwrap();
        session.request_add_object(Some(child));
        let request = session.take_add_request().unwrap();
        let leaf = session.add_object(request, ObjectType::Empty).unwrap();
        session
            .edit_node(
                a,
                "Group A".into(),
                Transform {
                    translation: [7.0, 1.0, 0.0],
                    rotation: [0.0, 0.4, 0.0],
                    scale: [2.0; 3],
                },
            )
            .unwrap();
        session
            .edit_node(
                b,
                "Group B".into(),
                Transform {
                    translation: [-3.0, 0.0, 2.0],
                    rotation: [0.0, -0.6, 0.0],
                    scale: [0.5; 3],
                },
            )
            .unwrap();
        session
            .edit_node(
                child,
                "Child".into(),
                Transform {
                    translation: [1.0, 2.0, 3.0],
                    rotation: [0.2, 0.0, 0.1],
                    scale: [1.25; 3],
                },
            )
            .unwrap();
        let before = session
            .project()
            .validated_scene()
            .unwrap()
            .world_matrix(child)
            .unwrap();
        let before_leaf = session
            .project()
            .validated_scene()
            .unwrap()
            .world_matrix(leaf)
            .unwrap();
        let generation = session.document_generation();
        let revision = session.revision();
        session
            .reparent_object(child, Some(b), generation, revision)
            .unwrap();
        assert_eq!(
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|n| n.id == child)
                .unwrap()
                .parent,
            Some(b)
        );
        let scene = session.project().validated_scene().unwrap();
        assert!(scene
            .world_matrix(child)
            .unwrap()
            .abs_diff_eq(before, 2.0e-4));
        assert!(scene
            .world_matrix(leaf)
            .unwrap()
            .abs_diff_eq(before_leaf, 2.0e-4));
        assert!(session
            .reparent_object(b, Some(leaf), generation, revision)
            .is_err());
        assert!(session
            .reparent_object(child, None, generation, revision)
            .is_err());
        let revision = session.revision();
        session
            .reparent_object(child, None, generation, revision)
            .unwrap();
        assert_eq!(
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|n| n.id == child)
                .unwrap()
                .parent,
            None
        );
        assert!(session.project().validated_scene().is_ok());
    }

    #[test]
    fn hierarchy_selection_is_shared_validated_and_reset_on_open() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let id = session.add_cube().unwrap();
        let revision = session.revision();
        assert!(session.select(Some(id + 1)).is_err());
        session.select(Some(id)).unwrap();
        assert_eq!(session.selected(), Some(id));
        assert_eq!(session.revision(), revision);
        let path = root.0.join("selection.axiom.json");
        session.save_new(&path).unwrap();
        assert_eq!(session.selected(), Some(id));
        session.open(&path, &root.0).unwrap();
        assert_eq!(session.selected(), None);
        assert_eq!(session.document_generation(), 1);
        let app = build(&root.0, None).unwrap();
        // Editor tools are WASM plugins; the native host has no hierarchy role.
        assert!(app.engine().role("hierarchy").is_none());
    }

    #[test]
    fn scene_cube_is_authoritative_and_survives_project_save() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        assert_eq!(session.revision(), 0);
        let id = session.add_cube().unwrap();
        assert_eq!(session.revision(), 1);
        let path = root.0.join("cube.axiom.json");
        session.save_new(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.scene.nodes.len(), 1);
        assert_eq!(loaded.scene.nodes[0].id, id);
        let app = build(&root.0, None).unwrap();
        assert_eq!(
            app.engine().role(SCENE_ROLE).unwrap().implementation,
            "system_scene"
        );
        assert!(app.engine().services().get::<SceneDriver>().is_some());
    }

    #[test]
    fn project_session_saves_and_opens_without_overwriting_or_partial_publish() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let path = root.0.join("first.axiom.json");
        session.save_new(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(session.save_new(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let bad = root.0.join("bad.axiom.json");
        std::fs::write(&bad, b"not a project").unwrap();
        assert!(session.open(&bad, &root.0).is_err());
        assert_eq!(session.path(), Some(path.canonicalize().unwrap().as_path()));
        assert!(session.open(&path, &bad).is_err());
        let mut fresh = ProjectSession::new(&root.0).unwrap();
        fresh.open(&path, &root.0).unwrap();
        assert_eq!(fresh.project().version, axiom_project::PROJECT_VERSION);
        fresh.save_new(&root.0.join("copy.ascene")).unwrap();
        assert_eq!(std::fs::read(root.0.join("copy.ascene")).unwrap(), bytes);
        fresh.open(&root.0.join("copy.ascene"), &root.0).unwrap();
        assert_eq!(fresh.project().version, axiom_project::PROJECT_VERSION);
    }

    #[test]
    fn save_overwrites_tracks_dirty_and_play_reverts_as_one_undo() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        assert!(session.save().is_err(), "no path yet");
        let cube = session.add_cube().unwrap();
        let path = root.0.join("level.ascene");
        session.save_as(&path).unwrap();
        assert!(!session.is_dirty());
        let mut transform = session.project().scene.nodes[0].transform;
        transform.translation = [1.0, 2.0, 3.0];
        let name = session.project().scene.nodes[0].name.clone();
        session.edit_node(cube, name.clone(), transform).unwrap();
        assert!(session.is_dirty());
        session.save().unwrap();
        assert!(!session.is_dirty());
        let mut reopened = ProjectSession::new(&root.0).unwrap();
        reopened.open(&path, &root.0).unwrap();
        assert_eq!(
            reopened.project().scene.nodes[0].transform.translation,
            [1.0, 2.0, 3.0]
        );

        // Console: Play clears it (by default); edits during play revert.
        session.log(LogLevel::Info, "editor", "before", None, None);
        session.begin_play();
        assert!(session.is_playing());
        assert_eq!(session.console().count(), 0);
        // The Inspector shows where the running game has the object.
        let mut live = transform;
        live.translation = [4.0, 0.0, 0.0];
        session.set_live_transforms(std::collections::BTreeMap::from([(cube, live)]));
        assert_eq!(session.shown_transform(cube), Some(live));
        let inspected = crate::project_commands::object(&session, cube).unwrap();
        assert_eq!(inspected["transform"]["translation"][0], 4.0);
        transform.translation = [9.0, 9.0, 9.0];
        session.edit_node(cube, name, transform).unwrap();
        assert!(session.end_play().unwrap(), "changes were reverted");
        assert_eq!(
            session.shown_transform(cube).map(|shown| shown.translation),
            Some([1.0, 2.0, 3.0]),
            "the scene's again after Stop"
        );
        // Not playing: live transforms are ignored.
        session.set_live_transforms(std::collections::BTreeMap::from([(cube, live)]));
        assert_eq!(
            session.shown_transform(cube).map(|shown| shown.translation),
            Some([1.0, 2.0, 3.0])
        );
        assert!(!session.is_playing());
        assert_eq!(
            session.project().scene.nodes[0].transform.translation,
            [1.0, 2.0, 3.0]
        );
        assert!(session.undo().unwrap());
        assert_eq!(
            session.project().scene.nodes[0].transform.translation,
            [9.0, 9.0, 9.0]
        );
        session.set_clear_on_play(false);
        session.log(LogLevel::Warning, "editor", "kept", None, None);
        session.begin_play();
        assert!(!session.end_play().unwrap(), "nothing changed");
        assert_eq!(session.console().count(), 1);
        assert_eq!(
            locate("game_runtime Fixed: Scripts/p.rhai (node 1): x (line 12, position 3)"),
            (Some("Scripts/p.rhai".into()), Some(12))
        );
        for _ in 0..MAX_CONSOLE + 5 {
            session.log(LogLevel::Info, "script", "x".repeat(5000), None, None);
        }
        assert_eq!(session.console().count(), MAX_CONSOLE);
        assert_eq!(
            session.console().next().unwrap().text,
            "kept",
            "a warning stays"
        );
        assert!(session.console().all(|entry| entry.text.len() <= 4096));
    }

    #[test]
    fn a_game_that_goes_to_another_scene_leaves_the_open_one_as_it_was() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session.add_cube().unwrap();
        session.add_cube().unwrap();
        session.save_as(&root.0.join("Second.ascene")).unwrap();
        session.undo().unwrap();
        session.save_as(&root.0.join("First.ascene")).unwrap();
        let first = serde_json::to_value(session.project()).unwrap();
        assert!(session.play_scene("Second").is_err(), "not playing");
        session.begin_play();
        session.prepare_play().unwrap();
        assert!(session.play_scene("Nowhere").is_err());
        session.play_scene("Second").unwrap();
        assert_eq!(session.project().scene.nodes.len(), 2);
        assert!(session.save().is_err(), "it would replace First");
        session.add_cube().unwrap();
        session.end_play().unwrap();
        assert_eq!(serde_json::to_value(session.project()).unwrap(), first);
        assert!(!session.is_dirty(), "saved before Play, saved after it");
        session.add_cube().unwrap();
        session.begin_play();
        session.play_scene("Second").unwrap();
        session.end_play().unwrap();
        assert!(session.is_dirty());
        session.undo().unwrap();
        assert_eq!(serde_json::to_value(session.project()).unwrap(), first);
    }

    #[test]
    fn light_objects_are_created_copied_edited_and_deleted() {
        use crate::object_catalog::ObjectType;
        use axiom_project::LightKind;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let request = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let sun = session
            .add_object(request, ObjectType::Light(LightKind::Directional))
            .unwrap();
        assert_eq!(session.selected(), Some(sun));
        assert!(session.project().empty_nodes.contains(&sun));
        let lights = session.project().resolved_lights().unwrap();
        assert!(
            lights.rig.directional.direction[1] > 0.5,
            "the sun is above"
        );
        assert!(crate::authoring::colliders::add_reason(&session, sun).is_none());

        let copy = session.duplicate(None).unwrap()[0];
        assert_eq!(
            session.project().lights.components[&copy].kind,
            LightKind::Directional
        );
        let mut settings = session.project().lights.components[&copy];
        settings.kind = LightKind::Point;
        settings.intensity = 20.0;
        session.edit_light(copy, settings).unwrap();
        let lights = session.project().resolved_lights().unwrap();
        assert_eq!(lights.rig.local.len(), 1);
        settings.intensity = 500.0;
        assert!(session.edit_light(copy, settings).is_err());
        session.undo().unwrap();
        assert_eq!(
            session.project().lights.components[&copy].kind,
            LightKind::Directional
        );

        session.request_delete_many(vec![sun, copy]);
        let request = session.take_delete_request().unwrap();
        session.delete_object(request).unwrap();
        assert!(session.project().lights.is_empty());
    }

    #[test]
    fn material_files_are_created_assigned_edited_undone_and_renamed() {
        use axiom_assets::surfaces::MaterialFile;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let mesh = |session: &mut ProjectSession| {
            let request = AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            session
                .add_object(
                    request,
                    crate::object_catalog::ObjectType::Mesh(axiom_assets::builtin::Primitive::Cube),
                )
                .unwrap()
        };
        let cube = mesh(&mut session);
        let path = session.create_material_file("Materials", "Red").unwrap();
        assert_eq!(path, "Materials/Red.amat");
        assert!(session.create_material_file("Materials", "Red").is_err());
        assert!(session.create_material_file("../x", "Red").is_err());
        session.assign_material(cube, Some(path.clone())).unwrap();
        let mut red = MaterialFile::load(&root.0, &path).unwrap();
        red.tint = [1.0, 0.0, 0.0, 1.0];
        session.edit_material(&path, red.clone()).unwrap();
        assert_eq!(MaterialFile::load(&root.0, &path).unwrap(), red);
        assert_eq!(session.project().surfaces.for_node(cube), Some(&red));
        // Undo restores the file too.
        session.undo().unwrap();
        assert_eq!(MaterialFile::load(&root.0, &path).unwrap().tint, [1.0; 4]);
        session.redo().unwrap();
        assert_eq!(MaterialFile::load(&root.0, &path).unwrap(), red);
        // Renaming the file keeps the assignment.
        crate::authoring::files::rename(&mut session, &path, "Crimson.amat").unwrap();
        assert_eq!(
            session.project().surfaces.assignments[&cube],
            "Materials/Crimson.amat"
        );
        // An unused file is edited on disk only.
        let blue = session.create_material_file("", "Blue").unwrap();
        let mut material = MaterialFile::load(&root.0, &blue).unwrap();
        material.pbr.metallic = 1.0;
        let revision = session.revision();
        session.edit_material(&blue, material.clone()).unwrap();
        assert_eq!(session.revision(), revision);
        assert_eq!(MaterialFile::load(&root.0, &blue).unwrap(), material);
        // A named material becomes a file.
        let other = mesh(&mut session);
        session.new_material(other, "Steel".into()).unwrap();
        let exported = session.export_material("Steel").unwrap();
        assert_eq!(session.project().surfaces.assignments[&other], exported);
    }

    #[test]
    fn builds_run_in_the_background_and_report_once() {
        fn fake(_: &ProjectSession) -> Result<crate::system_builder::BuildJob> {
            let (sender, result) = std::sync::mpsc::channel();
            sender
                .send(Ok(PathBuf::from("/nowhere/builds/game/Game")))
                .unwrap();
            Ok(crate::system_builder::BuildJob {
                result,
                warnings: std::sync::mpsc::channel().1,
            })
        }
        fn broken(_: &ProjectSession) -> Result<crate::system_builder::BuildJob> {
            let (sender, result) = std::sync::mpsc::channel();
            sender
                .send(Err(Error("player build failed".into())))
                .unwrap();
            Ok(crate::system_builder::BuildJob {
                result,
                warnings: std::sync::mpsc::channel().1,
            })
        }
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        session
            .start_build(BuilderDriver { start: fake }, false)
            .unwrap();
        assert!(session.is_building());
        assert!(session
            .start_build(BuilderDriver { start: fake }, false)
            .is_err());
        let outcome = session.poll_build().unwrap();
        assert!(outcome.ok && !outcome.launched);
        assert!(session.poll_build().is_none() && !session.is_building());
        assert_eq!(
            session.build_status().1.unwrap().path.as_deref(),
            Some("/nowhere/builds/game/Game")
        );
        session
            .start_build(BuilderDriver { start: broken }, true)
            .unwrap();
        let outcome = session.poll_build().unwrap();
        assert!(!outcome.ok && !outcome.launched);
        assert!(session
            .console()
            .last()
            .unwrap()
            .text
            .contains("player build failed"));
        // The profiler records plain samples and reports them.
        session.profiler_mut().record(crate::profiler::FrameSample {
            frame_ms: 16.0,
            ..Default::default()
        });
        assert_eq!(session.profiler().report()["count"], 1);
    }

    #[test]
    fn audio_components_are_added_edited_copied_and_removed() {
        use crate::object_catalog::ObjectType;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let add = |session: &mut ProjectSession| {
            let request = crate::object_catalog::AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            session.add_object(request, ObjectType::Empty).unwrap()
        };
        let a = add(&mut session);
        let b = add(&mut session);
        session.set_audio_component(&[a, b], "echo", true).unwrap();
        assert!(session.set_audio_component(&[a], "echo", true).is_err());
        assert!(session
            .set_audio_component(&[a, b], "listener", true)
            .is_err());
        session.set_audio_component(&[a], "listener", true).unwrap();
        // One listener: adding it elsewhere moves it.
        session.set_audio_component(&[b], "listener", true).unwrap();
        let effects = &session.project().audio_effects;
        assert_eq!(effects.listener(), Some(b));
        assert!(effects.components[&a].echo.is_some());
        let mut edited = effects.components[&a];
        edited.echo.as_mut().unwrap().delay_ms = 250.0;
        session.set_audio_effects(a, edited).unwrap();
        edited.echo.as_mut().unwrap().delay_ms = 9000.0;
        assert!(session.set_audio_effects(a, edited).is_err());
        // A copy keeps the filters but not the listener.
        let copy = session.duplicate(Some(&[b])).unwrap()[0];
        let effects = &session.project().audio_effects;
        assert!(effects.components[&copy].echo.is_some());
        assert!(!effects.components[&copy].listener);
        session.set_audio_component(&[a], "echo", false).unwrap();
        assert!(!session.project().audio_effects.components.contains_key(&a));
        session.undo().unwrap();
        assert_eq!(
            session.project().audio_effects.components[&a]
                .echo
                .unwrap()
                .delay_ms,
            250.0
        );
        let context = crate::project_commands::audio_effects(&session, a).unwrap();
        assert_eq!(context["effects"]["echo"]["delay_ms"], 250.0);
        assert!(context["listener_elsewhere"].is_string());
    }

    #[test]
    fn mesh_filters_and_renderers_follow_unity() {
        use crate::object_catalog::ObjectType;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let request = |session: &ProjectSession| AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let cube = session
            .add_object(request(&session), ObjectType::parse("cube").unwrap())
            .unwrap();
        let empty = session
            .add_object(request(&session), ObjectType::Empty)
            .unwrap();
        assert_eq!(session.mesh_components(cube), (true, true, false));
        assert_eq!(session.mesh_components(empty), (false, false, false));
        // Removing the Mesh Filter empties the object; the renderer stays.
        session.remove_mesh_component(cube, "mesh_filter").unwrap();
        assert!(session.project().empty_nodes.contains(&cube));
        assert_eq!(session.mesh_components(cube), (false, true, false));
        // A filter without a mesh, then a mesh: drawn again.
        session.add_mesh_component(&[cube], "mesh_filter").unwrap();
        assert_eq!(session.mesh_components(cube), (true, true, false));
        session
            .set_mesh(cube, Some("__axiom_builtin__/sphere.json"))
            .unwrap();
        assert!(!session.project().empty_nodes.contains(&cube));
        assert!(session.project().meshes.empty_filters.is_empty());
        // An empty object given a filter and a mesh has no renderer.
        session.add_mesh_component(&[empty], "mesh_filter").unwrap();
        session
            .set_mesh(empty, Some("__axiom_builtin__/cube.json"))
            .unwrap();
        assert_eq!(session.mesh_components(empty), (true, false, false));
        assert!(session.project().meshes.draw(empty, false).is_none());
        session
            .add_mesh_component(&[empty], "mesh_renderer")
            .unwrap();
        assert!(session.project().meshes.draw(empty, false).is_some());
        assert!(session
            .add_mesh_component(&[empty], "mesh_renderer")
            .is_err());
        assert!(session
            .add_mesh_component(&[empty], "skinned_mesh_renderer")
            .is_err());
        assert!(session.set_mesh(empty, Some("../outside.json")).is_err());
        session
            .set_mesh_renderer(empty, false, serde_json::json!({"enabled": false}))
            .unwrap();
        assert!(session.project().meshes.draw(empty, false).is_none());
        assert!(session
            .set_mesh_renderer(empty, true, serde_json::json!({}))
            .is_err());
        session.set_mesh(empty, None).unwrap();
        assert!(session.project().meshes.empty_filters.contains(&empty));
        session.undo().unwrap();
        assert!(session.project().meshes.empty_filters.is_empty());
    }

    #[test]
    fn canvases_and_layout_components_are_created_edited_and_removed() {
        use crate::object_catalog::ObjectType;
        use axiom_project::UiComponentKind as Kind;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let request = |session: &ProjectSession, parent| AddRequest {
            parent,
            generation: session.document_generation(),
        };
        let canvas = session
            .add_object(request(&session, None), ObjectType::Canvas)
            .unwrap();
        let project = session.project();
        assert_eq!(
            project.ui.kinds(canvas),
            vec![Kind::Canvas, Kind::CanvasScaler, Kind::RectTransform]
        );
        assert!(project.events.graphic_raycasters.contains_key(&canvas));
        let system = project
            .events
            .event_system()
            .expect("an Event System came along");
        assert_ne!(system, canvas);
        // A second canvas does not add another Event System.
        let second = session
            .add_object(request(&session, None), ObjectType::Canvas)
            .unwrap();
        assert_eq!(session.project().events.event_systems.len(), 1);
        // Ready elements go to the canvas, with one step to take them back.
        use crate::interface_objects::Element;
        let count = session.project().scene.nodes.len();
        let slider = session
            .add_object(
                request(&session, None),
                ObjectType::Interface(Element::Slider),
            )
            .unwrap();
        let nodes = &session.project().scene.nodes;
        assert_eq!(nodes.len(), count + 6);
        let own = nodes.iter().find(|node| node.id == slider).unwrap();
        assert_eq!(own.parent, Some(canvas));
        assert_eq!(session.selection(), [slider]);
        session
            .add_object(
                request(&session, Some(slider)),
                ObjectType::Interface(Element::Text),
            )
            .unwrap();
        let nodes = &session.project().scene.nodes;
        assert_eq!(nodes.last().unwrap().parent, Some(slider));
        session.undo().unwrap();
        session.undo().unwrap();
        assert_eq!(session.project().scene.nodes.len(), count);
        // Where there is no canvas one comes along, and the Event System.
        let empty = Temp::new();
        let mut other = ProjectSession::new(&empty.0).unwrap();
        other
            .add_object(
                request(&other, None),
                ObjectType::Interface(Element::Button),
            )
            .unwrap();
        assert_eq!(other.project().scene.nodes.len(), 4);
        assert_eq!(other.project().ui.canvases.len(), 1);
        assert_eq!(other.project().events.event_systems.len(), 1);
        other.undo().unwrap();
        assert!(other.project().scene.nodes.is_empty());
        // Empty objects under a canvas get a Rect Transform; others don't.
        let panel = session
            .add_object(request(&session, Some(canvas)), ObjectType::Empty)
            .unwrap();
        let outside = session
            .add_object(request(&session, None), ObjectType::Empty)
            .unwrap();
        assert!(session.project().ui.has(panel, Kind::RectTransform));
        assert!(!session.project().ui.has(outside, Kind::RectTransform));
        // Add, edit and remove; a scaler brings its canvas.
        session
            .add_ui_component(&[canvas], Kind::HorizontalLayoutGroup)
            .unwrap();
        assert!(
            session
                .add_ui_component(&[canvas], Kind::VerticalLayoutGroup)
                .is_err(),
            "one layout group per object"
        );
        session
            .add_ui_component(&[outside], Kind::CanvasScaler)
            .unwrap();
        assert!(session.project().ui.has(outside, Kind::Canvas));
        session.undo().unwrap();
        assert!(
            !session.project().ui.has(outside, Kind::Canvas),
            "one undo step"
        );
        session
            .set_ui_component(
                panel,
                Kind::RectTransform,
                serde_json::json!({"anchor_min": [0, 0], "anchor_max": [1, 1], "size_delta": [-20, -20]}),
            )
            .unwrap();
        assert_eq!(
            session.project().ui.rect_transforms[&panel].anchor_max,
            [1.0, 1.0]
        );
        assert!(
            session
                .set_ui_component(
                    panel,
                    Kind::RectTransform,
                    serde_json::json!({"anchor_min": [0.8, 0], "anchor_max": [0.2, 1]})
                )
                .is_err(),
            "anchors stay ordered"
        );
        assert!(
            session
                .set_ui_component(panel, Kind::Canvas, serde_json::json!({}))
                .is_err(),
            "no canvas on the panel"
        );
        session
            .remove_ui_component(second, Kind::CanvasScaler)
            .unwrap();
        assert!(!session.project().ui.has(second, Kind::CanvasScaler));
        assert!(session
            .remove_ui_component(second, Kind::CanvasScaler)
            .is_err());
    }

    #[test]
    fn particle_systems_are_created_edited_copied_and_removed() {
        use crate::object_catalog::ObjectType;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let request = crate::object_catalog::AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let events = session
            .add_object(request, ObjectType::EventSystem)
            .unwrap();
        assert_eq!(session.project().events.kinds(events).len(), 2);
        let again = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        assert!(
            session.add_object(again, ObjectType::EventSystem).is_err(),
            "one per scene"
        );
        let request = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let fire = session.add_object(request, ObjectType::Particles).unwrap();
        assert!(session.project().empty_nodes.contains(&fire));
        let mut settings = session.project().particles.components[&fire].clone();
        settings.burst = 50;
        settings.shape = axiom_project::ParticleShape::Sphere;
        session.set_particles(fire, Some(settings.clone())).unwrap();
        let copy = session.duplicate(Some(&[fire])).unwrap()[0];
        assert_eq!(session.project().particles.components[&copy], settings);
        settings.rate = -5.0;
        assert!(session.set_particles(fire, Some(settings.clone())).is_err());
        session.set_particles(fire, None).unwrap();
        assert!(!session.project().particles.components.contains_key(&fire));
        session.undo().unwrap();
        assert_eq!(session.project().particles.components[&fire].burst, 50);
        let before = session.particle_restarts();
        session.restart_particles();
        assert_eq!(session.particle_restarts(), before + 1);
    }

    /// Terrains added and undone leave no files once the undo cannot be
    /// taken back; those a scene on the disk names stay.
    #[test]
    fn terrains_nobody_gets_back_to_leave_no_files() {
        use axiom_project::EffectKind;
        let root = Temp::new();
        std::fs::create_dir_all(root.0.join("Terrains/Mine-1")).unwrap();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let folders = || {
            let entries = std::fs::read_dir(root.0.join("Terrains")).unwrap();
            entries.flatten().count() - 1
        };
        let add = |session: &mut ProjectSession| {
            let request = AddRequest {
                parent: None,
                generation: session.document_generation(),
            };
            let id = session.add_object(request, ObjectType::Empty).unwrap();
            session.add_effect(&[id], EffectKind::Terrain).unwrap();
            id
        };
        for _ in 0..4 {
            add(&mut session);
            assert_eq!(folders(), 1, "what was undone before is gone");
            session.undo().unwrap();
            session.undo().unwrap();
            // It can still be done again.
            assert_eq!(folders(), 1);
            session.redo().unwrap();
            session.redo().unwrap();
            let project = session.project();
            project.validate_assets(session.root()).unwrap();
            session.undo().unwrap();
            session.undo().unwrap();
        }
        // Saved, deleted and changed: the file on the disk needs it.
        let id = add(&mut session);
        session.save_new(&root.0.join("One.ascene")).unwrap();
        session.undo().unwrap();
        session.undo().unwrap();
        session.add_cube().unwrap();
        assert_eq!(folders(), 1);
        // Another file of the author's keeps the folder.
        session.save().unwrap();
        add(&mut session);
        let folder = std::fs::read_dir(root.0.join("Terrains"))
            .unwrap()
            .flatten();
        let mine = folder
            .map(|entry| entry.path())
            .find(|path| path.join("white.ppm").exists() && !path.ends_with("Mine-1"))
            .unwrap();
        std::fs::write(mine.join("notes.txt"), "mine").unwrap();
        drop(session);
        assert_eq!(std::fs::read_dir(&mine).unwrap().count(), 1);
        assert!(root.0.join("Terrains/Mine-1").exists(), "{id}");
    }

    #[test]
    fn rigidbodies_are_added_edited_copied_and_removed() {
        use crate::object_catalog::ObjectType;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let cube = session.add_cube().unwrap();
        assert!(crate::authoring::colliders::rigidbody_reason(&session, cube).is_none());
        crate::authoring::colliders::add_rigidbody(&mut session, cube).unwrap();
        let spec = session.project().collider(cube).unwrap().clone();
        assert!(spec.dynamic, "a fitted box collider comes with it");
        assert!(spec.physics.rotate && spec.physics.angular_damping == 0.05);
        assert_eq!(spec.physics.friction_combine, axiom_game::Combine::Average);
        assert!(crate::authoring::colliders::add_rigidbody(&mut session, cube).is_err());
        let mut edited = spec.clone();
        edited.physics.mass = 5.0;
        edited.physics.trigger = true;
        edited.physics.bounciness = 0.5;
        session.set_collider(cube, edited.clone()).unwrap();
        let copy = session.duplicate(Some(&[cube])).unwrap()[0];
        assert_eq!(
            session.project().collider(copy).unwrap().physics,
            edited.physics
        );
        session.undo().unwrap();
        crate::authoring::colliders::remove_rigidbody(&mut session, cube).unwrap();
        let kept = session.project().collider(cube).unwrap();
        assert!(!kept.dynamic);
        assert_eq!(kept.physics.mass, 1.0);
        assert!(!kept.physics.rotate && kept.physics.angular_damping == 0.0);
        assert!(kept.physics.trigger && kept.physics.bounciness == 0.5);
        session.undo().unwrap();
        assert!(session.project().collider(cube).unwrap().dynamic);
        let mut wrong = edited;
        wrong.physics.mass = 0.0;
        assert!(session.set_collider(cube, wrong).is_err());
        let request = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let light = session
            .add_object(request, ObjectType::Light(axiom_project::LightKind::Point))
            .unwrap();
        crate::authoring::colliders::add_rigidbody(&mut session, light).unwrap();
        assert!(crate::authoring::colliders::rigidbody_reason(&session, light).is_some());
    }

    #[test]
    fn audio_sources_are_added_edited_copied_and_deleted() {
        use crate::object_catalog::ObjectType;
        let root = Temp::new();
        std::fs::create_dir_all(root.0.join("Audio")).unwrap();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        std::fs::copy(
            repo.join("testdata/orb-run/Audio/chime.ogg"),
            root.0.join("Audio/chime.ogg"),
        )
        .unwrap();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let request = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let speaker = session.add_object(request, ObjectType::Audio).unwrap();
        assert!(session.project().audio.components.contains_key(&speaker));
        let cube = session.add_cube().unwrap();
        let settings = axiom_project::AudioSourceSettings {
            clip: Some("Audio/chime.ogg".into()),
            volume: 0.5,
            ..Default::default()
        };
        session.set_audio(cube, Some(settings.clone())).unwrap();
        session.project().validate_assets(&root.0).unwrap();
        let copy = session.duplicate(Some(&[cube])).unwrap()[0];
        assert_eq!(session.project().audio.components[&copy], settings);
        session.undo().unwrap();
        session.set_audio(cube, None).unwrap();
        session.undo().unwrap();
        assert!(session.project().audio.components.contains_key(&cube));
        // Renaming the clip keeps the reference.
        crate::authoring::files::rename(&mut session, "Audio/chime.ogg", "bell.ogg").unwrap();
        assert_eq!(
            session.project().audio.components[&cube].clip.as_deref(),
            Some("Audio/bell.ogg")
        );
        session.request_delete_many(vec![speaker, cube]);
        let request = session.take_delete_request().unwrap();
        session.delete_object(request).unwrap();
        assert!(session.project().audio.is_empty());
    }

    #[test]
    fn prefabs_are_created_placed_applied_reverted_and_unpacked() {
        use crate::authoring::prefabs;
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let body = session.add_cube().unwrap();
        let wheel = session.add_cube().unwrap();
        let (generation, revision) = (session.document_generation(), session.revision());
        session
            .reparent_object(wheel, Some(body), generation, revision)
            .unwrap();
        let path = prefabs::create(&mut session, body, None).unwrap();
        assert!(path.starts_with("Prefabs/") && path.ends_with(".aprefab"));
        assert!(root.0.join(&path).is_file());
        assert_eq!(prefabs::info(&session, wheel)["instance"]["root"], body);

        let copy = prefabs::instantiate(&mut session, &path, None, Some([4.0, 0.0, 0.0])).unwrap();
        assert_eq!(session.selected(), Some(copy));
        assert_eq!(session.project().scene.nodes.len(), 4);
        assert_eq!(prefabs::info(&session, copy)["instance"]["modified"], false);

        // Change the copy's child, apply: the first instance follows.
        let child = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.parent == Some(copy))
            .unwrap()
            .clone();
        let mut moved = child.transform;
        moved.scale = [0.5; 3];
        session
            .edit_node(child.id, child.name.clone(), moved)
            .unwrap();
        assert_eq!(prefabs::info(&session, copy)["instance"]["modified"], true);
        prefabs::apply(&mut session, child.id).unwrap();
        let scale_of = |session: &ProjectSession, parent: u32| {
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.parent == Some(parent))
                .unwrap()
                .transform
                .scale[0]
        };
        assert_eq!(scale_of(&session, body), 0.5);
        assert_eq!(prefabs::info(&session, body)["instance"]["modified"], false);
        // The copy keeps its own position.
        let copy_node = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.id == copy)
            .unwrap();
        assert_eq!(copy_node.transform.translation[0], 4.0);

        // Revert an edit, then unpack.
        let child = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.parent == Some(body))
            .unwrap()
            .clone();
        let mut grown = child.transform;
        grown.scale = [2.0; 3];
        session
            .edit_node(child.id, child.name.clone(), grown)
            .unwrap();
        prefabs::revert(&mut session, body).unwrap();
        assert_eq!(scale_of(&session, body), 0.5);
        session.undo().unwrap();
        assert_eq!(scale_of(&session, body), 2.0);
        prefabs::unpack(&mut session, body).unwrap();
        assert!(prefabs::info(&session, body)["instance"].is_null());
        // A renamed prefab file keeps its instances.
        crate::authoring::files::rename(&mut session, &path, "Car.aprefab").unwrap();
        assert_eq!(
            session.project().prefabs.get(&copy).map(String::as_str),
            Some("Prefabs/Car.aprefab")
        );
    }

    #[test]
    fn multi_selection_duplicate_paste_and_delete_many() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let a = session.add_cube().unwrap();
        let b = session.add_cube().unwrap();
        let c = session.add_cube().unwrap();
        session.select(Some(a)).unwrap();
        session.select_with(&[b], SelectMode::Add).unwrap();
        session.select_with(&[c], SelectMode::Toggle).unwrap();
        assert_eq!(session.selection(), [a, b, c]);
        session.select_with(&[b], SelectMode::Toggle).unwrap();
        assert_eq!(session.selection(), [a, c]);
        assert_eq!(session.selected(), Some(c));
        assert!(session.select_with(&[999], SelectMode::Add).is_err());

        let nodes = |session: &ProjectSession| session.project().scene.nodes.len();
        let copies = session.duplicate(None).unwrap();
        assert_eq!(copies.len(), 2);
        assert_eq!(session.selection(), copies.as_slice());
        assert_eq!(nodes(&session), 5);
        // A paste is one undo step.
        let clip = session.copy_objects(Some(&[a])).unwrap();
        let pasted = session
            .paste_objects(&clip, PasteTarget::Under(Some(b)))
            .unwrap();
        assert_eq!(nodes(&session), 6);
        let node = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.id == pasted[0])
            .unwrap();
        assert_eq!(node.parent, Some(b));
        session.undo().unwrap();
        assert_eq!(nodes(&session), 5);

        session.request_delete_many(copies.clone());
        let request = session.take_delete_request().unwrap();
        assert_eq!(request.ids, copies);
        session.delete_object(request).unwrap();
        assert_eq!(nodes(&session), 3);
        assert!(session.selection().is_empty());
    }

    #[test]
    fn colliders_and_children_combine_and_children_move_between_parents() {
        let root = Temp::new();
        let mut session = ProjectSession::new(&root.0).unwrap();
        let first = session.add_cube().unwrap();
        let child = session.add_cube().unwrap();
        let second = session.add_cube().unwrap();
        for id in [first, child, second] {
            crate::authoring::colliders::add(&mut session, id, axiom_game::ColliderShape::Box)
                .unwrap();
        }
        let reparent = |session: &mut ProjectSession, parent| {
            let (generation, revision) = (session.document_generation(), session.revision());
            session.reparent_object(child, parent, generation, revision)
        };
        reparent(&mut session, Some(first)).unwrap();
        reparent(&mut session, Some(second)).unwrap();
        assert_eq!(
            session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == child)
                .unwrap()
                .parent,
            Some(second)
        );
        // A parent can get a collider and a script after it has children.
        let parent = session.add_cube().unwrap();
        reparent(&mut session, Some(parent)).unwrap();
        assert_eq!(
            crate::authoring::colliders::add_reason(&session, parent),
            None
        );
        assert_eq!(
            crate::authoring::scripts::add_reason(&session, parent),
            None
        );
        crate::authoring::colliders::add(&mut session, parent, axiom_game::ColliderShape::Box)
            .unwrap();
        // Play builds a game from it.
        session
            .project()
            .start_portable_game(session.root())
            .unwrap();
    }

    struct CustomUi;
    impl Plugin for CustomUi {
        fn name(&self) -> &'static str {
            UI_ROLE
        }
        fn dependencies(&self) -> &'static [&'static str] {
            &[PROJECT_ROLE]
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(UiDriver {
                run: |app| {
                    assert!(app.engine().services().get::<ProjectSession>().is_some());
                    assert_eq!(
                        app.engine().role(UI_ROLE).unwrap().implementation,
                        "test_ui"
                    );
                    let settings = app.engine().services().get::<PluginSettings>().unwrap();
                    let ui = settings
                        .entries()
                        .iter()
                        .find(|entry| entry.info.role == UI_ROLE)
                        .unwrap();
                    assert!(ui.system && ui.enabled && ui.active);
                    assert_eq!(ui.info.implementation, "test_ui");
                    Ok(())
                },
            })
        }
    }

    struct OptionalCounter;
    impl Plugin for OptionalCounter {
        fn name(&self) -> &'static str {
            "optional_counter"
        }
        fn dependencies(&self) -> &'static [&'static str] {
            &[PROJECT_ROLE]
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(42_u64)
        }
    }

    struct OptionalConsumer;
    impl Plugin for OptionalConsumer {
        fn name(&self) -> &'static str {
            "optional_consumer"
        }
        fn dependencies(&self) -> &'static [&'static str] {
            &["optional_counter"]
        }
        fn build(&self, context: &mut PluginContext) -> Result<()> {
            context.service(7_u32)
        }
    }
    static PROJECT_REQUIREMENT: [Requirement; 1] =
        [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];
    static COUNTER_REQUIREMENT: [Requirement; 1] = [Requirement::new("optional_counter", 1)];

    fn optional() -> Vec<OptionalProvider<'static>> {
        vec![
            OptionalProvider {
                provider: Provider::new(
                    OptionalCounter,
                    1,
                    "test_counter",
                    1,
                    &PROJECT_REQUIREMENT,
                )
                .unwrap(),
                enabled_by_default: true,
            },
            OptionalProvider {
                provider: Provider::new(
                    OptionalConsumer,
                    1,
                    "test_consumer",
                    1,
                    &COUNTER_REQUIREMENT,
                )
                .unwrap(),
                enabled_by_default: true,
            },
        ]
    }

    #[test]
    fn optional_preferences_recompose_real_providers_and_lock_system_roles() {
        let root = Temp::new();
        let path = root.0.join(".axiom/plugin-settings.json");
        let mut app = build_with_plugins(&root.0, None, optional(), Some(&path)).unwrap();
        assert_eq!(app.engine().services().get::<u64>(), Some(&42));
        assert_eq!(app.engine().services().get::<u32>(), Some(&7));
        let settings = app
            .engine_mut()
            .services_mut()
            .get_mut::<PluginSettings>()
            .unwrap();
        assert_eq!(settings.entries().len(), 7);
        assert!(settings
            .set_enabled(crate::system_builder::BUILDER_ROLE, false)
            .is_err());
        assert!(settings.set_enabled(SCENE_ROLE, false).is_err());
        assert!(settings
            .entries()
            .iter()
            .filter(|entry| entry.system)
            .all(|entry| entry.active && entry.enabled));
        assert!(settings.set_enabled(UI_ROLE, false).is_err());
        assert!(settings.set_enabled(PROJECT_ROLE, false).is_err());
        assert!(settings.set_enabled("optional_counter", false).is_err());
        assert!(!path.exists());
        settings.set_enabled("optional_consumer", false).unwrap();
        settings.set_enabled("optional_counter", false).unwrap();
        assert!(settings.restart_required());
        assert_eq!(app.engine().services().get::<u64>(), Some(&42));
        drop(app);
        let mut app = build_with_plugins(&root.0, None, optional(), Some(&path)).unwrap();
        assert!(app.engine().role("optional_counter").is_none());
        assert!(app.engine().services().get::<u64>().is_none());
        let settings = app
            .engine_mut()
            .services_mut()
            .get_mut::<PluginSettings>()
            .unwrap();
        assert!(!settings.restart_required());
        assert!(settings.set_enabled("optional_consumer", true).is_err());
        settings.set_enabled("optional_counter", true).unwrap();
        settings.set_enabled("optional_consumer", true).unwrap();
        drop(app);
        let app = build_with_plugins(&root.0, None, optional(), Some(&path)).unwrap();
        assert_eq!(app.engine().services().get::<u64>(), Some(&42));
        assert_eq!(app.engine().services().get::<u32>(), Some(&7));
        assert!(!app
            .engine()
            .services()
            .get::<PluginSettings>()
            .unwrap()
            .restart_required());
    }

    #[test]
    fn preferences_cannot_disable_required_roles_or_publish_failed_writes() {
        let root = Temp::new();
        let path = root.0.join("prefs.json");
        std::fs::write(&path, br#"{"version":1,"enabled":{"ui":false}}"#).unwrap();
        assert!(build_with_plugins(&root.0, None, optional(), Some(&path)).is_err());
        std::fs::remove_file(&path).unwrap();
        let mut app = build_with_plugins(&root.0, None, optional(), Some(&path)).unwrap();
        std::fs::create_dir(&path).unwrap();
        let settings = app
            .engine_mut()
            .services_mut()
            .get_mut::<PluginSettings>()
            .unwrap();
        assert!(settings.set_enabled("optional_consumer", false).is_err());
        assert!(!settings.restart_required());
        assert!(settings.entries().iter().all(|entry| entry.enabled));
    }

    #[test]
    fn native_ui_provider_is_replaceable_without_changing_project_service() {
        let root = Temp::new();
        let app = build(&root.0, None).unwrap();
        assert_eq!(
            app.engine().role(UI_ROLE).unwrap().implementation,
            "system_ui"
        );
        let replacement =
            Provider::new(CustomUi, UI_REVISION, "test_ui", 1, UI_REQUIREMENTS).unwrap();
        run(root.0.clone(), Some(replacement)).unwrap();
        let incompatible =
            Provider::new(CustomUi, UI_REVISION + 1, "test_ui", 1, UI_REQUIREMENTS).unwrap();
        assert!(build(&root.0, Some(incompatible)).is_err());
    }
}
