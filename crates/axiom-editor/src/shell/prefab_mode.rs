//! A prefab open for editing, as in Unity's Prefab Mode: the scene is put
//! aside with everything that belongs to it, its undo history and running
//! game too, and the prefab is the open document. All tools work on it as on
//! a scene. What is saved goes to the file and to the instances in the scene.
use super::*;
use axiom_project::{is_material_file, Prefab};
use std::time::{Duration, Instant, SystemTime};

/// What belongs to one open document. The session holds the parts of the one
/// that is worked on; those of the other are here.
pub(super) struct Document {
    project: Project,
    path: Option<PathBuf>,
    revision: u64,
    saved_revision: u64,
    content_revision: u64,
    document_generation: u64,
    selection: Vec<u32>,
    selected_file: Option<FileSelection>,
    add_request: Option<AddRequest>,
    catalog_target: Option<AddRequest>,
    delete_request: Option<DeleteRequest>,
    frame_request: Option<u32>,
    view_point: [f32; 3],
    history: History,
    followed: Vec<Follow>,
    made_terrains: crate::authoring::orphans::MadeTerrains,
    play: Option<(Project, u64)>,
    play_followed: usize,
    shown: Option<(u64, Project)>,
    joined: Vec<std::sync::Arc<Project>>,
    other_scene: Option<usize>,
    live_transforms: std::collections::BTreeMap<u32, axiom_scene::Transform>,
    animator_preview: Option<(u32, usize)>,
    tile_brush: Option<TileBrush>,
}

impl Document {
    fn swap(&mut self, session: &mut ProjectSession) {
        macro_rules! swap {
            ($($field:ident),* $(,)?) => {
                $(std::mem::swap(&mut self.$field, &mut session.$field);)*
            };
        }
        swap!(
            project,
            path,
            revision,
            saved_revision,
            content_revision,
            document_generation,
            selection,
            selected_file,
            add_request,
            catalog_target,
            delete_request,
            frame_request,
            view_point,
            history,
            followed,
            made_terrains,
            play,
            play_followed,
            shown,
            joined,
            other_scene,
            live_transforms,
            animator_preview,
            tile_brush,
        );
    }
}

/// What came to a scene from outside its own edits. States of it from before
/// get it when they come back, so that undoing something else in the scene
/// does not bring old prefabs or materials with it.
pub(super) enum Follow {
    Prefab {
        path: String,
        before: std::sync::Arc<Prefab>,
        now: std::sync::Arc<Prefab>,
    },
    Material {
        path: String,
        now: Box<axiom_assets::surfaces::SurfaceMaterial>,
    },
}

/// When a file was written, and its size.
type Stamp = Option<(SystemTime, u64)>;

pub(super) struct PrefabMode {
    path: String,
    root: u32,
    /// The file as it was read or written last.
    base: Prefab,
    stamp: Stamp,
    looked: Instant,
    auto_save: bool,
    /// Somebody else wrote the file: [`ProjectSession::settle_prefab_file`].
    changed_outside: bool,
    /// The scene, or the prefab while the scene is worked on.
    other: Document,
    /// The scene is in the session for a moment.
    in_scene: bool,
}

/// What the editor shows about the open prefab.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PrefabState {
    pub path: String,
    pub name: String,
    pub root: u32,
    pub dirty: bool,
    pub auto_save: bool,
    pub changed_outside: bool,
    /// The game runs meanwhile.
    pub playing: bool,
}

/// Asked of the window, which asks about unsaved changes first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefabRequest {
    Open(String),
    Close,
}

/// What to do when the file was changed by somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    Mine,
    File,
}

/// Documents count from numbers far apart: what remembers a revision never
/// takes one of them for the other.
const APART: u64 = 1 << 32;

fn stamp(file: &Path) -> Stamp {
    let found = std::fs::metadata(file).ok()?;
    Some((found.modified().ok()?, found.len()))
}

/// How a prefab is lit while nothing else is there; not part of the file.
fn stage(root: &Path) -> Result<Project> {
    let mut project = Project::new_scene(root)?;
    let around = &mut project.visual.environment;
    around.enabled = true;
    around.source = axiom_render::environment::EnvironmentSource::Studio;
    Ok(project)
}

