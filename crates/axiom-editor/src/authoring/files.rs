//! Resource operations of the Project browser. Every path is relative to the
//! canonical asset root; symlinks and aliases are refused, nothing is
//! overwritten, and renames or moves rewrite the open project's references
//! (scripts, meshes, textures, shaders) so it stays valid. Deletion is
//! two-step: the UI confirms a [`FileDeletion`] prepared here.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_project::Project;
use std::path::{Component, Path, PathBuf};

pub(crate) const MAX_COPY_ENTRIES: usize = 2000;
pub(crate) const MAX_COPY_DEPTH: usize = 16;
const MAX_NAME: usize = 128;

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

/// Resource kind shown by browsers and used for icons.
pub fn kind(path: &str, dir: bool) -> &'static str {
    if dir {
        return "folder";
    }
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ascene") || lower.ends_with(".axiom.json") {
        return "scene";
    }
    if lower.ends_with(".aprefab") {
        return "prefab";
    }
    if lower.ends_with(".amat") {
        return "material";
    }
    match lower.rsplit_once('.').map_or("", |(_, ext)| ext) {
        "rhai" => "script",
        "wgsl" | "glsl" | "hlsl" => "shader",
        "png" | "jpg" | "jpeg" | "bmp" | "tga" | "webp" | "gif" | "ppm" | "pnm" | "dds" | "hdr" => {
            "image"
        }
        "obj" | "gltf" | "glb" | "fbx" | "dae" | "blend" => "model",
        "aanim" => "animation",
        "aavatar" => "avatar",
        "acontroller" => "controller",
        "askin" | "ashapes" | "adata" => "data",
        "wav" | "ogg" | "mp3" | "flac" => "audio",
        "json" | "toml" | "yaml" | "yml" | "ron" => "data",
        "txt" | "md" => "text",
        _ => "file",
    }
}

/// [`kind`] of a file of the project: meshes the editor made are data, not
/// models to place.
pub(crate) fn kind_in(root: &Path, path: &str, dir: bool) -> &'static str {
    match kind(path, dir) {
        "model" if super::models::is_part(root, path) => "data",
        kind => kind,
    }
}

/// Resolve a relative resource path to a real, alias-free path under `root`
/// (`root` must be canonical). The empty path is the root itself.
pub(crate) fn resolve(root: &Path, relative: &str, allow_root: bool) -> Result<PathBuf> {
    let relative = Path::new(relative);
    if relative.as_os_str().is_empty() {
        return if allow_root {
            Ok(root.to_path_buf())
        } else {
            Err(Error("expected a resource path".into()))
        };
    }
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Error("expected a relative resource path".into()));
    }
    let joined = root.join(relative);
    let meta = std::fs::symlink_metadata(&joined).map_err(io)?;
    if meta.file_type().is_symlink() {
        return Err(Error("links are not project resources".into()));
    }
    let canonical = joined.canonicalize().map_err(io)?;
    if canonical != joined || !canonical.starts_with(root) {
        return Err(Error(
            "resource is outside the asset root or an alias".into(),
        ));
    }
    Ok(canonical)
}

pub(crate) fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// A portable file or folder name.
pub(crate) fn valid_name(name: &str) -> Result<&str> {
    let name = name.trim();
    let invalid = name.is_empty()
        || name.len() > MAX_NAME
        || name.starts_with('.')
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c));
    if invalid {
        return Err(Error(
            "invalid name: use letters, digits, spaces, - _ ( ) and no leading or trailing dot"
                .into(),
        ));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err(Error("reserved file name".into()));
    }
    Ok(name)
}

