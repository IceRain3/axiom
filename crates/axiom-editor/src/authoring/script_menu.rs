//! What the author keeps for Add Component › Скрипты: starred scripts, the
//! last ones added and how the list is sorted, per project. These are the
//! user's own preferences, not project data: `scripts.json` next to
//! `editor.json` (see `projects`). Without a file (tests, embedding) they
//! last as long as the session.
use super::projects::project_folder;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Scripts listed under Недавние.
pub const MAX_RECENT: usize = 5;
const MAX_FAVORITES: usize = 200;
const MAX_PROJECTS: usize = 50;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// Under their folders, by name.
    #[default]
    Folder,
    /// The most used in the scene first.
    Usage,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Lists {
    folder: PathBuf,
    /// Most recent first.
    #[serde(default)]
    recent: Vec<String>,
    #[serde(default)]
    favorites: Vec<String>,
    #[serde(default)]
    sort: Sort,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScriptMenu {
    #[serde(skip)]
    file: Option<PathBuf>,
    /// The project changed last comes first.
    #[serde(default)]
    projects: Vec<Lists>,
}

impl ScriptMenu {
    /// Read the lists kept in `file`; a missing or broken file is empty.
    pub fn load(file: PathBuf) -> Self {
        let mut menu: Self = std::fs::metadata(&file)
            .ok()
            .filter(|meta| meta.len() <= MAX_BYTES)
            .and_then(|_| std::fs::read(&file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        menu.file = Some(file);
        menu
    }

    fn save(&self) -> Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let io = |error: std::io::Error| Error(error.to_string());
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        std::fs::write(file, bytes).map_err(io)
    }

    fn lists(&self, root: &Path) -> Option<&Lists> {
        let folder = project_folder(root);
        self.projects.iter().find(|lists| lists.folder == folder)
    }

    /// Change a project's lists and save them when they really changed.
    fn change(&mut self, root: &Path, edit: impl FnOnce(&mut Lists)) -> Result<()> {
        let folder = project_folder(root);
        let before = self.lists(root).cloned().unwrap_or(Lists {
            folder: folder.clone(),
            ..Lists::default()
        });
        let mut lists = before.clone();
        edit(&mut lists);
        if lists == before {
            return Ok(());
        }
        self.projects.retain(|known| known.folder != folder);
        self.projects.insert(0, lists);
        self.projects.truncate(MAX_PROJECTS);
        self.save()
    }

    pub fn recent(&self, root: &Path) -> &[String] {
        self.lists(root).map_or(&[], |lists| &lists.recent)
    }

    pub fn favorites(&self, root: &Path) -> &[String] {
        self.lists(root).map_or(&[], |lists| &lists.favorites)
    }

    pub fn sort(&self, root: &Path) -> Sort {
        self.lists(root).map_or(Sort::default(), |lists| lists.sort)
    }

    /// A script was added to an object.
    pub fn used(&mut self, root: &Path, path: &str) -> Result<()> {
        self.change(root, |lists| {
            lists.recent.retain(|known| known != path);
            lists.recent.insert(0, path.to_owned());
            lists.recent.truncate(MAX_RECENT);
        })
    }

    pub fn set_favorite(&mut self, root: &Path, path: &str, favorite: bool) -> Result<()> {
        if favorite && self.favorites(root).len() >= MAX_FAVORITES {
            return Err(Error(format!("at most {MAX_FAVORITES} favorite scripts")));
        }
        self.change(root, |lists| {
            lists.favorites.retain(|known| known != path);
            if favorite {
                lists.favorites.push(path.to_owned());
            }
        })
    }

    pub fn set_sort(&mut self, root: &Path, sort: Sort) -> Result<()> {
        self.change(root, |lists| lists.sort = sort)
    }

    /// A script or a folder moved: the lists follow it.
    pub fn moved(&mut self, root: &Path, from: &Path, to: &Path) -> Result<()> {
        self.change(root, |lists| {
            for path in lists.recent.iter_mut().chain(&mut lists.favorites) {
                if let Ok(rest) = Path::new(path.as_str()).strip_prefix(from) {
                    let moved = if rest.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(rest)
                    };
                    *path = moved.to_string_lossy().replace('\\', "/");
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_kept_per_project_and_follow_moved_scripts() {
        let folder = std::env::temp_dir().join(format!("axiom-script-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let file = folder.join("scripts.json");
        let (a, b) = (Path::new("/a/assets"), Path::new("/b/assets"));
        let mut menu = ScriptMenu::load(file.clone());
        for name in ["1", "2", "3", "4", "5", "6", "2"] {
            menu.used(a, &format!("Scripts/{name}.rhai")).unwrap();
        }
        menu.set_favorite(a, "Scripts/AI/Patrol.rhai", true)
            .unwrap();
        menu.set_favorite(a, "Scripts/AI/Patrol.rhai", true)
            .unwrap();
        menu.set_sort(a, Sort::Usage).unwrap();
        menu.moved(a, Path::new("Scripts/AI"), Path::new("Scripts/Enemies"))
            .unwrap();
        menu.moved(
            a,
            Path::new("Scripts/6.rhai"),
            Path::new("Scripts/Six.rhai"),
        )
        .unwrap();
        let mut menu = ScriptMenu::load(file.clone());
        assert_eq!(
            menu.recent(a),
            [
                "Scripts/2.rhai",
                "Scripts/Six.rhai",
                "Scripts/5.rhai",
                "Scripts/4.rhai",
                "Scripts/3.rhai"
            ]
        );
        assert_eq!(menu.favorites(a), ["Scripts/Enemies/Patrol.rhai"]);
        assert_eq!(menu.sort(a), Sort::Usage);
        assert!(menu.recent(b).is_empty() && menu.favorites(b).is_empty());
        assert_eq!(menu.sort(b), Sort::Folder);
        menu.set_favorite(a, "Scripts/Enemies/Patrol.rhai", false)
            .unwrap();
        assert!(ScriptMenu::load(file.clone()).favorites(a).is_empty());
        // A broken file starts over instead of stopping the editor.
        std::fs::write(&file, b"{").unwrap();
        assert!(ScriptMenu::load(file).recent(a).is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