/// The prefab as a document: its objects by their numbers in the file.
/// Returns its root as well.
fn unfolded(root: &Path, prefab: &Prefab) -> Result<(Project, u32)> {
    let (mut project, id) = stage(root)?.stage_unfold(prefab)?;
    crate::authoring::prefabs::adopt_mesh_settings(&mut project, &stage(root)?, root);
    let own = project.ui.rekey(|other| (other == id).then_some(id));
    if !own.is_empty() && own.canvases.is_empty() {
        // An element of an interface needs something to lie on.
        project.stage_canvas(id)?;
    }
    Ok((project, id))
}

impl ProjectSession {
    fn stamp_of(&self, path: &str) -> Stamp {
        stamp(&self.root.join(path))
    }

    /// The prefab that is open for editing.
    pub fn prefab_state(&self) -> Option<PrefabState> {
        let mode = self.prefab_mode.as_ref()?;
        let (revision, saved) = match mode.in_scene {
            true => (mode.other.revision, mode.other.saved_revision),
            false => (self.revision, self.saved_revision),
        };
        let name = mode.path.rsplit('/').next().unwrap_or(&mode.path);
        let playing = if mode.in_scene {
            self.play.is_some()
        } else {
            mode.other.play.is_some()
        };
        Some(PrefabState {
            name: name.trim_end_matches(".aprefab").to_owned(),
            path: mode.path.clone(),
            root: mode.root,
            dirty: revision != saved,
            auto_save: mode.auto_save,
            changed_outside: mode.changed_outside,
            playing,
        })
    }

    /// Whether the document that is worked on is a prefab.
    pub fn in_prefab(&self) -> bool {
        self.prefab_mode.as_ref().is_some_and(|mode| !mode.in_scene)
    }

    /// Whether a game runs, whatever document is worked on.
    pub fn game_runs(&self) -> bool {
        let mode = self.prefab_mode.as_ref();
        self.play.is_some() || mode.is_some_and(|mode| mode.other.play.is_some())
    }

    /// The document that is not worked on.
    pub(crate) fn aside(&self) -> Option<&Project> {
        self.prefab_mode.as_ref().map(|mode| &mode.other.project)
    }

    pub(super) fn aside_is_dirty(&self) -> bool {
        let mode = self.prefab_mode.as_ref();
        mode.is_some_and(|mode| mode.other.revision != mode.other.saved_revision)
    }

