//! The files a project needs to run away from its asset folder.
use super::Project;
use axiom_core::{Error, Result};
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

impl Project {
    /// The files components and scripts name: images, videos, sounds, UI
    /// documents with their styles and images, scripts with their
    /// libraries, data assets with their scripts. Asset manifests are
    /// listed without the meshes and textures they lead to.
    pub fn resource_files(&self, root: &Path) -> Result<BTreeSet<String>> {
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
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((path, document)) = open.pop() {
            if !seen.insert((path.clone(), document.clone())) || !file(root, &path) {
                continue;
            }
            match Path::new(&path).extension().and_then(|ext| ext.to_str()) {
                Some("rhai") => {
                    let source = Self::read_script(root, &path)?;
                    let libraries = Self::read_libraries(root, &path, &source)?;
                    open.extend(libraries.into_iter().map(|(library, _)| (library, None)));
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
        Ok(files)
    }
}
