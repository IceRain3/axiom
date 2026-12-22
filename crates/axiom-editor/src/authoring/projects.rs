//! Projects (Unity's File → New/Open Project): a project is a folder whose
//! `assets/` subfolder is the asset root (a folder without one is its own
//! root). New projects get the usual folders, default Project Settings and
//! a `Scenes/Main.ascene`; "Save Project As" copies the asset root to a new
//! folder. The editor remembers recent projects and the scene last open in
//! each (`editor.json` in the user's config folder, or
//! `AXIOM_EDITOR_CONFIG`) and reopens the last one on start.
use crate::object_catalog::{AddRequest, ObjectType};
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_project::LightKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Folders a new project starts with.
pub const FOLDERS: [&str; 6] = [
    "Scenes",
    "Models",
    "Materials",
    "Scripts",
    "Audio",
    "Prefabs",
];
pub const MAIN_SCENE: &str = "Scenes/Main.ascene";
const MAX_RECENT: usize = 10;
/// Copy limits for Save Project As.
const MAX_COPY_FILES: usize = 50_000;
const MAX_COPY_BYTES: u64 = 16 * 1024 * 1024 * 1024;

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

/// The asset root of a project folder.
pub fn asset_root(folder: &Path) -> PathBuf {
    let assets = folder.join("assets");
    if assets.is_dir() {
        assets
    } else {
        folder.to_path_buf()
    }
}

/// The project folder of an asset root (`…/Game/assets` → `…/Game`).
pub fn project_folder(root: &Path) -> PathBuf {
    match (root.file_name(), root.parent()) {
        (Some(name), Some(parent)) if name == "assets" => parent.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// A display name for a project folder.
pub fn project_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string())
}

/// A folder a new project may be created in: missing or empty.
fn usable(folder: &Path) -> Result<()> {
    if folder.exists() {
        let empty = std::fs::read_dir(folder).map_err(io)?.next().is_none();
        if !empty {
            return Err(Error(format!(
                "папка {} не пуста; выберите новую или пустую папку",
                folder.display()
            )));
        }
    }
    Ok(())
}

/// Create a project in `folder` (missing or empty). Returns the asset root;
/// the caller opens `MAIN_SCENE` and fills it with the default objects.
pub fn create(folder: &Path) -> Result<PathBuf> {
    usable(folder)?;
    let root = folder.join("assets");
    for name in FOLDERS {
        std::fs::create_dir_all(root.join(name)).map_err(io)?;
    }
    let mut settings = axiom_project::ProjectSettings::default();
    let name: String = project_name(folder)
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(64)
        .collect();
    if !name.trim().is_empty() {
        settings.product_name = name.trim().to_owned();
    }
    settings.save(&root)?;
    let empty = axiom_scene::Scene::new(axiom_scene::Document::default())?;
    let project = axiom_project::Project::from_scene(&root, &empty, None, None)?;
    project.save_new(&root.join(MAIN_SCENE), &Default::default())?;
    Ok(root)
}

/// Copy the asset root `from` into `folder/assets` (missing or empty
/// folder). Symbolic links are skipped. Returns the new asset root.
pub fn copy(from: &Path, folder: &Path) -> Result<PathBuf> {
    usable(folder)?;
    let from = from.canonicalize().map_err(io)?;
    let target = folder.join("assets");
    std::fs::create_dir_all(&target).map_err(io)?;
    let canonical_target = target.canonicalize().map_err(io)?;
    if canonical_target.starts_with(&from) {
        return Err(Error("нельзя сохранить проект внутрь него самого".into()));
    }
    let (mut files, mut bytes) = (0usize, 0u64);
    let mut stack = vec![(from.clone(), target.clone())];
    while let Some((source, destination)) = stack.pop() {
        for entry in std::fs::read_dir(&source).map_err(io)? {
            let entry = entry.map_err(io)?;
            let kind = entry.file_type().map_err(io)?;
            let to = destination.join(entry.file_name());
            if kind.is_dir() {
                std::fs::create_dir_all(&to).map_err(io)?;
                stack.push((entry.path(), to));
            } else if kind.is_file() {
                files += 1;
                bytes += entry.metadata().map_err(io)?.len();
                if files > MAX_COPY_FILES || bytes > MAX_COPY_BYTES {
                    return Err(Error("проект слишком большой для копирования".into()));
                }
                std::fs::copy(entry.path(), &to).map_err(io)?;
            }
        }
    }
    Ok(target)
}

