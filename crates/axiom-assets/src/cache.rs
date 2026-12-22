//! Decoded files kept between uses. A file is read again only when it or a
//! file it names changed on disk (its time or size), so an editor can ask
//! for every asset of a scene after each edit.
use crate::{builtin, import, Asset, AssetStore, Manifest};
use axiom_core::{Error, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// What tells a changed file: when it was written and its size. None: the
/// file cannot be read, which never counts as unchanged.
pub type Stamp = Option<(SystemTime, u64)>;

/// Files something was made from, as they were then.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stamps(Vec<(PathBuf, Stamp)>);

impl Stamps {
    pub fn take(files: Vec<PathBuf>) -> Self {
        Self(
            files
                .into_iter()
                .map(|file| {
                    let stamp = stamp(&file);
                    (file, stamp)
                })
                .collect(),
        )
    }

    /// Whether every file is still as it was.
    pub fn current(&self) -> bool {
        self.0
            .iter()
            .all(|(file, then)| then.is_some() && stamp(file) == *then)
    }
}

fn stamp(file: &Path) -> Stamp {
    let metadata = std::fs::metadata(file).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

struct Entry<T> {
    stamps: Stamps,
    value: Arc<T>,
    used: bool,
}

/// Values decoded from files under one root, by the path that names them.
pub struct FileCache<T> {
    root: PathBuf,
    entries: BTreeMap<String, Entry<T>>,
}

impl<T> Default for FileCache<T> {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            entries: BTreeMap::new(),
        }
    }
}

impl<T> FileCache<T> {
    /// The value of `path`: the kept one while its files are unchanged,
    /// else `files` lists what it is made from and `load` decodes it. The
    /// same `Arc` comes back until something changes. Errors are not kept.
    pub fn get(
        &mut self,
        root: &Path,
        path: &str,
        files: impl FnOnce() -> Result<Vec<PathBuf>>,
        load: impl FnOnce() -> Result<Arc<T>>,
    ) -> Result<Arc<T>> {
        if self.root != root {
            self.entries.clear();
            self.root = root.to_path_buf();
        }
        if let Some(entry) = self.entries.get_mut(path) {
            // Checked once between `begin` and `finish`.
            if entry.used || entry.stamps.current() {
                entry.used = true;
                return Ok(entry.value.clone());
            }
        }
        self.entries.remove(path);
        // Stamped before reading: a write in between is noticed next time.
        let stamps = Stamps::take(files()?);
        let value = load()?;
        self.entries.insert(
            path.to_owned(),
            Entry {
                stamps,
                value: value.clone(),
                used: true,
            },
        );
        Ok(value)
    }

    /// Start a pass over everything that is needed: files are looked at
    /// again.
    pub fn begin(&mut self) {
        for entry in self.entries.values_mut() {
            entry.used = false;
        }
    }

    /// Forget what the pass since `begin` did not ask for.
    pub fn finish(&mut self) {
        self.entries.retain(|_, entry| entry.used);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Meshes with their textures by manifest path.
pub type AssetCache = FileCache<Asset>;

impl AssetCache {
    /// Like [`AssetStore::load`], but kept while the files are unchanged.
    pub fn asset(&mut self, root: &Path, path: &str) -> Result<Arc<Asset>> {
        self.get(
            root,
            path,
            || asset_files(root, path),
            || {
                let mut store = AssetStore::default();
                let id = store.load(root, Path::new(path))?;
                store.get(id)
            },
        )
    }
}

/// The files of an asset: its manifest, mesh and textures (none for a
/// built-in one).
pub fn asset_files(root: &Path, path: &str) -> Result<Vec<PathBuf>> {
    if Path::new(path).starts_with(builtin::PREFIX) {
        return Ok(Vec::new());
    }
    let root = root.canonicalize().map_err(import::io_error)?;
    let file = import::resolve(&root, Path::new(path))?;
    let manifest: Manifest = serde_json::from_slice(&import::read(&file, 16_384)?)
        .map_err(|error| Error(error.to_string()))?;
    let mut files = vec![file];
    let named = [&manifest.mesh, &manifest.texture];
    let normal = manifest.normal_map.as_ref().map(|normal| &normal.texture);
    for name in named.into_iter().chain(normal) {
        files.push(import::resolve(&root, Path::new(name))?);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_are_read_again_only_when_a_file_of_theirs_changed() {
        let root = std::env::temp_dir().join(format!("axiom-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mesh = |x: f32| {
            format!("v 0 0 0\nv {x} 0 0\nv 0 1 0\nvn 0 0 1\nvt 0 0\nf 1/1/1 2/1/1 3/1/1\n")
        };
        std::fs::write(root.join("mesh.obj"), mesh(1.0)).unwrap();
        std::fs::write(root.join("white.ppm"), b"P6\n1 1\n255\n\xff\xff\xff").unwrap();
        std::fs::write(
            root.join("a.json"),
            r#"{"mesh":"mesh.obj","texture":"white.ppm","tint":[1,1,1,1]}"#,
        )
        .unwrap();
        let mut cache = AssetCache::default();
        let first = cache.asset(&root, "a.json").unwrap();
        cache.begin();
        assert!(Arc::ptr_eq(&first, &cache.asset(&root, "a.json").unwrap()));
        // The mesh changed, not the manifest.
        std::fs::write(root.join("mesh.obj"), mesh(12.5)).unwrap();
        cache.begin();
        let second = cache.asset(&root, "a.json").unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.mesh.vertices.iter().any(|v| v.position[0] == 12.5));
        // Built-in meshes have no files.
        let cube = format!("{}/sphere.json", builtin::PREFIX);
        let sphere = cache.asset(&root, &cube).unwrap();
        cache.begin();
        assert!(Arc::ptr_eq(&sphere, &cache.asset(&root, &cube).unwrap()));
        cache.finish();
        assert_eq!(cache.len(), 1, "what was not asked for is dropped");
        // A file that is gone is an error, not the old asset.
        cache.asset(&root, "a.json").unwrap();
        std::fs::remove_file(root.join("mesh.obj")).unwrap();
        cache.begin();
        assert!(cache.asset(&root, "a.json").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
