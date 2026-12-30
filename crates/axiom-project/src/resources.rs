//! The files a project needs to run away from its asset folder.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::modules::{ModuleSettings, ModuleSource, MAX_MODULE_BYTES};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Component, Path};

/// `path` when it names a file inside the asset root.
fn file(root: &Path, path: &str) -> bool {
    let relative = Path::new(path);
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['\\', ':', '\0', '\n'])
        && relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        && relative.extension().is_some()
        && axiom_assets::resolve_file(root, relative).is_ok_and(|file| file.is_file())
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

/// A scene file as scripts name it: `Scenes/Level2`, with or without
/// `.ascene`.
pub fn scene_file(name: &str) -> String {
    if name.ends_with(".ascene") || name.ends_with(".axiom.json") {
        name.to_owned()
    } else {
        format!("{name}.ascene")
    }
}

/// Where compiled modules are kept between starts: only on this computer,
/// and made anew when they are gone.
pub fn cache_folder() -> Option<std::path::PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
    };
    let caches = if cfg!(windows) {
        variable("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        variable("HOME").map(|home| home.join("Library/Caches"))
    } else {
        variable("XDG_CACHE_HOME").or_else(|| Some(variable("HOME")?.join(".cache")))
    }?;
    // The cache wants a path from the root.
    let folder = caches.join("Axiom").join("modules");
    folder.is_absolute().then_some(folder)
}

/// Where a game keeps the values its scripts save: the user's data folder,
/// by the game's name. None when the system names no such folder.
pub fn saves_file(product_name: &str) -> Option<std::path::PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
    };
    let data = if cfg!(windows) {
        variable("APPDATA")
    } else if cfg!(target_os = "macos") {
        variable("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        variable("XDG_DATA_HOME").or_else(|| Some(variable("HOME")?.join(".local/share")))
    }?;
    let name: String = product_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim();
    Some(
        data.join(if name.is_empty() { "Game" } else { name })
            .join("saves.json"),
    )
}

/// The modules scripts name in quotes: `ctx.get_module("Modules/a.wasm")`.
pub(crate) fn load_modules(
    root: &Path,
    scripts: &[axiom_game::behaviors::ScriptSource],
) -> Result<Vec<ModuleSource>> {
    let mut paths = BTreeSet::new();
    for script in scripts {
        let libraries = script.libraries.iter().map(|(_, source)| source);
        for source in std::iter::once(&script.source).chain(libraries) {
            let named = source.split('"').filter(|text| text.ends_with(".wasm"));
            paths.extend(named.filter(|path| path.len() <= 256 && file(root, path)));
        }
    }
    let read = |path: &str, most: u64| -> Result<Vec<u8>> {
        let found = axiom_assets::resolve_file(root, Path::new(path))?;
        let told = |error: std::io::Error| Error(format!("{path}: {error}"));
        if std::fs::metadata(&found).map_err(told)?.len() > most {
            return Err(Error(format!("{path} is larger than {} KiB", most >> 10)));
        }
        std::fs::read(&found).map_err(told)
    };
    paths
        .into_iter()
        .map(|path| {
            let name = format!("{path}.json");
            let settings = if file(root, &name) {
                serde_json::from_slice(&read(&name, 64 * 1024)?)
                    .map_err(|error| Error(format!("{name}: {error}")))?
            } else {
                ModuleSettings::default()
            };
            Ok(ModuleSource {
                path: path.to_owned(),
                bytes: std::sync::Arc::new(read(path, MAX_MODULE_BYTES)?),
                settings,
            })
        })
        .collect()
}

impl Project {
    /// The scene a running game asks for by name (`ctx.load_scene`).
    pub fn load_named_scene(root: &Path, name: &str) -> Result<Project> {
        let path = scene_file(name);
        if !file(root, &path) {
            return Err(Error(format!("there is no scene {path} in the project")));
        }
        let project = Project::load(&axiom_assets::resolve_file(root, Path::new(&path))?)?;
        // Its prefabs may have been edited since it was saved.
        let project = project.renewed(root).follow_prefabs(root).0;
        Ok(project.with_material_files(root).unwrap_or(project))
    }

    /// The scenes this one leads to, directly or through others, by file.
    pub fn linked_scenes(
        &self,
        root: &Path,
    ) -> Result<std::collections::BTreeMap<String, Project>> {
        let mut scenes = std::collections::BTreeMap::new();
        let mut open: Vec<String> = Vec::new();
        let find = |project: &Project, open: &mut Vec<String>| -> Result<()> {
            open.extend(
                project
                    .resource_files(root)?
                    .into_iter()
                    .filter(|path| path.ends_with(".ascene")),
            );
            Ok(())
        };
        find(self, &mut open)?;
        while let Some(path) = open.pop() {
            if scenes.contains_key(&path) {
                continue;
            }
            let scene = Self::load_named_scene(root, &path)
                .map_err(|error| Error(format!("{path}: {error}")))?;
            find(&scene, &mut open)?;
            scenes.insert(path, scene);
        }
        Ok(scenes)
    }

    /// The files components and scripts name: images, videos, sounds, UI
    /// documents with their styles and images, scripts with their
    /// libraries, data assets with their scripts. Asset manifests are
    /// listed without the meshes and textures they lead to.
    pub fn resource_files(&self, root: &Path) -> Result<BTreeSet<String>> {
        self.resource_files_with(root, &BTreeSet::new())
    }

