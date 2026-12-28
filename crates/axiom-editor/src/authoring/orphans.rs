//! Files of Terrains nobody can get back to: made, undone, and the undo
//! gone too.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The folders made since the scene was opened. What is left of them when
/// it is closed and no saved file names goes with it.
#[derive(Default)]
pub(crate) struct MadeTerrains {
    root: PathBuf,
    folders: BTreeSet<String>,
    /// On the clipboard: they may be pasted later.
    copied: Mutex<BTreeSet<String>>,
}

/// The folder of a file of a terrain.
fn folder_of(asset: &str) -> Option<&str> {
    let folder = asset.rsplit_once('/')?.0;
    folder.starts_with("Terrains/").then_some(folder)
}

impl MadeTerrains {
    pub fn note(&mut self, root: &Path, folder: String) {
        self.root = root.to_owned();
        self.folders.insert(folder);
    }

    pub fn copied<'a>(&self, assets: impl Iterator<Item = &'a str>) {
        let folders = assets.filter_map(folder_of).map(str::to_owned);
        let mut copied = self.copied.lock().unwrap_or_else(PoisonError::into_inner);
        copied.extend(folders);
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    /// Remove the folders none of the assets is in, nor any saved file
    /// names. Returns whether files went.
    pub fn sweep<'a>(&mut self, assets: impl Iterator<Item = &'a str>) -> bool {
        let mut gone = self.folders.clone();
        for asset in assets {
            if let Some(folder) = folder_of(asset) {
                gone.remove(folder);
            }
        }
        let copied = self.copied.lock().unwrap_or_else(PoisonError::into_inner);
        gone.retain(|folder| !copied.contains(folder));
        drop(copied);
        if gone.is_empty() {
            return false;
        }
        keep_named(&self.root, &mut gone);
        for folder in &gone {
            remove(&self.root.join(folder));
            self.folders.remove(folder);
        }
        !gone.is_empty()
    }
}

impl Drop for MadeTerrains {
    fn drop(&mut self) {
        self.sweep(std::iter::empty());
    }
}

/// Take out the folders a scene or a prefab on the disk names. One that
/// cannot be read may name them all.
fn keep_named(root: &Path, folders: &mut BTreeSet<String>) {
    let mut left = vec![root.to_owned()];
    while let Some(place) = left.pop() {
        if folders.is_empty() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(&place) else {
            folders.clear();
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                left.push(path);
                continue;
            }
            let kind = path.extension().and_then(|kind| kind.to_str());
            if !matches!(kind, Some("ascene" | "aprefab" | "json"))
                || path.starts_with(root.join("Terrains"))
            {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(text) => folders.retain(|folder| !text.contains(folder.as_str())),
                Err(_) => folders.clear(),
            }
        }
    }
}

/// Only what a Terrain writes; a folder with anything else in it stays.
fn remove(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let own = ["terrain-", "material-", "albedo-"]
            .iter()
            .any(|start| name.starts_with(start));
        if own || name == "white.ppm" {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::remove_dir(folder);
}