/// Split "name.ext" (and "name.axiom.json") for numbering copies.
pub(crate) fn split_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".axiom.json") && name.len() > ".axiom.json".len() {
        return name.split_at(name.len() - ".axiom.json".len());
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// `name`, or `name 1`, `name 2`… that does not exist in `dir` yet.
pub(crate) fn unique_name(dir: &Path, name: &str) -> Result<String> {
    if std::fs::symlink_metadata(dir.join(name)).is_err() {
        return Ok(name.to_owned());
    }
    let (stem, extension) = split_extension(name);
    for number in 1..1000 {
        let candidate = format!("{stem} {number}{extension}");
        if std::fs::symlink_metadata(dir.join(&candidate)).is_err() {
            return Ok(candidate);
        }
    }
    Err(Error("too many files with this name".into()))
}

fn target_name(dir: &Path, name: &str, unique: bool) -> Result<String> {
    let name = valid_name(name)?;
    if unique {
        return unique_name(dir, name);
    }
    if std::fs::symlink_metadata(dir.join(name)).is_ok() {
        return Err(Error(format!("«{name}» already exists")));
    }
    Ok(name.to_owned())
}

pub(crate) fn folder(session: &ProjectSession, parent: &str) -> Result<PathBuf> {
    let path = resolve(session.root(), parent, true)?;
    if !path.is_dir() {
        return Err(Error("not a folder".into()));
    }
    Ok(path)
}

/// Create a folder; returns its relative path.
pub fn create_folder(
    session: &ProjectSession,
    parent: &str,
    name: &str,
    unique: bool,
) -> Result<String> {
    let dir = folder(session, parent)?;
    let name = target_name(&dir, name, unique)?;
    std::fs::create_dir(dir.join(&name)).map_err(io)?;
    session.files_changed();
    Ok(join(parent, &name))
}

/// Create a file from a template: `script` (a Rhai behaviour, `.rhai`),
/// `scene` (an empty scene, `.ascene`) or `text` (empty).
pub fn create_file(
    session: &ProjectSession,
    parent: &str,
    name: &str,
    template: &str,
    unique: bool,
) -> Result<String> {
    let dir = folder(session, parent)?;
    let with = |extension: &str| {
        let name = name.trim();
        if name.to_ascii_lowercase().ends_with(extension) {
            name.to_owned()
        } else {
            format!("{name}{extension}")
        }
    };
    let material = serde_json::to_vec_pretty(&axiom_assets::surfaces::MaterialFile::new(
        axiom_assets::surfaces::SurfaceMaterial::default(),
    ))
    .map_err(|error| Error(error.to_string()))?;
    let (name, contents) = match template {
        "script" => (with(".rhai"), Some(super::scripts::TEMPLATE.as_bytes())),
        "material" => (with(".amat"), Some(&material[..])),
        "scene" => (with(".ascene"), None),
        "text" => (name.trim().to_owned(), Some(&b""[..])),
        other => return Err(Error(format!("unknown template {other}"))),
    };
    let name = target_name(&dir, &name, unique)?;
    let path = dir.join(&name);
    match contents {
        Some(bytes) => {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(io)?;
            file.write_all(bytes).map_err(io)?;
        }
        None => {
            let project = Project::new_scene(session.root())?;
            project.save_new(&path, &Default::default())?;
        }
    }
    session.files_changed();
    Ok(join(parent, &name))
}

/// `path` moved to `to`: the new location of a reference, if affected.
fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    if path == from {
        return Some(to.to_owned());
    }
    path.strip_prefix(from)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(|rest| format!("{to}/{rest}"))
}

/// The project with references to `from` (or inside it) pointing at `to`,
/// or None when nothing refers to it.
fn remap(project: &Project, from: &str, to: &str) -> Option<Project> {
    if references(project, from).is_empty() {
        return None;
    }
    let mut candidate = project.clone();
    let update = |value: &mut String| {
        if let Some(new) = moved(value, from, to) {
            *value = new;
        }
    };
    candidate
        .scripts
        .values_mut()
        .flatten()
        .for_each(|component| update(&mut component.path));
    candidate.prefabs.values_mut().for_each(update);
    for source in candidate.audio.components.values_mut() {
        if let Some(clip) = &mut source.clip {
            update(clip);
        }
    }
    for node in &mut candidate.scene.nodes {
        if let Some(asset) = &mut node.asset {
            update(asset);
        }
    }
    candidate.visual.materials = std::mem::take(&mut candidate.visual.materials)
        .into_iter()
        .map(|(path, settings)| (moved(&path, from, to).unwrap_or(path), settings))
        .collect();
    // Material files: library keys and assignments are asset paths.
    let files: Vec<String> = candidate.material_files().map(str::to_owned).collect();
    for path in files {
        if let Some(new) = moved(&path, from, to) {
            candidate.remap_material_file(&path, &new);
        }
    }
    for material in candidate.surfaces.materials.values_mut() {
        for value in [
            &mut material.custom_shader,
            &mut material.albedo,
            &mut material.normal,
            &mut material.metallic_map,
            &mut material.roughness_map,
            &mut material.emissive_map,
            &mut material.occlusion_map,
        ]
        .into_iter()
        .flatten()
        {
            update(value);
        }
    }
    Some(candidate)
}

