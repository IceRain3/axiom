//! Bounded host-side discovery of native asset manifests. No geometry decoding.
use crate::{import, Manifest};
use axiom_core::Result;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 100_000;
const MAX_MANIFESTS: usize = 20_000;
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone)]
pub struct CatalogEntry {
    pub path: String,
    pub manifest: Manifest,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub entries: Vec<CatalogEntry>,
    pub truncated: bool,
    pub unreadable: usize,
}

impl Catalog {
    pub fn scan(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(import::io_error)?;
        let mut result = Self::default();
        let mut pending = vec![(root.clone(), 0)];
        let mut visited = BTreeSet::new();
        let mut examined = 0;
        while let Some((directory, depth)) = pending.pop() {
            if !visited.insert(directory.clone()) {
                continue;
            }
            let listing = match std::fs::read_dir(&directory) {
                Ok(listing) => listing,
                Err(_) if directory != root => {
                    result.unreadable += 1;
                    continue;
                }
                Err(error) => return Err(import::io_error(error)),
            };
            for entry in listing {
                if examined >= MAX_ENTRIES || result.entries.len() >= MAX_MANIFESTS {
                    result.truncated = true;
                    break;
                }
                examined += 1;
                let Ok(entry) = entry else {
                    result.unreadable += 1;
                    continue;
                };
                let Ok(kind) = entry.file_type() else {
                    result.unreadable += 1;
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if kind.is_dir() {
                    if depth >= MAX_DEPTH {
                        result.truncated = true;
                    } else if let Ok(canonical) = path.canonicalize() {
                        if canonical.starts_with(&root) {
                            pending.push((canonical, depth + 1));
                        }
                    }
                    continue;
                }
                if !kind.is_file() || path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                if let Some(entry) = inspect(&root, &path) {
                    result.entries.push(entry);
                }
            }
            if examined >= MAX_ENTRIES || result.entries.len() >= MAX_MANIFESTS {
                result.truncated = true;
                break;
            }
        }
        result.entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(result)
    }

    pub fn matching<'a>(&'a self, query: &str) -> impl Iterator<Item = &'a CatalogEntry> {
        let query = query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(move |entry| entry.path.to_lowercase().contains(&query))
    }
}

fn relative_name(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<_>> = relative.iter().map(|part| part.to_str()).collect();
    let name = parts?.join("/");
    if name.is_empty() || name.len() > 256 || name.contains(['\\', ':', '\0']) {
        return None;
    }
    Some(name)
}

fn inspect(root: &Path, path: &Path) -> Option<CatalogEntry> {
    let name = relative_name(root, path)?;
    let canonical: PathBuf = import::resolve(root, Path::new(&name)).ok()?;
    let manifest: Manifest = serde_json::from_slice(&import::read(&canonical, 16384).ok()?).ok()?;
    if manifest.tint.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return None;
    }
    if let Some(pbr) = manifest.pbr {
        pbr.validate().ok()?;
    }
    import::resolve(root, Path::new(&manifest.mesh)).ok()?;
    import::resolve(root, Path::new(&manifest.texture)).ok()?;
    if let Some(normal) = &manifest.normal_map {
        normal.validate().ok()?;
        import::resolve(root, Path::new(&normal.texture)).ok()?;
    }
    for name in manifest.maps.iter() {
        import::resolve(root, Path::new(name)).ok()?;
    }
    Some(CatalogEntry {
        path: name,
        manifest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata");

    #[test]
    fn discovers_bundled_manifests_not_scene_documents() {
        let catalog = Catalog::scan(Path::new(ROOT)).unwrap();
        assert!(!catalog.truncated);
        assert!(catalog
            .entries
            .iter()
            .any(|entry| entry.path == "demo.json"));
        assert!(catalog
            .entries
            .iter()
            .any(|entry| entry.path == "materials/normal-tile.json"));
        assert!(!catalog
            .entries
            .iter()
            .any(|entry| entry.path.starts_with("scenes/")));
        assert!(catalog
            .entries
            .windows(2)
            .all(|pair| pair[0].path < pair[1].path));
        assert_eq!(catalog.matching("PBR-").count(), 9);
        assert_eq!(catalog.matching("not-a-real-material").count(), 0);
    }

    #[test]
    fn rejects_paths_outside_root_and_missing_roots() {
        let root = Path::new(ROOT).canonicalize().unwrap();
        assert!(inspect(&root, &root.join("../Cargo.toml")).is_none());
        assert!(Catalog::scan(&root.join("not-a-real-directory")).is_err());
    }
}
