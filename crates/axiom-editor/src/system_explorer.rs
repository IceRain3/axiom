//! Replaceable project file explorer, confined to the active resource root.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod browser;
mod thumbnails;
use browser::Explorer;

pub const EXPLORER_ROLE: &str = "explorer";
pub const EXPLORER_REVISION: u32 = 2;
pub static EXPLORER_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];
const MAX_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 16;

pub trait ExplorerView {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession);
}

#[derive(Clone, Copy)]
pub struct ExplorerDriver {
    pub create: fn() -> Box<dyn ExplorerView>,
}

pub struct SystemExplorer;
impl Plugin for SystemExplorer {
    fn name(&self) -> &'static str {
        EXPLORER_ROLE
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(ExplorerDriver {
            create: || Box::new(Explorer::default()),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemExplorer,
        EXPLORER_REVISION,
        "system_explorer",
        3,
        &EXPLORER_REQUIREMENTS,
    )
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    directory: bool,
}

impl Entry {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Default)]
struct Listing {
    directories: BTreeMap<PathBuf, Vec<Entry>>,
    truncated: bool,
    inaccessible: bool,
}

pub(crate) fn material_resource_paths(root: &Path) -> Result<Vec<String>> {
    let listing = Listing::scan(root)?;
    let mut paths: Vec<_> = listing
        .directories
        .values()
        .flatten()
        .filter(|entry| !entry.directory)
        .filter_map(|entry| {
            let extension = entry.path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(
                extension.as_str(),
                "png" | "jpg" | "jpeg" | "ppm" | "pnm" | "wgsl"
            ) {
                return None;
            }
            Some(entry.path.to_str()?.replace('\\', "/"))
        })
        .collect();
    paths.sort();
    Ok(paths)
}

impl Listing {
    /// Bounded host-side directory snapshot. Do not follow symlinks or
    /// directory aliases outside the canonical resource root.
    fn scan(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let mut listing = Self::default();
        let mut pending = vec![(PathBuf::new(), 0)];
        let mut visited = BTreeSet::new();
        let mut count = 0;
        while let Some((relative, depth)) = pending.pop() {
            let Ok(directory) = root.join(&relative).canonicalize() else {
                listing.inaccessible = true;
                continue;
            };
            if !directory.starts_with(&root) || !visited.insert(directory.clone()) {
                continue;
            }
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(error) if relative.as_os_str().is_empty() => {
                    return Err(Error(error.to_string()))
                }
                Err(_) => {
                    listing.inaccessible = true;
                    continue;
                }
            };
            let mut children = Vec::new();
            for entry in entries {
                if count >= MAX_ENTRIES {
                    listing.truncated = true;
                    break;
                }
                count += 1;
                let Ok(entry) = entry else {
                    listing.inaccessible = true;
                    continue;
                };
                let Ok(kind) = entry.file_type() else {
                    listing.inaccessible = true;
                    continue;
                };
                if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                    continue;
                }
                // Also reject aliases such as Windows junctions.
                let Ok(canonical) = entry.path().canonicalize() else {
                    listing.inaccessible = true;
                    continue;
                };
                let path = relative.join(entry.file_name());
                if !canonical.starts_with(&root) || canonical != root.join(&path) {
                    continue;
                }
                if kind.is_dir() {
                    if depth < MAX_DEPTH {
                        pending.push((path.clone(), depth + 1));
                    } else {
                        listing.truncated = true;
                    }
                }
                children.push(Entry {
                    path,
                    directory: kind.is_dir(),
                });
            }
            children.sort_by(|a, b| {
                b.directory
                    .cmp(&a.directory)
                    .then_with(|| a.path.cmp(&b.path))
            });
            listing.directories.insert(relative, children);
            if count >= MAX_ENTRIES {
                listing.truncated |= !pending.is_empty();
                break;
            }
        }
        Ok(listing)
    }

    fn entries(&self, path: &Path) -> &[Entry] {
        self.directories.get(path).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listing_contains_real_assets_and_stays_inside_root() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let listing = Listing::scan(&root).unwrap();
        assert!(listing
            .entries(Path::new(""))
            .iter()
            .any(|entry| entry.path == Path::new("demo.json") && !entry.directory));
        assert!(listing
            .entries(Path::new("scenes"))
            .iter()
            .any(|entry| !entry.directory));
        assert!(listing.directories.keys().all(|path| path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))));
        assert!(Listing::scan(&root.join("nonexistent-directory")).is_err());
    }
}