/// Human-readable uses of `path` (or files inside it) by the open project.
pub fn references(project: &Project, path: &str) -> Vec<String> {
    let hits = |value: &str| moved(value, path, "").is_some();
    let name = |id: u32| {
        project
            .scene
            .nodes
            .iter()
            .find(|node| node.id == id)
            .map_or_else(|| id.to_string(), |node| node.name.clone())
    };
    let mut uses = Vec::new();
    for (id, script) in project.script_paths() {
        if hits(script) {
            uses.push(format!("скрипт объекта «{}»", name(id)));
        }
    }
    for (&id, path) in &project.prefabs {
        if hits(path) {
            uses.push(format!("префаб объекта «{}»", name(id)));
        }
    }
    for (&id, source) in &project.audio.components {
        if source.clip.as_deref().is_some_and(hits) {
            uses.push(format!("звук объекта «{}»", name(id)));
        }
    }
    for node in &project.scene.nodes {
        if node.asset.as_deref().is_some_and(hits) {
            uses.push(format!("меш объекта «{}»", node.name));
        }
    }
    for path in project.visual.materials.keys() {
        let used_by_node = project
            .scene
            .nodes
            .iter()
            .any(|node| node.asset.as_ref() == Some(path));
        if hits(path) && !used_by_node {
            uses.push(format!("настройки меша «{path}»"));
        }
    }
    for (&id, material) in &project.surfaces.assignments {
        if axiom_assets::surfaces::is_material_file(material) && hits(material) {
            uses.push(format!("материал объекта «{}»", name(id)));
        }
    }
    for (material_name, material) in &project.surfaces.materials {
        let used = [
            &material.custom_shader,
            &material.albedo,
            &material.normal,
            &material.metallic_map,
            &material.roughness_map,
            &material.emissive_map,
            &material.occlusion_map,
        ]
        .into_iter()
        .flatten()
        .any(|value| hits(value));
        if used {
            uses.push(format!("материал «{material_name}»"));
        }
    }
    uses
}

fn relocate(
    session: &mut ProjectSession,
    from: &str,
    to_parent: &str,
    name: &str,
) -> Result<String> {
    let root = session.root().to_path_buf();
    let source = resolve(&root, from, false)?;
    let dir = folder(session, to_parent)?;
    let name = valid_name(name)?;
    let target = dir.join(name);
    let to = join(to_parent, name);
    if to == from {
        return Ok(to);
    }
    if source.is_dir() && target.starts_with(&source) {
        return Err(Error("a folder cannot be moved into itself".into()));
    }
    // A case-only rename refers to the same file on case-insensitive disks.
    let same_file = target
        .canonicalize()
        .is_ok_and(|existing| existing == source);
    if std::fs::symlink_metadata(&target).is_ok() && !same_file {
        return Err(Error(format!("«{name}» already exists there")));
    }
    let candidate = remap(session.project(), from, &to);
    let prefab = session.in_prefab();
    let scene = prefab.then(|| session.with_scene(|scene| remap(scene.project(), from, &to)));
    std::fs::rename(&source, &target).map_err(io)?;
    // The import settings of a model stay beside it.
    let settings = |path: &str| root.join(super::models::settings_path(path));
    if target.is_file() && settings(from).is_file() && !settings(&to).exists() {
        std::fs::rename(settings(from), settings(&to)).map_err(io)?;
    }
    if let Some(candidate) = &candidate {
        if let Err(error) = session.check(candidate) {
            let _ = std::fs::rename(&target, &source);
            session.files_changed();
            return Err(Error(format!(
                "the scene would break after this change: {error}"
            )));
        }
    }
    if let Some(scene) = scene {
        // The scene that is put aside while a prefab is open.
        session.with_scene(|session| session.relocated(scene, Path::new(from), Path::new(&to)))?;
    }
    session.relocated(candidate, Path::new(from), Path::new(&to))?;
    Ok(to)
}