/// A scene to open in a project: the remembered one if it still exists,
/// else `Scenes/Main.ascene`, else the first scene file found.
pub fn find_scene(root: &Path, remembered: Option<&str>) -> Option<PathBuf> {
    let candidates = remembered.into_iter().chain([MAIN_SCENE]);
    for relative in candidates {
        let path = root.join(relative);
        if path.is_file() && path.starts_with(root) {
            return Some(path);
        }
    }
    let mut stack = vec![(root.to_path_buf(), 0)];
    let mut found: Vec<PathBuf> = Vec::new();
    let mut visited = 0;
    while let Some((folder, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 20_000 {
                break;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < 6 {
                stack.push((path, depth + 1));
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ascene"))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found.into_iter().next()
}

/// File → New Project: create the project in `folder` and open its main
/// scene with a camera and a directional light, saved.
pub fn new_project(session: &mut ProjectSession, folder: &Path) -> Result<()> {
    let root = create(folder)?;
    session.open(&root.join(MAIN_SCENE), &root)?;
    for (kind, name) in [
        (ObjectType::Camera, crate::i18n::t("Main Camera")),
        (
            ObjectType::Light(LightKind::Directional),
            crate::i18n::t("Directional Light"),
        ),
    ] {
        let request = AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let id = session.add_object(request, kind)?;
        let transform = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map(|node| node.transform)
            .unwrap_or_default();
        session.edit_node(id, name, transform)?;
    }
    session.save()?;
    // Reopened so the starting objects are not in the undo history.
    session.open(&root.join(MAIN_SCENE), &root)
}

/// File → Open Project: the remembered scene of that project, else its
/// main or first scene, else an empty unsaved scene.
pub fn open_project(
    session: &mut ProjectSession,
    folder: &Path,
    remembered: Option<&str>,
) -> Result<()> {
    let root = asset_root(folder);
    if !root.is_dir() {
        return Err(Error(format!("{} не папка", folder.display())));
    }
    match find_scene(&root, remembered) {
        Some(scene) => session.open(&scene, &root),
        None => session.open_empty(&root),
    }
}

/// File → Save Project As: copy the project's resources to `folder`, save
/// the open scene there (at the same place, or `Scenes/Main.ascene` when it
/// was never saved) and continue in the copy.
pub fn save_project_as(session: &mut ProjectSession, folder: &Path) -> Result<()> {
    let old_root = session.root().to_path_buf();
    let relative = session
        .path()
        .and_then(|path| path.strip_prefix(&old_root).ok())
        .map_or_else(|| PathBuf::from(MAIN_SCENE), Path::to_path_buf);
    let root = copy(&old_root, folder)?;
    let target = root.join(&relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    session.save_as(&target)?;
    session.open(&target, &root)
}

/// Folder of the project made on the very first start.
const FIRST_PROJECT: &str = "game";

/// What the editor opens when it starts in `folder`: the last project that
/// still exists, else `assets/` there, else a new project in `game/`.
/// Returns the asset root and the scene.
pub fn startup(folder: &Path, recent: &Recent) -> Result<(PathBuf, Option<PathBuf>)> {
    // The editor's own folder is a project only while it has `assets/`.
    let same = |other: &Path| match (other.canonicalize(), folder.canonicalize()) {
        (Ok(other), Ok(folder)) => other == folder,
        _ => false,
    };
    let last = recent.projects.iter().find(|project| {
        project.folder.is_dir()
            && (project.folder.join("assets").is_dir() || !same(&project.folder))
    });
    if let Some(project) = last {
        let root = asset_root(&project.folder);
        let scene = find_scene(&root, project.scene.as_deref());
        return Ok((root, scene));
    }
    let first = folder.join(FIRST_PROJECT);
    for known in [folder, first.as_path()] {
        let root = known.join("assets");
        if root.is_dir() {
            let scene = find_scene(&root, None);
            return Ok((root, scene));
        }
    }
    // The starting objects are named in the person's language.
    let language = crate::preferences::file()
        .map(|file| crate::preferences::Preferences::load(&file).language)
        .unwrap_or_default();
    crate::i18n::set_language(language, None);
    let mut session = ProjectSession::new(folder)?;
    new_project(&mut session, &first)?;
    let root = session.root().to_path_buf();
    let scene = find_scene(&root, None);
    Ok((root, scene))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecentProject {
    pub folder: PathBuf,
    /// Last open scene, relative to the asset root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

/// Recent projects, most recent first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    #[serde(default)]
    pub projects: Vec<RecentProject>,
}

pub(crate) fn config_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AXIOM_EDITOR_CONFIG") {
        return Some(PathBuf::from(path));
    }
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    }?;
    Some(base.join("axiom").join("editor.json"))
}

impl Recent {
    pub fn load() -> Self {
        config_path()
            .and_then(|path| std::fs::read(path).ok())
            .filter(|bytes| bytes.len() < 1024 * 1024)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> Result<()> {
        let path = config_path().ok_or_else(|| Error("no config folder".into()))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        std::fs::write(path, bytes).map_err(io)
    }

    /// Put a project (and its open scene) first and save the list.
    pub fn remember(&mut self, root: &Path, scene: Option<&Path>) -> Result<()> {
        let folder = project_folder(root);
        let scene = scene
            .and_then(|scene| scene.strip_prefix(root).ok())
            .map(|relative| relative.to_string_lossy().replace('\\', "/"));
        let entry = RecentProject { folder, scene };
        if self.projects.first() == Some(&entry) {
            return Ok(());
        }
        self.projects
            .retain(|project| project.folder != entry.folder);
        self.projects.insert(0, entry);
        self.projects.truncate(MAX_RECENT);
        self.save()
    }

    /// The scene remembered for a project folder.
    pub fn scene_of(&self, folder: &Path) -> Option<&str> {
        self.projects
            .iter()
            .find(|project| project.folder == folder)
            .and_then(|project| project.scene.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("axiom-projects-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn projects_are_created_copied_and_their_scenes_found() {
        let folder = temp("new").join("My Game");
        let root = create(&folder).unwrap();
        assert_eq!(root, folder.join("assets"));
        for name in FOLDERS {
            assert!(root.join(name).is_dir(), "{name}");
        }
        let settings = axiom_project::ProjectSettings::load(&root).unwrap();
        assert_eq!(settings.product_name, "My Game");
        assert_eq!(find_scene(&root, None), Some(root.join(MAIN_SCENE)));
        assert_eq!(asset_root(&folder), root);
        assert_eq!(project_folder(&root), folder);
        // Not over an existing project, nor into itself.
        assert!(create(&folder).is_err());
        assert!(copy(&root, &root.join("Copy")).is_err());
        std::fs::write(root.join("Scenes/Level.ascene"), b"{}").unwrap();
        let copy_folder = temp("copy");
        let copied = copy(&root, &copy_folder).unwrap();
        assert!(copied.join("Scenes/Level.ascene").is_file());
        assert!(copied.join("ProjectSettings.json").is_file());
        assert_eq!(
            find_scene(&copied, Some("Scenes/Level.ascene")),
            Some(copied.join("Scenes/Level.ascene"))
        );
        // Without the main scene, the first scene file is opened.
        std::fs::remove_file(copied.join(MAIN_SCENE)).unwrap();
        assert_eq!(
            find_scene(&copied, Some("Gone.ascene")),
            Some(copied.join("Scenes/Level.ascene"))
        );
        std::fs::remove_dir_all(folder.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(copy_folder).unwrap();
    }

    #[test]
    fn session_creates_saves_as_and_reopens_projects() {
        let base = temp("session");
        std::fs::create_dir_all(&base).unwrap();
        let mut session = ProjectSession::new(&base).unwrap();
        let game = base.join("Game");
        new_project(&mut session, &game).unwrap();
        let root = game.join("assets").canonicalize().unwrap();
        assert_eq!(session.root(), root);
        assert_eq!(session.path(), Some(root.join(MAIN_SCENE).as_path()));
        assert!(!session.is_dirty() && !session.can_undo());
        let names: Vec<_> = session
            .project()
            .scene
            .nodes
            .iter()
            .map(|node| node.name.as_str())
            .collect();
        assert_eq!(names, ["Main Camera", "Directional Light"]);
        // Save Project As continues in the copy with the current scene.
        session
            .add_object(
                AddRequest {
                    parent: None,
                    generation: session.document_generation(),
                },
                ObjectType::Empty,
            )
            .unwrap();
        let copy_folder = base.join("Game Copy");
        save_project_as(&mut session, &copy_folder).unwrap();
        let copied = copy_folder.join("assets").canonicalize().unwrap();
        assert_eq!(session.root(), copied);
        assert_eq!(session.project().scene.nodes.len(), 3);
        assert!(!session.is_dirty());
        // The original project still has its saved scene.
        open_project(&mut session, &game, None).unwrap();
        assert_eq!(session.root(), root);
        assert_eq!(session.project().scene.nodes.len(), 2);
        // A folder without scenes opens an empty unsaved scene.
        let bare = base.join("Bare");
        std::fs::create_dir_all(&bare).unwrap();
        open_project(&mut session, &bare, None).unwrap();
        assert_eq!(session.path(), None);
        assert!(session.project().scene.nodes.is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_first_start_makes_a_project_and_later_ones_open_it() {
        let engine = temp("first");
        std::fs::create_dir_all(engine.join("plugins")).unwrap();
        let mut recent = Recent::default();
        let (root, scene) = startup(&engine, &recent).unwrap();
        assert!(root.ends_with("game/assets"), "{}", root.display());
        assert_eq!(scene, Some(root.join(MAIN_SCENE)));
        assert!(root.join("Scripts").is_dir());
        // Not made again over the first one.
        std::fs::write(root.join("Scripts/Mine.rhai"), b"").unwrap();
        startup(&engine, &recent).unwrap();
        assert!(root.join("Scripts/Mine.rhai").is_file());
        // The editor's own folder without assets/ is no project, nor is a
        // deleted one; the next in the list opens.
        let other = temp("other");
        std::fs::create_dir_all(other.join("assets")).unwrap();
        for folder in [&engine, &temp("deleted"), &other] {
            recent.projects.push(RecentProject {
                folder: folder.clone(),
                scene: None,
            });
        }
        let (opened, scene) = startup(&engine, &recent).unwrap();
        assert_eq!((opened, scene), (other.join("assets"), None));
        // With assets/ in the editor's folder it is one again.
        std::fs::create_dir_all(engine.join("assets")).unwrap();
        let (opened, _) = startup(&engine, &recent).unwrap();
        assert_eq!(opened, engine.join("assets"));
        std::fs::remove_dir_all(engine).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn recent_projects_keep_the_last_scene() {
        let mut recent = Recent::default();
        let folder = temp("recent");
        let root = folder.join("assets");
        std::fs::create_dir_all(root.join("Scenes")).unwrap();
        std::fs::write(root.join("Scenes/A.ascene"), b"{}").unwrap();
        recent.projects.insert(
            0,
            RecentProject {
                folder: project_folder(&root),
                scene: Some("Scenes/A.ascene".into()),
            },
        );
        assert_eq!(
            recent.scene_of(&project_folder(&root)),
            Some("Scenes/A.ascene")
        );
        let (last_root, scene) = startup(&folder, &recent).unwrap();
        assert_eq!(last_root, root);
        assert_eq!(scene, Some(root.join("Scenes/A.ascene")));
        std::fs::remove_dir_all(folder).unwrap();
        // A deleted project is not reopened.
        let folder = temp("after");
        std::fs::create_dir_all(&folder).unwrap();
        let (opened, _) = startup(&folder, &recent).unwrap();
        assert!(opened.ends_with("game/assets"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
