//! Host-selected, trusted authoring providers and restart-time preferences.
use axiom_core::{Error, Provider, Result, RoleInfo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// A compiled-in optional provider, explicitly supplied by the Rust host.
/// No filesystem discovery or execution of untrusted code.
pub struct OptionalProvider<'a> {
    pub provider: Provider<'a>,
    pub enabled_by_default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginEntry {
    pub info: RoleInfo,
    pub system: bool,
    pub active: bool,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    version: u32,
    enabled: BTreeMap<String, bool>,
}

/// Authoritative inventory of this host's providers, including disabled ones.
/// Required roles cannot be disabled, even with custom implementations.
/// Active state is fixed by Composition; enabled state is next-launch intent.
pub struct PluginSettings {
    entries: Vec<PluginEntry>,
    path: Option<PathBuf>,
}

impl PluginSettings {
    pub(crate) fn new(
        systems: &[RoleInfo],
        optional: &[OptionalProvider<'_>],
        path: Option<&Path>,
    ) -> Result<Self> {
        if systems.len() + optional.len() > 128 {
            return Err(Error("authoring plugin capacity exceeded".into()));
        }
        let mut entries: Vec<_> = systems
            .iter()
            .map(|&info| PluginEntry {
                info,
                system: true,
                active: true,
                enabled: true,
            })
            .chain(optional.iter().map(|entry| PluginEntry {
                info: entry.provider.info(),
                system: false,
                active: entry.enabled_by_default,
                enabled: entry.enabled_by_default,
            }))
            .collect();
        let mut roles = BTreeSet::new();
        if entries.iter().any(|entry| !roles.insert(entry.info.role)) {
            return Err(Error("duplicate authoring plugin role".into()));
        }
        if !optional.is_empty() && path.is_none() {
            return Err(Error(
                "optional plugins need an explicit preferences path".into(),
            ));
        }
        entries.sort_by_key(|entry| (!entry.system, entry.info.role));
        let path = path.map(Path::to_path_buf);
        if let Some(path) = &path {
            if let Some(preferences) = read_preferences(path)? {
                for (role, enabled) in preferences.enabled {
                    if let Some(entry) = entries.iter_mut().find(|entry| entry.info.role == role) {
                        if entry.system {
                            return Err(Error(format!("system role cannot be configured: {role}")));
                        }
                        entry.enabled = enabled;
                        entry.active = enabled;
                    }
                    // Removed optional providers are no longer part of this host.
                }
            }
        }
        validate(&entries)?;
        Ok(Self { entries, path })
    }

    pub fn entries(&self) -> &[PluginEntry] {
        &self.entries
    }

    pub fn restart_required(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.active != entry.enabled)
    }

    pub fn set_enabled(&mut self, role: &str, enabled: bool) -> Result<()> {
        let mut candidate = self.entries.clone();
        let entry = candidate
            .iter_mut()
            .find(|entry| entry.info.role == role)
            .ok_or_else(|| Error("unknown authoring plugin".into()))?;
        if entry.system {
            return Err(Error("system plugin cannot be toggled".into()));
        }
        if entry.enabled == enabled {
            return Ok(());
        }
        entry.enabled = enabled;
        validate(&candidate)?;
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| Error("missing plugin preferences path".into()))?;
        write_preferences(path, &candidate)?;
        self.entries = candidate;
        Ok(())
    }

    pub(crate) fn enabled(&self, role: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.info.role == role && entry.enabled)
    }
}

/// Validate the same exact role revisions and acyclic selection required by
/// Composition, without calling native provider builds while editing settings.
fn validate(entries: &[PluginEntry]) -> Result<()> {
    for entry in entries.iter().filter(|entry| entry.enabled) {
        for requirement in entry.info.requires {
            if !entries.iter().any(|other| {
                other.enabled
                    && other.info.role == requirement.role
                    && other.info.revision == requirement.revision
            }) {
                return Err(Error(format!(
                    "{} requires {} revision {}",
                    entry.info.role, requirement.role, requirement.revision
                )));
            }
        }
    }
    let count = entries.iter().filter(|entry| entry.enabled).count();
    let mut emitted = BTreeSet::new();
    while emitted.len() < count {
        let next = entries
            .iter()
            .find(|entry| {
                entry.enabled
                    && !emitted.contains(entry.info.role)
                    && entry
                        .info
                        .requires
                        .iter()
                        .all(|requirement| emitted.contains(requirement.role))
            })
            .ok_or_else(|| Error("authoring plugin dependency cycle".into()))?;
        emitted.insert(next.info.role);
    }
    Ok(())
}

/// The folder of the engine: where its `plugins` are, looked for from the
/// program upwards and then in the current folder. The editor may be started
/// from anywhere.
pub fn engine_folder(program: Option<&Path>, current: &Path) -> PathBuf {
    let has_plugins = |folder: &&Path| folder.join("plugins/axiom-plugins.json").is_file();
    let above = program.into_iter().flat_map(Path::ancestors).skip(1);
    above
        .chain([current])
        .find(has_plugins)
        .unwrap_or(current)
        .to_owned()
}

fn read_preferences(path: &Path) -> Result<Option<Preferences>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error(error.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error(error.to_string()))?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(Error("plugin preferences exceed byte limit".into()));
    }
    let preferences: Preferences =
        serde_json::from_slice(&bytes).map_err(|error| Error(error.to_string()))?;
    if preferences.version != 1 || preferences.enabled.len() > 128 {
        return Err(Error("invalid plugin preferences version or count".into()));
    }
    Ok(Some(preferences))
}

fn write_preferences(path: &Path, entries: &[PluginEntry]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| Error("missing plugin preferences filename".into()))?;
    let preferences = Preferences {
        version: 1,
        enabled: entries
            .iter()
            .filter(|entry| !entry.system)
            .map(|entry| (entry.info.role.to_owned(), entry.enabled))
            .collect(),
    };
    let bytes =
        serde_json::to_vec_pretty(&preferences).map_err(|error| Error(error.to_string()))?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(Error("encoded plugin preferences exceed byte limit".into()));
    }
    std::fs::create_dir_all(parent).map_err(|error| Error(error.to_string()))?;
    let temp = parent.join(format!(
        "{}.tmp-{}-{}",
        name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| Error(error.to_string()))?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(|error| Error(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_found_from_its_program_and_from_the_current_folder() {
        let base = std::env::temp_dir().join(format!("axiom-engine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let engine = |name: &str| {
            let folder = base.join(name);
            std::fs::create_dir_all(folder.join("plugins")).unwrap();
            std::fs::create_dir_all(folder.join("target/release")).unwrap();
            std::fs::write(folder.join("plugins/axiom-plugins.json"), "{}").unwrap();
            folder
        };
        let (own, other) = (engine("own"), engine("other"));
        let program = own.join("target/release/axiom-editor");
        let elsewhere = base.join("elsewhere");
        assert_eq!(engine_folder(Some(&program), &elsewhere), own);
        // Its own goes first, wherever it was started.
        assert_eq!(engine_folder(Some(&program), &other), own);
        let alone = base.join("bin/axiom-editor");
        assert_eq!(engine_folder(Some(&alone), &other), other);
        assert_eq!(engine_folder(Some(&alone), &elsewhere), elsewhere);
        assert_eq!(engine_folder(None, &other), other);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