/// Rename a file or folder in place; returns the new relative path.
pub fn rename(session: &mut ProjectSession, path: &str, name: &str) -> Result<String> {
    let parent = parent_of(path).to_owned();
    relocate(session, path, &parent, name)
}

/// Move a file or folder into `folder` ("" is the root).
pub fn move_to(session: &mut ProjectSession, path: &str, folder: &str) -> Result<String> {
    let name = name_of(path).to_owned();
    relocate(session, path, folder, &name)
}

pub(crate) fn copy_dir(from: &Path, to: &Path, depth: usize, count: &mut usize) -> Result<()> {
    if depth > MAX_COPY_DEPTH {
        return Err(Error(format!(
            "{}: folders within folders go deeper than {MAX_COPY_DEPTH}; copy an inner one by itself",
            from.display()
        )));
    }
    std::fs::create_dir(to).map_err(io)?;
    for entry in std::fs::read_dir(from).map_err(io)? {
        let entry = entry.map_err(io)?;
        *count += 1;
        if *count > MAX_COPY_ENTRIES {
            return Err(Error(format!(
                "at most {MAX_COPY_ENTRIES} files are copied at once, there are more; copy them in parts"
            )));
        }
        let kind = entry.file_type().map_err(io)?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &target, depth + 1, count)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target).map_err(io)?;
        }
    }
    Ok(())
}

/// Copy a file or folder next to itself ("name 1"); returns the copy.
pub fn duplicate(session: &ProjectSession, path: &str) -> Result<String> {
    let source = resolve(session.root(), path, false)?;
    let parent = parent_of(path);
    let dir = folder(session, parent)?;
    let name = unique_name(&dir, name_of(path))?;
    let target = dir.join(&name);
    if source.is_dir() {
        if let Err(error) = copy_dir(&source, &target, 0, &mut 0) {
            let _ = std::fs::remove_dir_all(&target);
            return Err(error);
        }
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(io)?;
        std::fs::copy(&source, &target).map_err(io)?;
    }
    session.files_changed();
    Ok(join(parent, &name))
}

/// A deletion checked against the open project, waiting for confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDeletion {
    pub path: String,
    pub directory: bool,
    /// Files inside a folder (bounded count).
    pub files: usize,
}

fn count_files(dir: &Path, depth: usize, count: &mut usize) {
    if depth > MAX_COPY_DEPTH || *count > MAX_COPY_ENTRIES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => count_files(&entry.path(), depth + 1, count),
            Ok(kind) if kind.is_file() => *count += 1,
            _ => {}
        }
    }
}

/// Check that a resource can be deleted: it is not used by the open scene
/// and is not the open scene itself.
pub fn prepare_delete(session: &ProjectSession, path: &str) -> Result<FileDeletion> {
    let target = resolve(session.root(), path, false)?;
    if session.path().is_some_and(|open| open.starts_with(&target)) {
        return Err(Error("this scene is open; open another scene first".into()));
    }
    if let Some(open) = session.prefab_state() {
        if moved(&open.path, path, "").is_some() {
            return Err(Error("this prefab is open; close it first".into()));
        }
    }
    let mut uses = references(session.project(), path);
    uses.extend(
        session
            .aside()
            .iter()
            .flat_map(|scene| references(scene, path)),
    );
    if !uses.is_empty() {
        return Err(Error(format!(
            "used by the open scene: {}; remove those references first",
            uses.join(", ")
        )));
    }
    let directory = target.is_dir();
    let mut files = 0;
    if directory {
        count_files(&target, 0, &mut files);
    }
    Ok(FileDeletion {
        path: path.to_owned(),
        directory,
        files,
    })
}

