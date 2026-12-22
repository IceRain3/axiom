//! How this person likes the editor: language, theme and scale. Kept in
//! `interface.json` next to `editor.json` (see `authoring::projects`).
use crate::i18n::Language;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Language,
    pub dark: bool,
    pub zoom: f32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: Language::default(),
            dark: true,
            zoom: 1.0,
        }
    }
}

pub fn file() -> Option<PathBuf> {
    Some(crate::authoring::projects::config_path()?.with_file_name("interface.json"))
}

impl Preferences {
    /// What `file` holds; the defaults without a file or with a broken one.
    pub fn load(file: &Path) -> Self {
        let mut preferences: Self = std::fs::read(file)
            .ok()
            .filter(|bytes| bytes.len() < 64 * 1024)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if !(0.8..=1.5).contains(&preferences.zoom) {
            preferences.zoom = 1.0;
        }
        preferences
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        let io = |error: std::io::Error| Error(error.to_string());
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| Error(error.to_string()))?;
        std::fs::write(file, bytes).map_err(io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_are_kept_and_broken_ones_ignored() {
        let folder = std::env::temp_dir().join(format!("axiom-interface-{}", std::process::id()));
        let file = folder.join("interface.json");
        assert_eq!(Preferences::load(&file), Preferences::default());
        let mine = Preferences {
            language: Language::English,
            dark: false,
            zoom: 1.2,
        };
        mine.save(&file).unwrap();
        assert_eq!(Preferences::load(&file), mine);
        std::fs::write(&file, r#"{"zoom": 90, "language": "english"}"#).unwrap();
        let loaded = Preferences::load(&file);
        assert_eq!((loaded.zoom, loaded.language), (1.0, Language::English));
        std::fs::write(&file, "oops").unwrap();
        assert_eq!(Preferences::load(&file), Preferences::default());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