    /// Do something with the scene while a prefab is open: what runs, saves
    /// or draws the scene. Without one it is just done.
    pub fn with_scene<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        self.turn_to(true);
        let result = work(self);
        // Another project may have been opened: then there is no prefab.
        self.turn_to(false);
        result
    }

    fn turn_to(&mut self, scene: bool) {
        let Some(mut mode) = self.prefab_mode.take() else {
            return;
        };
        if mode.in_scene != scene {
            mode.other.swap(self);
            mode.in_scene = scene;
        }
        self.prefab_mode = Some(mode);
    }

    /// Open a prefab for editing. One that is open and has unsaved changes
    /// has to be closed first.
    pub fn open_prefab(&mut self, path: &str) -> Result<()> {
        if let Some(open) = self.prefab_state() {
            if open.path == path {
                return Ok(());
            }
            if open.dirty {
                return Err(Error(format!(
                    "the prefab {} has unsaved changes: save them or close it without",
                    open.path
                )));
            }
        }
        // Everything that may fail comes first.
        let stamp = self.stamp_of(path);
        let base = Prefab::load(&self.root, path)?;
        let (project, root) = unfolded(&self.root, &base)?;
        let (project, errors) = project.refresh_material_files(&self.root);
        if self.prefab_mode.is_some() {
            self.close_prefab(false)?;
        }
        self.end_edit_group();
        self.audio.stop_preview();
        self.documents += 1;
        let from = self.documents * APART;
        let mut other = Document {
            project,
            path: None,
            revision: from,
            saved_revision: from,
            content_revision: from,
            document_generation: from,
            selection: vec![root],
            selected_file: None,
            add_request: None,
            catalog_target: None,
            delete_request: None,
            frame_request: Some(root),
            view_point: [0.0; 3],
            history: History::default(),
            followed: Vec::new(),
            made_terrains: Default::default(),
            play: None,
            play_followed: 0,
            shown: None,
            joined: Vec::new(),
            other_scene: None,
            live_transforms: Default::default(),
            animator_preview: None,
            tile_brush: None,
        };
        other.swap(self);
        self.prefab_mode = Some(Box::new(PrefabMode {
            path: path.to_owned(),
            root,
            base,
            stamp,
            looked: Instant::now(),
            auto_save: self.prefab_auto_save,
            changed_outside: false,
            other,
            in_scene: false,
        }));
        for error in errors {
            let text = format!("Материал из файла не обновлён: {error}");
            self.log(LogLevel::Warning, "editor", text, None, None);
        }
        for lost in self.project.lost_files(&self.root) {
            self.log(LogLevel::Error, "editor", lost.error, Some(lost.path), None);
        }
        Ok(())
    }

    /// Back to the scene as it was. Changes that were not saved are lost
    /// unless `save`.
    pub fn close_prefab(&mut self, save: bool) -> Result<()> {
        self.turn_to(false);
        if save && self.prefab_state().is_some_and(|open| open.dirty) {
            self.save_prefab()?;
        }
        self.end_edit_group();
        if let Some(mut mode) = self.prefab_mode.take() {
            self.audio.stop_preview();
            mode.other.swap(self);
        }
        Ok(())
    }

    /// Open or close a prefab as a click does. Unsaved changes of one that is
    /// open are a question for the window: then this is true.
    pub fn request_prefab(&mut self, request: PrefabRequest) -> Result<bool> {
        self.prefab_request = None;
        if self.open_request.is_some() {
            if let PrefabRequest::Open(path) = request {
                self.prefab_next = Some(path);
                return Ok(true);
            }
        }
        let dirty = self.prefab_state().is_some_and(|open| open.dirty);
        let same = matches!((&request, self.prefab_state()), (PrefabRequest::Open(path), Some(open)) if *path == open.path);
        if dirty && !same {
            self.prefab_request = Some(request);
            return Ok(true);
        }
        self.do_prefab(request)?;
        Ok(false)
    }

    /// The scene that was asked for is there, or stays closed: open the prefab
    /// that waited for it.
    pub(crate) fn open_waiting_prefab(&mut self) -> Result<()> {
        match self.prefab_next.take() {
            Some(path) => self.open_prefab(&path),
            None => Ok(()),
        }
    }

    pub fn prefab_request(&self) -> Option<&PrefabRequest> {
        self.prefab_request.as_ref()
    }

    /// The answer to the question of [`ProjectSession::request_prefab`]:
    /// save, do not, or (None) stay.
    pub fn answer_prefab(&mut self, save: Option<bool>) -> Result<()> {
        let (Some(request), Some(save)) = (self.prefab_request.take(), save) else {
            return Ok(());
        };
        self.close_prefab(save)?;
        self.do_prefab(request)
    }

    fn do_prefab(&mut self, request: PrefabRequest) -> Result<()> {
        match request {
            PrefabRequest::Open(path) => self.open_prefab(&path),
            PrefabRequest::Close => self.close_prefab(false),
        }
    }

    /// A file or folder of the project went elsewhere.
    pub(super) fn prefab_moved(&mut self, from: &Path, to: &Path) {
        if let Some(mode) = &mut self.prefab_mode {
            if let Ok(rest) = Path::new(&mode.path).strip_prefix(from) {
                let path = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
                mode.path = path.to_string_lossy().replace('\\', "/");
            }
        }
    }

    /// Whether every change goes to the file at once.
    pub fn set_prefab_auto_save(&mut self, on: bool) -> Result<()> {
        self.prefab_auto_save = on;
        let mode = self.prefab_mode.as_mut();
        mode.ok_or_else(|| Error("no prefab is open".into()))?
            .auto_save = on;
        Ok(())
    }

    /// Write the open prefab; the instances in the scene follow.
    pub fn save_prefab(&mut self) -> Result<()> {
        self.turn_to(false);
        let mode = self.prefab_mode.as_ref();
        let mode = mode.ok_or_else(|| Error("no prefab is open".into()))?;
        let (path, root) = (mode.path.clone(), mode.root);
        // Its folder may be gone, a changed file is not written over.
        let now = self.stamp_of(&path);
        if now.is_some() && now != mode.stamp && self.differs_outside(&path) {
            self.prefab_mode.as_mut().expect("open").changed_outside = true;
            return Err(Error(format!(
                "{path} was changed by another program: choose what to keep"
            )));
        }
        self.save_clips()?;
        self.save_controllers()?;
        let mut prefab = self.project.export_prefab(root)?;
        let before = self.prefab_mode.as_ref().expect("open").base.clone();
        prefab.high_key = before.high_key.max(self.project.high_id);
        prefab.save(&self.root, &path)?;
        let stamp = self.stamp_of(&path);
        let mode = self.prefab_mode.as_mut().expect("open");
        (mode.base, mode.stamp, mode.changed_outside) = (prefab.clone(), stamp, false);
        self.saved_revision = self.revision;
        self.files_changed();
        self.prefab_changed(&path, before, prefab);
        Ok(())
    }

    /// Whether the file holds something else than what was read.
    fn differs_outside(&self, path: &str) -> bool {
        let base = self.prefab_mode.as_ref().map(|mode| mode.base.stamp());
        Prefab::load(&self.root, path).map(|now| Some(now.stamp()) != base) != Ok(false)
    }

    /// The instances in the scene follow a prefab that changed.
    pub(crate) fn prefab_changed(&mut self, path: &str, before: Prefab, now: Prefab) {
        if before == now {
            return;
        }
        let (before, now) = (std::sync::Arc::new(before), std::sync::Arc::new(now));
        self.with_scene(|session| {
            let users = session.project.prefabs.values();
            if session.play.is_some() {
                session.log(
                    LogLevel::Warning,
                    "play",
                    format!("{path}: правки префаба подействуют в игре после её перезапуска"),
                    Some(path.to_owned()),
                    None,
                );
            } else if !users.into_iter().any(|own| own == path) && session.history.is_empty() {
                return;
            }
            session.follow(Follow::Prefab {
                path: path.to_owned(),
                before,
                now,
            });
        });
    }

    /// Take something into the scene that is no edit of its own.
    fn follow(&mut self, change: Follow) {
        let running = self.play.is_some();
        match followed(&self.project, &change, &self.root) {
            Ok(Some(project)) => {
                let clean = self.revision == self.saved_revision;
                self.project = project;
                self.revision += 1;
                self.content_revision += 1;
                if clean {
                    self.saved_revision = self.revision;
                }
                if let (true, Some((_, revision))) = (running, &mut self.play) {
                    // It stays when the game ends.
                    if self.revision == *revision + 1 {
                        *revision = self.revision;
                    }
                }
            }
            Ok(None) => {}
            Err(error) => self.log(
                LogLevel::Error,
                "editor",
                format!("Экземпляры префаба не обновлены: {error}"),
                None,
                None,
            ),
        }
        self.followed.push(change);
    }

    /// A state of the document from before, with what came since.
    pub(super) fn caught_up(&self, project: Project, since: usize) -> Project {
        let changes = self.followed.iter().skip(since);
        changes.fold(project, |project, change| {
            match followed(&project, change, &self.root) {
                Ok(Some(next)) => next,
                _ => project,
            }
        })
    }

    /// While a prefab is open, material files it changed are new for the
    /// scene as well.
    pub(super) fn share_materials(&mut self) {
        if !self.in_prefab() {
            return;
        }
        let Some(mode) = &self.prefab_mode else {
            return;
        };
        let theirs = &mode.other.project.surfaces.materials;
        let mine = self.project.surfaces.materials.iter();
        let changed: Vec<Follow> = mine
            .filter(|(path, now)| {
                is_material_file(path) && theirs.get(*path).is_some_and(|own| own != *now)
            })
            .map(|(path, now)| Follow::Material {
                path: path.clone(),
                now: Box::new(now.clone()),
            })
            .collect();
        if !changed.is_empty() {
            self.with_scene(|session| changed.into_iter().for_each(|own| session.follow(own)));
        }
    }

    /// What the file of the open prefab needs from time to time: changes
    /// saved at once, and a look whether somebody else wrote it.
    pub fn tend_prefab(&mut self) {
        let grouping = self.history.grouping;
        let Some(mode) = &mut self.prefab_mode else {
            return;
        };
        if mode.in_scene {
            return;
        }
        let dirty = self.revision != self.saved_revision;
        if mode.auto_save && dirty && !grouping && !mode.changed_outside {
            if let Err(error) = self.save_prefab() {
                // Once: the next try waits until somebody asks for it.
                let _ = self.set_prefab_auto_save(false);
                let text = format!("Префаб не сохранён: {error}");
                self.log(LogLevel::Error, "editor", text, None, None);
            }
            return;
        }
        if mode.looked.elapsed() < Duration::from_millis(500) {
            return;
        }
        mode.looked = Instant::now();
        let path = mode.path.clone();
        let (known, told) = (mode.stamp, mode.changed_outside);
        let now = self.stamp_of(&path);
        if told || now.is_none() || now == known {
            return;
        }
        let differs = self.differs_outside(&path);
        let mode = self.prefab_mode.as_mut().expect("open");
        if differs {
            mode.changed_outside = true;
        } else {
            mode.stamp = now;
        }
    }

    /// The file was changed by somebody else: go on with what is open here,
    /// or with what is there.
    pub fn settle_prefab_file(&mut self, keep: Keep) -> Result<()> {
        self.turn_to(false);
        let mode = self.prefab_mode.as_ref();
        let mode = mode.ok_or_else(|| Error("no prefab is open".into()))?;
        let path = mode.path.clone();
        let stamp = self.stamp_of(&path);
        if keep == Keep::File {
            let file = Prefab::load(&self.root, &path)?;
            let (project, root) = unfolded(&self.root, &file)?;
            let (project, _) = project.refresh_material_files(&self.root);
            let mode = self.prefab_mode.as_mut().expect("open");
            mode.root = root;
            let before = std::mem::replace(&mut mode.base, file.clone());
            self.publish(project, true)?;
            // Other objects than before may have these numbers.
            self.history = History::default();
            self.saved_revision = self.revision;
            self.select(Some(root))?;
            self.prefab_changed(&path, before, file);
        } else {
            // Not what the file has: there is something to save.
            self.saved_revision = self.revision.wrapping_sub(1);
        }
        let mode = self.prefab_mode.as_mut().expect("open");
        (mode.stamp, mode.changed_outside) = (stamp, false);
        Ok(())
    }

    /// Everything in an open prefab is under its root, which stays.
    pub(super) fn keep_prefab_whole(&self, candidate: &mut Project) -> Result<()> {
        let Some(mode) = self.prefab_mode.as_ref().filter(|mode| !mode.in_scene) else {
            return Ok(());
        };
        let on = candidate.scaffold.iter().next().copied();
        let root = candidate
            .scene
            .nodes
            .iter()
            .find(|node| node.id == mode.root);
        let root = root.ok_or_else(|| {
            Error("the root of a prefab stays: everything else is under it".into())
        })?;
        if root.parent != on {
            return Err(Error("the root of a prefab has no parent".into()));
        }
        let loose = |node: &&axiom_scene::Node| {
            node.id != mode.root
                && !candidate.scaffold.contains(&node.id)
                && node.parent.is_none_or(|parent| Some(parent) == on)
        };
        let loose: Vec<u32> = candidate
            .scene
            .nodes
            .iter()
            .filter(loose)
            .map(|node| node.id)
            .collect();
        if loose.is_empty() {
            return Ok(());
        }
        let mut scene = axiom_scene::Scene::new(candidate.scene.clone())?;
        for id in loose {
            scene.reparent_preserving_world(id, Some(mode.root))?;
        }
        candidate.scene = scene.document().clone();
        Ok(())
    }
}

/// The scene with a change that came from outside; None when it has no part
/// in it.
fn followed(project: &Project, change: &Follow, root: &Path) -> Result<Option<Project>> {
    match change {
        Follow::Prefab { path, before, now } => {
            if !project.prefabs.values().any(|own| own == path) {
                return Ok(None);
            }
            let mut next = project.stage_update_instances(path, before, now)?;
            crate::authoring::prefabs::adopt_mesh_settings(&mut next, project, root);
            Ok(Some(next))
        }
        Follow::Material { path, now } => {
            let own = project.surfaces.materials.get(path);
            if own.is_none_or(|own| *own == **now) {
                return Ok(None);
            }
            let mut next = project.clone();
            next.surfaces
                .materials
                .insert(path.clone(), (**now).clone());
            Ok(Some(next))
        }
    }
}