/// Delete a confirmed resource after checking it again.
pub fn commit_delete(session: &mut ProjectSession, deletion: &FileDeletion) -> Result<()> {
    let current = prepare_delete(session, &deletion.path)?;
    if current.directory != deletion.directory {
        return Err(Error("the resource changed; delete it again".into()));
    }
    let target = resolve(session.root(), &deletion.path, false)?;
    if deletion.directory {
        std::fs::remove_dir_all(&target).map_err(io)?;
    } else {
        std::fs::remove_file(&target).map_err(io)?;
        let settings = super::models::settings_path(&deletion.path);
        let _ = std::fs::remove_file(session.root().join(settings));
    }
    session.file_removed(Path::new(&deletion.path));
    Ok(())
}

fn launch(program: &str, args: &[&std::ffi::OsStr]) -> Result<()> {
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(io)
}

/// Open a folder the editor made (a build) in the OS file manager.
pub(crate) fn show_folder(folder: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    let program = "explorer.exe";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    launch(program, &[folder.as_os_str()])
}

/// Show a resource in the OS file manager (the folder itself, or the file
/// selected in its folder where the platform supports it).
pub fn reveal(session: &ProjectSession, path: &str) -> Result<()> {
    let target = resolve(session.root(), path, true)?;
    let directory = target.is_dir();
    #[cfg(target_os = "windows")]
    {
        if directory {
            launch("explorer.exe", &[target.as_os_str()])
        } else {
            let mut select = std::ffi::OsString::from("/select,");
            select.push(target.as_os_str());
            launch("explorer.exe", &[select.as_os_str()])
        }
    }
    #[cfg(target_os = "macos")]
    {
        if directory {
            launch("open", &[target.as_os_str()])
        } else {
            launch("open", &["-R".as_ref(), target.as_os_str()])
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let folder = if directory {
            target
        } else {
            target.parent().map(Path::to_path_buf).unwrap_or(target)
        };
        launch("xdg-open", &[folder.as_os_str()])
    }
}

/// File kinds the OS may open with its default application. Never
/// executables or scripts the OS would run.
const EXTERNAL: [&str; 7] = [
    "script", "shader", "image", "model", "audio", "data", "text",
];

/// Open a resource with the OS default application.
pub fn open_external(session: &ProjectSession, path: &str) -> Result<()> {
    let target = resolve(session.root(), path, false)?;
    if !target.is_file() || !EXTERNAL.contains(&kind(path, false)) {
        return Err(Error(
            "this file type is not opened outside the editor".into(),
        ));
    }
    #[cfg(target_os = "windows")]
    let program = "explorer.exe";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    launch(program, &[target.as_os_str()])
}

/// Relative path of `path` (absolute) when it lies under the asset root.
pub(crate) fn under_root(session: &ProjectSession, path: &Path) -> Option<String> {
    path.starts_with(session.root())
        .then(|| relative(session.root(), path))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root(PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn root(name: &str) -> (Root, ProjectSession) {
        let path = std::env::temp_dir().join(format!(
            "axiom-files-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("Scripts")).unwrap();
        let session = ProjectSession::new(&path).unwrap();
        (Root(path), session)
    }

    #[test]
    fn kinds_and_names() {
        assert_eq!(kind("a/b.ascene", false), "scene");
        assert_eq!(kind("level.axiom.json", false), "scene");
        assert_eq!(kind("x.JSON", false), "data");
        assert_eq!(kind("t.png", false), "image");
        assert_eq!(kind("Scripts", true), "folder");
        assert_eq!(kind("tool.exe", false), "file");
        for bad in [
            "", " ", ".hidden", "a/b", "x:y", "trail.", "CON", "com1.txt",
        ] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(valid_name(" New Folder ").unwrap(), "New Folder");
        assert_eq!(split_extension("a.axiom.json"), ("a", ".axiom.json"));
        assert_eq!(split_extension("Folder"), ("Folder", ""));
        assert_eq!(
            moved("Scripts/a.rhai", "Scripts", "Code").as_deref(),
            Some("Code/a.rhai")
        );
        assert_eq!(moved("Scripts2/a.rhai", "Scripts", "Code"), None);
    }

    #[test]
    fn create_rename_move_duplicate_and_delete_stay_in_root() {
        let (_root, mut session) = root("ops");
        let folder = create_folder(&session, "", "New Folder", true).unwrap();
        assert_eq!(folder, "New Folder");
        assert_eq!(
            create_folder(&session, "", "New Folder", true).unwrap(),
            "New Folder 1"
        );
        assert!(create_folder(&session, "", "New Folder", false).is_err());
        assert!(create_folder(&session, "..", "x", true).is_err());
        let script = create_file(&session, "Scripts", "Mover", "script", true).unwrap();
        assert_eq!(script, "Scripts/Mover.rhai");
        let scene = create_file(&session, "", "Level", "scene", true).unwrap();
        assert!(Project::load(&session.root().join(&scene)).is_ok());
        assert_eq!(rename(&mut session, "New Folder", "Art").unwrap(), "Art");
        assert_eq!(
            move_to(&mut session, &scene, "Art").unwrap(),
            "Art/Level.ascene"
        );
        assert!(move_to(&mut session, "Art", "Art").is_err());
        assert!(rename(&mut session, "Art", "../x").is_err());
        assert!(rename(&mut session, "Art", "New Folder 1").is_err());
        assert_eq!(duplicate(&session, "Art").unwrap(), "Art 1");
        assert!(session.root().join("Art 1/Level.ascene").is_file());
        assert_eq!(
            duplicate(&session, &script).unwrap(),
            "Scripts/Mover 1.rhai"
        );
        let deletion = prepare_delete(&session, "Art 1").unwrap();
        assert!(deletion.directory && deletion.files == 1);
        session
            .select_file(Path::new("Art 1/Level.ascene"))
            .unwrap();
        commit_delete(&mut session, &deletion).unwrap();
        assert!(!session.root().join("Art 1").exists());
        assert!(session.selected_file().is_none());
        assert!(prepare_delete(&session, "").is_err());
    }

    #[test]
    fn renames_rewrite_scene_references_and_used_files_are_kept() {
        let (_root, mut session) = root("refs");
        let id = session.add_cube().unwrap();
        crate::authoring::scripts::create(&mut session, id, "Spin").unwrap();
        assert_eq!(
            session
                .project()
                .scripts_of(id)
                .first()
                .map(|script| script.path.as_str()),
            Some("Scripts/Spin.rhai")
        );
        let uses = references(session.project(), "Scripts");
        assert_eq!(uses.len(), 1);
        assert!(prepare_delete(&session, "Scripts/Spin.rhai").is_err());
        let revision = session.revision();
        assert_eq!(
            rename(&mut session, "Scripts/Spin.rhai", "Turn.rhai").unwrap(),
            "Scripts/Turn.rhai"
        );
        assert_eq!(
            session
                .project()
                .scripts_of(id)
                .first()
                .map(|script| script.path.as_str()),
            Some("Scripts/Turn.rhai")
        );
        assert!(session.revision() > revision);
        assert!(session.is_dirty());
        create_folder(&session, "", "Other", false).unwrap();
        assert_eq!(
            move_to(&mut session, "Scripts", "Other").unwrap(),
            "Other/Scripts"
        );
        assert_eq!(
            session
                .project()
                .scripts_of(id)
                .first()
                .map(|script| script.path.as_str()),
            Some("Other/Scripts/Turn.rhai")
        );
        // A script must keep its .rhai extension: the rename is undone.
        assert!(rename(&mut session, "Other/Scripts/Turn.rhai", "Turn.txt").is_err());
        assert!(session.root().join("Other/Scripts/Turn.rhai").is_file());
    }
}