    /// The files of whole folders of the project, as builds take them in.
    /// Hidden ones are left out.
    pub fn folder_files(root: &Path, folders: &[String]) -> Result<BTreeSet<String>> {
        let mut files = BTreeSet::new();
        let mut open: Vec<String> = folders.to_vec();
        while let Some(folder) = open.pop() {
            let told = |error: std::io::Error| Error(format!("folder {folder}: {error}"));
            for entry in std::fs::read_dir(root.join(&folder)).map_err(told)? {
                let entry = entry.map_err(told)?;
                let name = entry.file_name();
                let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else {
                    continue;
                };
                let path = format!("{folder}/{name}");
                // Links are not followed: they may lead out of the project.
                let kind = entry.file_type().map_err(told)?;
                if kind.is_dir() {
                    open.push(path);
                } else if kind.is_file() {
                    files.insert(path);
                }
            }
        }
        Ok(files)
    }

    /// [`Self::resource_files`] with files nothing names, and what those
    /// lead to.
    pub fn resource_files_with(
        &self,
        root: &Path,
        more: &BTreeSet<String>,
    ) -> Result<BTreeSet<String>> {
        let mut project = serde_json::to_value(self).map_err(|error| Error(error.to_string()))?;
        if let Some(map) = project.as_object_mut() {
            // Prefabs are already part of the scene; plugins stay behind.
            map.remove("prefabs");
            map.remove("plugin_data");
        }
        let mut named = Vec::new();
        strings(&project, &mut named);
        let mut files = BTreeSet::new();
        // (a file, the UI document it belongs to: paths in style sheets
        // are next to the document).
        let mut open: Vec<(String, Option<String>)> = named
            .into_iter()
            .map(|path| (path.to_owned(), None))
            .chain(more.iter().map(|path| (path.clone(), None)))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((path, document)) = open.pop() {
            if !seen.insert((path.clone(), document.clone())) || !file(root, &path) {
                continue;
            }
            match Path::new(&path).extension().and_then(|ext| ext.to_str()) {
                Some("rhai") => {
                    let source = Self::read_script(root, &path)?;
                    // What a script names in its code.
                    for text in source.split('"').filter(|text| text.len() <= 256) {
                        for name in [
                            text.to_owned(),
                            format!("{text}.aprefab"),
                            format!("{text}.ascene"),
                            format!("{text}.aanim"),
                        ] {
                            // Models, materials, pictures and sounds are
                            // given to objects by scripts.
                            if crate::glued::names_a_file(&name) {
                                open.push((name, None));
                            }
                        }
                    }
                    let libraries = Self::read_libraries(root, &path, &source)?;
                    open.extend(libraries.into_iter().map(|(library, _)| (library, None)));
                }
                // Clips are played by the avatar of their model.
                Some("aanim") => {
                    let avatar = crate::clip_avatar(root, &path);
                    open.extend(avatar.map(|path| (path, None)));
                }
                Some("aprefab") => {
                    let prefab = crate::Prefab::load(root, &path)?;
                    let value =
                        serde_json::to_value(&prefab).map_err(|error| Error(error.to_string()))?;
                    let mut named = Vec::new();
                    strings(&value, &mut named);
                    open.extend(named.into_iter().map(|path| (path.to_owned(), None)));
                }
                Some(super::DATA_EXTENSION) => {
                    let asset = Self::read_data_asset(root, &path)?;
                    for value in asset.fields.values() {
                        let mut named = Vec::new();
                        strings(value, &mut named);
                        open.extend(named.into_iter().map(|path| (path.to_owned(), None)));
                    }
                    open.push((asset.script, None));
                }
                Some("amat") => {
                    let material = axiom_assets::surfaces::MaterialFile::load(root, &path)?;
                    let value = serde_json::to_value(&material)
                        .map_err(|error| Error(error.to_string()))?;
                    let mut named = Vec::new();
                    strings(&value, &mut named);
                    open.extend(named.into_iter().map(|path| (path.to_owned(), None)));
                }
                // A model goes with its mesh and pictures.
                Some("json") => {
                    let manifest = axiom_assets::resolve_file(root, Path::new(&path))
                        .ok()
                        .and_then(|file| std::fs::read(file).ok())
                        .and_then(|text| {
                            serde_json::from_slice::<axiom_assets::Manifest>(&text).ok()
                        });
                    if let Some(manifest) = manifest {
                        open.push((manifest.mesh, None));
                        open.push((manifest.texture, None));
                        open.extend(manifest.skin.map(|skin| (skin, None)));
                        open.extend(manifest.shapes.map(|shapes| (shapes, None)));
                        open.extend(manifest.maps.iter().map(|map| (map.clone(), None)));
                        open.extend(manifest.normal_map.map(|map| (map.texture, None)));
                    }
                }
                // A game module goes with its settings.
                Some("wasm") => open.push((format!("{path}.json"), None)),
                Some("uxml" | "uss") => {
                    let source = axiom_assets::resolve_file(root, Path::new(&path))
                        .and_then(|file| {
                            std::fs::read_to_string(file).map_err(|error| Error(error.to_string()))
                        })
                        .map_err(|error| Error(format!("{path}: {}", error.0)))?;
                    // Attributes and url(…), next to the document or
                    // from the asset root.
                    let document = document.unwrap_or_else(|| path.clone());
                    for name in source.split(['"', '\'', '(', ')']) {
                        let name = name.trim();
                        let name = name.strip_prefix("project://database/").unwrap_or(name);
                        if name.len() <= 512 && name.contains('.') && !name.contains('\n') {
                            let near = axiom_game::ui_document::beside(&document, name);
                            for path in [near, name.to_owned()] {
                                open.push((path, Some(document.clone())));
                            }
                        }
                    }
                }
                _ => {}
            }
            files.insert(path);
        }
        files.extend(more.iter().cloned());
        Ok(files)
    }
}
