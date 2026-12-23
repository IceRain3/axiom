//! Plugin directory loading, approval, provider selection, the `wasm`
//! management plugin and hot reload.
use crate::contract::Contract;
use crate::manifest::{Manifest, MANIFEST_FILE};
use crate::plugin::{command_signature, leak, validate_description, Slot, SlotRef, WasmPlugin};
use crate::runtime::{
    compile, wasm_engine, CallError, DataBlock, Loaded, MenuEntry, Panel, PluginData,
};
use axiom_core::{Engine, Error, Plugin, PluginContext, Result, Services};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use wasmi::Engine as WasmEngine;

/// Host-owned plugin configuration inside the plugin directory.
pub const CONFIG_FILE: &str = "axiom-plugins.json";
const MAX_MODULE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PLUGINS: usize = 256;

/// Host configuration: provider selection, disabled plugins and the
/// capabilities a person has approved for each plugin id. Agents cannot
/// change it through engine commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    /// Role/namespace -> chosen plugin id when several provide it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub select: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled: Vec<String>,
    /// Plugin id -> approved capability strings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approved: BTreeMap<String, Vec<String>>,
}

impl HostConfig {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(CONFIG_FILE);
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|error| Error(format!("cannot read {}: {error}", path.display())))?;
        serde_json::from_str(&text)
            .map_err(|error| Error(format!("invalid {}: {error}", path.display())))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(|error| Error(error.to_string()))?;
        std::fs::write(dir.join(CONFIG_FILE), text + "\n")
            .map_err(|error| Error(format!("cannot write {CONFIG_FILE}: {error}")))
    }

    /// Capabilities requested but not approved for this manifest.
    pub fn unapproved(&self, manifest: &Manifest) -> Vec<String> {
        let approved = self.approved.get(&manifest.id);
        manifest
            .capabilities
            .iter()
            .filter(|capability| approved.is_none_or(|list| !list.contains(capability)))
            .cloned()
            .collect()
    }
}

/// Approve the current capabilities of plugin `id` found in `dir`.
pub fn approve(dir: &Path, id: &str) -> Result<Vec<String>> {
    let (_, manifest) = discover(dir)?
        .into_iter()
        .filter_map(|(path, manifest)| manifest.ok().map(|manifest| (path, manifest)))
        .find(|(_, manifest)| manifest.id == id)
        .ok_or_else(|| Error(format!("no valid plugin with id {id} in {}", dir.display())))?;
    let mut config = HostConfig::load(dir)?;
    config
        .approved
        .insert(manifest.id.clone(), manifest.capabilities.clone());
    config.save(dir)?;
    Ok(manifest.capabilities)
}

type Factory = Box<dyn Fn() -> Result<Engine> + Send + Sync>;

pub struct LoadOptions {
    pub dir: PathBuf,
    /// Directories searched for `<role>.v<revision>.json`.
    pub contract_dirs: Vec<PathBuf>,
    /// Require capabilities to be approved in axiom-plugins.json (default).
    pub require_approval: bool,
    /// Builds a base engine for behavioural contract tests. Without it only
    /// the structural contract check runs.
    pub verify_with: Option<Factory>,
}

impl LoadOptions {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            contract_dirs: crate::contract::default_contract_dirs(&dir),
            dir,
            require_approval: true,
            verify_with: None,
        }
    }

    pub fn verify_with(
        mut self,
        factory: impl Fn() -> Result<Engine> + Send + Sync + 'static,
    ) -> Self {
        self.verify_with = Some(Box::new(factory));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Active,
    Faulted,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginStatus {
    pub id: String,
    pub namespace: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub dir: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub commands: Vec<String>,
    pub panels: Vec<Panel>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<MenuEntry>,
    pub capabilities: Vec<String>,
    pub reloads: u32,
    /// Changes whenever the plugin's own state may have: while it is the
    /// same, its read commands (panels) answer the same input alike.
    #[serde(skip)]
    pub state_version: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoadReport {
    pub plugins: Vec<PluginStatus>,
}

impl LoadReport {
    pub fn active(&self) -> usize {
        self.plugins
            .iter()
            .filter(|plugin| plugin.state == State::Active)
            .count()
    }
}

struct Registry {
    engine: WasmEngine,
    dir: PathBuf,
    contract_dirs: Vec<PathBuf>,
    require_approval: bool,
    slots: Mutex<BTreeMap<String, SlotRef>>,
    skipped: Mutex<Vec<PluginStatus>>,
}

/// Engine service giving native hosts (editor, CLI) access to the loaded set.
#[derive(Clone)]
pub struct WasmHost(Arc<Registry>);

fn skipped(dir: &Path, manifest: Option<&Manifest>, reason: String) -> PluginStatus {
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    PluginStatus {
        id: manifest.map_or(name.clone(), |manifest| manifest.id.clone()),
        namespace: manifest.map_or(name, |manifest| manifest.namespace().into()),
        version: manifest.map_or(String::new(), |manifest| manifest.version.clone()),
        role: manifest.and_then(|manifest| manifest.role.as_ref().map(|role| role.name.clone())),
        dir: dir.display().to_string(),
        state: State::Skipped,
        reason: Some(reason),
        commands: Vec::new(),
        panels: Vec::new(),
        menus: Vec::new(),
        capabilities: manifest.map_or(Vec::new(), |manifest| manifest.capabilities.clone()),
        reloads: 0,
        state_version: 0,
    }
}

fn slot_status(slot: &Slot) -> PluginStatus {
    PluginStatus {
        id: slot.manifest.id.clone(),
        namespace: slot.manifest.namespace().into(),
        version: slot.manifest.version.clone(),
        role: slot.manifest.role.as_ref().map(|role| role.name.clone()),
        dir: slot.dir.display().to_string(),
        state: if slot.faulted.is_some() {
            State::Faulted
        } else {
            State::Active
        },
        reason: slot.faulted.clone(),
        commands: slot
            .description
            .commands
            .iter()
            .map(|command| format!("{}.{}", slot.manifest.namespace(), command.name))
            .collect(),
        panels: slot.description.panels.clone(),
        menus: slot.description.menus.clone(),
        capabilities: slot.manifest.capabilities.clone(),
        reloads: slot.reloads,
        state_version: slot.loaded.version,
    }
}

impl WasmHost {
    /// The plugin directory this host loaded from.
    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    fn slot(&self, id: &str) -> Result<SlotRef> {
        self.0
            .slots
            .lock()
            .map_err(|_| Error("plugin registry poisoned".into()))?
            .get(id)
            .cloned()
            .ok_or_else(|| Error(format!("no active plugin with id {id}")))
    }

    fn slots(&self) -> Vec<SlotRef> {
        self.0
            .slots
            .lock()
            .map(|slots| slots.values().cloned().collect())
            .unwrap_or_default()
    }

    /// A number that stays the same while [`Self::status`] and
    /// [`Self::panels`] do, far cheaper to ask for every frame.
    pub fn revision(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        if let Ok(slots) = self.0.slots.lock() {
            for (id, slot) in slots.iter() {
                let slot = slot.try_lock().ok();
                (
                    id,
                    slot.map(|slot| (slot.faulted.is_some(), slot.reloads, slot.loaded.version)),
                )
                    .hash(&mut hasher);
            }
        }
        if let Ok(skipped) = self.0.skipped.lock() {
            skipped.len().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Current status of every discovered plugin.
    pub fn status(&self) -> Vec<PluginStatus> {
        let mut list: Vec<_> = self
            .slots()
            .iter()
            .filter_map(|slot| slot.try_lock().ok().map(|slot| slot_status(&slot)))
            .collect();
        list.extend(self.0.skipped.lock().map(|s| s.clone()).unwrap_or_default());
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    /// Panels declared by active plugins: (namespace, panel).
    pub fn panels(&self) -> Vec<(String, Panel)> {
        self.slots()
            .iter()
            .filter_map(|slot| {
                let slot = slot.try_lock().ok()?;
                if slot.faulted.is_some() {
                    return None;
                }
                let namespace = slot.manifest.namespace().to_string();
                Some(
                    slot.description
                        .panels
                        .iter()
                        .map(|panel| (namespace.clone(), panel.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect()
    }

    fn logs(&self, id: &str) -> Result<Vec<String>> {
        let slot = self.slot(id)?;
        let slot = slot
            .try_lock()
            .map_err(|_| Error("plugin is busy".into()))?;
        Ok(slot.loaded.logs().iter().cloned().collect())
    }

    /// Replace a plugin's module in place. The old instance stays active if
    /// anything fails. Commands must keep the same names and access; state is
    /// handed over when both versions export save/load state.
    pub fn reload(&self, id: &str) -> Result<Value> {
        self.swap(id, true)
    }

    /// Start a fresh instance from disk without transferring state and run
    /// its start hook, as at application launch. Hosts use it after opening
    /// a project so plugins re-read their data blocks.
    pub fn restart(&self, id: &str, services: &mut Services) -> Result<Value> {
        let result = self.swap(id, false)?;
        crate::plugin::enter(&self.slot(id)?, Some(services), Loaded::start)?;
        Ok(result)
    }

    /// Active plugin ids.
    pub fn ids(&self) -> Vec<String> {
        self.0
            .slots
            .lock()
            .map(|slots| slots.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn swap(&self, id: &str, keep_state: bool) -> Result<Value> {
        let slot = self.slot(id)?;
        let mut guard = slot
            .try_lock()
            .map_err(|_| Error(format!("plugin {id} is busy; retry after the current call")))?;
        let slot = &mut *guard;
        let manifest = Manifest::load(&slot.dir.join(MANIFEST_FILE))?;
        if manifest.id != slot.manifest.id
            || manifest.namespace() != slot.manifest.namespace()
            || manifest.requires != slot.manifest.requires
            || manifest.role != slot.manifest.role
        {
            return Err(Error(
                "restart required: id, role or requires changed in the manifest".into(),
            ));
        }
        if self.0.require_approval {
            let missing = HostConfig::load(&self.0.dir)?.unapproved(&manifest);
            if !missing.is_empty() {
                return Err(Error(format!(
                    "new capabilities need approval: {}; run `axiom plugin approve {} {id}`",
                    missing.join(", "),
                    self.0.dir.display()
                )));
            }
        }
        let (mut loaded, description, fingerprint) =
            prepare(&self.0.engine, &slot.dir, &manifest, &self.0.contract_dirs)?;
        let old = command_signature(&slot.description);
        let new = command_signature(&description);
        if old != new {
            let old: BTreeSet<_> = old.into_iter().collect();
            let new: BTreeSet<_> = new.into_iter().collect();
            let removed: Vec<_> = old.difference(&new).map(|(name, _)| name.clone()).collect();
            let added: Vec<_> = new.difference(&old).map(|(name, _)| name.clone()).collect();
            return Err(Error(format!(
                "restart required: command set changed (removed or changed: [{}], added or changed: [{}])",
                removed.join(", "),
                added.join(", ")
            )));
        }
        let transfer = keep_state
            && slot.faulted.is_none()
            && slot.loaded.can_transfer_state()
            && loaded.accepts_state();
        if transfer {
            let guest = |error: CallError| match error {
                CallError::Guest(error) | CallError::Fault(error) => error,
            };
            slot.loaded.refuel().map_err(guest)?;
            let state = slot.loaded.save_state().map_err(|error| {
                Error(format!(
                    "old version could not save state: {}",
                    guest(error).0
                ))
            })?;
            loaded.refuel().map_err(guest)?;
            loaded.load_state(&state).map_err(|error| {
                Error(format!(
                    "new version rejected the state: {}",
                    guest(error).0
                ))
            })?;
        }
        loaded.restore_logs(slot.loaded.take_logs());
        slot.loaded = loaded;
        slot.description = description;
        slot.manifest = manifest;
        slot.fingerprint = fingerprint;
        slot.faulted = None;
        slot.reloads += 1;
        Ok(json!({
            "id": id,
            "version": slot.manifest.version,
            "reloads": slot.reloads,
            "state_transferred": transfer,
        }))
    }

    /// Reload every active plugin whose manifest or module changed on disk.
    pub fn reload_changed(&self) -> Value {
        let mut reloaded = Vec::new();
        let mut failed = Vec::new();
        let mut unchanged = 0;
        for slot in self.slots() {
            let (id, dir, module, fingerprint) = match slot.try_lock() {
                Ok(slot) => (
                    slot.manifest.id.clone(),
                    slot.dir.clone(),
                    slot.manifest.module.clone(),
                    slot.fingerprint,
                ),
                Err(_) => continue,
            };
            let changed = std::fs::read(dir.join(MANIFEST_FILE))
                .and_then(|manifest| {
                    let module = Manifest::parse(&String::from_utf8_lossy(&manifest))
                        .map(|manifest| manifest.module)
                        .unwrap_or(module);
                    Ok(hash(&manifest, &std::fs::read(dir.join(module))?))
                })
                .map_or(true, |current| current != fingerprint);
            if !changed {
                unchanged += 1;
                continue;
            }
            match self.reload(&id) {
                Ok(result) => reloaded.push(result),
                Err(error) => failed.push(json!({"id": id, "error": error.0})),
            }
        }
        json!({"reloaded": reloaded, "failed": failed, "unchanged": unchanged})
    }
}

fn hash(manifest: &[u8], module: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    manifest.hash(&mut hasher);
    module.hash(&mut hasher);
    hasher.finish()
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let size = std::fs::metadata(path)
        .map_err(|error| Error(format!("cannot read {}: {error}", path.display())))?
        .len();
    if size > limit {
        return Err(Error(format!("{} exceeds {limit} bytes", path.display())));
    }
    std::fs::read(path).map_err(|error| Error(format!("cannot read {}: {error}", path.display())))
}

/// Compile, instantiate, describe and structurally verify one plugin.
fn prepare(
    engine: &WasmEngine,
    dir: &Path,
    manifest: &Manifest,
    contract_dirs: &[PathBuf],
) -> Result<(Loaded, crate::runtime::Description, u64)> {
    let manifest_bytes = read_limited(&dir.join(MANIFEST_FILE), 64 * 1024)?;
    let bytes = read_limited(&dir.join(&manifest.module), MAX_MODULE_BYTES)?;
    let module = compile(engine, &bytes)?;
    let mut loaded = Loaded::instantiate(engine, &module, manifest)?;
    let description =
        loaded
            .refuel()
            .and_then(|()| loaded.describe())
            .map_err(|error| match error {
                CallError::Guest(error) | CallError::Fault(error) => {
                    Error(format!("axiom_describe failed: {}", error.0))
                }
            })?;
    validate_description(&description)?;
    let capabilities = crate::manifest::Capabilities::parse(&manifest.capabilities)?;
    for panel in &description.panels {
        if let Some(context) = &panel.context {
            if !capabilities.allows(context, axiom_core::CommandAccess::Read) {
                return Err(Error(format!(
                    "panel {} reads {context}; add \"observe:{context}\" to the manifest capabilities",
                    panel.id
                )));
            }
        }
    }
    if let Some(role) = &manifest.role {
        Contract::find(contract_dirs, &role.name, role.revision)?.check_commands(&description)?;
    }
    Ok((loaded, description, hash(&manifest_bytes, &bytes)))
}

/// Plugin directories (sorted) with their parsed manifests.
pub fn discover(dir: &Path) -> Result<Vec<(PathBuf, Result<Manifest>)>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|error| Error(format!("cannot list {}: {error}", dir.display())))?;
    let mut found: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.join(MANIFEST_FILE).is_file())
        .collect();
    found.sort();
    if found.len() > MAX_PLUGINS {
        return Err(Error(format!("more than {MAX_PLUGINS} plugins")));
    }
    Ok(found
        .into_iter()
        .map(|path| {
            let manifest = Manifest::load(&path.join(MANIFEST_FILE));
            (path, manifest)
        })
        .collect())
}

struct Candidate {
    dir: PathBuf,
    manifest: Manifest,
}

fn install(
    engine: &mut Engine,
    registry: &Registry,
    candidate: &Candidate,
    tests: Option<&Factory>,
) -> Result<SlotRef> {
    let (loaded, description, fingerprint) = prepare(
        &registry.engine,
        &candidate.dir,
        &candidate.manifest,
        &registry.contract_dirs,
    )?;
    if let (Some(factory), Some(role)) = (tests, &candidate.manifest.role) {
        let contract = Contract::find(&registry.contract_dirs, &role.name, role.revision)?;
        contract.run_tests(|| {
            let mut fresh = factory()?;
            let host = WasmHost(Arc::new(Registry {
                engine: registry.engine.clone(),
                dir: registry.dir.clone(),
                contract_dirs: registry.contract_dirs.clone(),
                require_approval: false,
                slots: Mutex::default(),
                skipped: Mutex::default(),
            }));
            fresh.add(Management(host.clone()))?;
            install(&mut fresh, &host.0, candidate, None)?;
            Ok(fresh)
        })?;
    }
    let manifest = candidate.manifest.clone();
    let slot: SlotRef = Arc::new(Mutex::new(Slot {
        dir: candidate.dir.clone(),
        fingerprint,
        loaded,
        description,
        faulted: None,
        reloads: 0,
        manifest: manifest.clone(),
    }));
    let dependencies: Vec<&'static str> = manifest.requires.iter().map(|r| leak(r)).collect();
    engine.add(WasmPlugin {
        namespace: leak(manifest.namespace()),
        dependencies: Box::leak(dependencies.into_boxed_slice()),
        slot: slot.clone(),
    })?;
    registry
        .slots
        .lock()
        .map_err(|_| Error("plugin registry poisoned".into()))?
        .insert(manifest.id.clone(), slot.clone());
    Ok(slot)
}

/// Discover, verify and install every plugin in `options.dir` into `engine`.
/// Adds the `wasm` management plugin first. A plugin that fails any check is
/// reported as skipped and the engine keeps running without it.
pub fn load(engine: &mut Engine, options: LoadOptions) -> Result<LoadReport> {
    let registry = Arc::new(Registry {
        engine: wasm_engine(),
        dir: options.dir.clone(),
        contract_dirs: options.contract_dirs.clone(),
        require_approval: options.require_approval,
        slots: Mutex::default(),
        skipped: Mutex::default(),
    });
    let host = WasmHost(registry.clone());
    engine.add(Management(host.clone()))?;
    let mut skip = Vec::new();
    let config = match HostConfig::load(&options.dir) {
        Ok(config) => config,
        Err(error) => {
            registry
                .skipped
                .lock()
                .map_err(|_| Error("plugin registry poisoned".into()))?
                .push(skipped(&options.dir, None, error.0));
            return Ok(LoadReport {
                plugins: host.status(),
            });
        }
    };
    let mut candidates = Vec::new();
    let mut ids = BTreeMap::<String, usize>::new();
    for (dir, manifest) in discover(&options.dir)? {
        match manifest {
            Err(error) => skip.push(skipped(&dir, None, error.0)),
            Ok(manifest) if config.disabled.contains(&manifest.id) => skip.push(skipped(
                &dir,
                Some(&manifest),
                format!("disabled in {CONFIG_FILE}"),
            )),
            Ok(manifest) => {
                *ids.entry(manifest.id.clone()).or_default() += 1;
                candidates.push(Candidate { dir, manifest });
            }
        }
    }
    // Duplicate ids are ambiguous: skip every copy.
    let (mut candidates, duplicates): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| ids[&candidate.manifest.id] == 1);
    for candidate in duplicates {
        skip.push(skipped(
            &candidate.dir,
            Some(&candidate.manifest),
            "duplicate plugin id in the plugin directory".into(),
        ));
    }
    // One provider per namespace; ask the person to choose when ambiguous.
    let native: BTreeSet<String> = engine
        .inspect()
        .plugins
        .iter()
        .map(|name| name.to_string())
        .collect();
    let mut by_namespace = BTreeMap::<String, Vec<usize>>::new();
    for (index, candidate) in candidates.iter().enumerate() {
        by_namespace
            .entry(candidate.manifest.namespace().into())
            .or_default()
            .push(index);
    }
    let mut chosen = BTreeSet::new();
    for (namespace, indices) in &by_namespace {
        let reason = if native.contains(namespace) {
            Some(format!(
                "namespace {namespace} is already provided by a native plugin in this host"
            ))
        } else if indices.len() == 1 {
            chosen.insert(indices[0]);
            None
        } else if let Some(selected) = config.select.get(namespace) {
            match indices
                .iter()
                .find(|&&index| &candidates[index].manifest.id == selected)
            {
                Some(&index) => {
                    chosen.insert(index);
                    Some(format!("{selected} is selected for {namespace}"))
                }
                None => Some(format!(
                    "select.{namespace} names {selected}, which is not available"
                )),
            }
        } else {
            Some(format!(
                "{} plugins provide {namespace}; choose one with \"select\": {{\"{namespace}\": \"<id>\"}} in {CONFIG_FILE}",
                indices.len()
            ))
        };
        if let Some(reason) = reason {
            for &index in indices {
                if !chosen.contains(&index) {
                    let candidate = &candidates[index];
                    skip.push(skipped(
                        &candidate.dir,
                        Some(&candidate.manifest),
                        reason.clone(),
                    ));
                }
            }
        }
    }
    let mut index = 0;
    candidates.retain(|_| {
        index += 1;
        chosen.contains(&(index - 1))
    });
    // Approval.
    if options.require_approval {
        candidates.retain(|candidate| {
            let missing = config.unapproved(&candidate.manifest);
            if missing.is_empty() {
                return true;
            }
            skip.push(skipped(
                &candidate.dir,
                Some(&candidate.manifest),
                format!(
                    "capabilities need approval: {}; run `axiom plugin approve {} {}`",
                    missing.join(", "),
                    options.dir.display(),
                    candidate.manifest.id
                ),
            ));
            false
        });
    }
    // Dependency order among WASM plugins; natives are already present.
    let mut pending = candidates;
    let mut installed: BTreeSet<String> = native;
    loop {
        let ready = pending.iter().position(|candidate| {
            candidate
                .manifest
                .requires
                .iter()
                .all(|requirement| installed.contains(requirement))
        });
        let Some(position) = ready else { break };
        let candidate = pending.remove(position);
        match install(engine, &registry, &candidate, options.verify_with.as_ref()) {
            Ok(_) => {
                installed.insert(candidate.manifest.namespace().into());
            }
            Err(error) => skip.push(skipped(&candidate.dir, Some(&candidate.manifest), error.0)),
        }
    }
    for candidate in pending {
        let missing: Vec<_> = candidate
            .manifest
            .requires
            .iter()
            .filter(|requirement| !installed.contains(*requirement))
            .cloned()
            .collect();
        skip.push(skipped(
            &candidate.dir,
            Some(&candidate.manifest),
            format!("missing or cyclic requirements: {}", missing.join(", ")),
        ));
    }
    registry
        .skipped
        .lock()
        .map_err(|_| Error("plugin registry poisoned".into()))?
        .extend(skip);
    Ok(LoadReport {
        plugins: host.status(),
    })
}

/// Verify one plugin directory without installing it anywhere permanent:
/// manifest, imports, ABI, description, role contract and contract tests.
pub fn check(
    dir: &Path,
    contract_dirs: Vec<PathBuf>,
    factory: impl Fn() -> Result<Engine> + Send + Sync + 'static,
) -> Result<Value> {
    let manifest = Manifest::load(&dir.join(MANIFEST_FILE))?;
    let registry = Registry {
        engine: wasm_engine(),
        dir: dir.parent().map(Path::to_path_buf).unwrap_or_default(),
        contract_dirs,
        require_approval: false,
        slots: Mutex::default(),
        skipped: Mutex::default(),
    };
    let factory: Factory = Box::new(factory);
    let mut engine = factory()?;
    let scratch = WasmHost(Arc::new(Registry {
        engine: registry.engine.clone(),
        dir: registry.dir.clone(),
        contract_dirs: registry.contract_dirs.clone(),
        require_approval: false,
        slots: Mutex::default(),
        skipped: Mutex::default(),
    }));
    engine.add(Management(scratch))?;
    let candidate = Candidate {
        dir: dir.to_path_buf(),
        manifest: manifest.clone(),
    };
    let tests = match &manifest.role {
        Some(role) => Contract::find(&registry.contract_dirs, &role.name, role.revision)?
            .tests
            .len(),
        None => 0,
    };
    let slot = install(&mut engine, &registry, &candidate, Some(&factory))?;
    let status = match slot.lock() {
        Ok(slot) => slot_status(&slot),
        Err(_) => return Err(Error("plugin state is poisoned".into())),
    };
    Ok(json!({
        "valid": true,
        "plugin": status,
        "contract": manifest.role.as_ref().map(|role| format!("{}.v{}", role.name, role.revision)),
        "contract_tests_passed": tests,
    }))
}

/// Native `wasm` plugin: status, logs, reload and plugin data.
struct Management(WasmHost);

fn host(services: &Services) -> Result<WasmHost> {
    services
        .get::<WasmHost>()
        .cloned()
        .ok_or_else(|| Error("wasm host unavailable".into()))
}

fn id_input(input: &Value) -> Result<String> {
    input
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error("expected {\"id\": \"<plugin id>\"}".into()))
}

impl Plugin for Management {
    fn name(&self) -> &'static str {
        "wasm"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(self.0.clone())?;
        context.service(PluginData::default())?;
        let id_schema = json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false});
        let empty = json!({"type":"object","additionalProperties":false});
        context.read_command(
            "plugins",
            "List discovered WASM plugins with state (active, faulted, skipped), reasons, commands, panels and capabilities.",
            empty.clone(),
            json!({"type":"array"}),
            |services, _| {
                serde_json::to_value(host(services)?.status())
                    .map_err(|error| Error(error.to_string()))
            },
        )?;
        context.read_command(
            "panels",
            "List editor panels declared by active plugins. Render with <namespace>.ui_panel and send input with <namespace>.ui_event.",
            empty.clone(),
            json!({"type":"array"}),
            |services, _| {
                Ok(Value::Array(
                    host(services)?
                        .panels()
                        .into_iter()
                        .map(|(namespace, panel)| json!({"namespace": namespace, "id": panel.id, "title": panel.title}))
                        .collect(),
                ))
            },
        )?;
        context.read_command(
            "logs",
            "Recent log lines written by one plugin.",
            id_schema.clone(),
            json!({"type":"array","items":{"type":"string"}}),
            |services, input| Ok(json!(host(services)?.logs(&id_input(&input)?)?)),
        )?;
        context.command(
            "reload",
            "Hot-swap one plugin from disk without restarting. Keeps the old version if the new one fails; transfers state when both export save/load state.",
            id_schema,
            json!({"type":"object"}),
            |services, input| host(services)?.reload(&id_input(&input)?),
        )?;
        context.command(
            "restart",
            "Replace one plugin with a fresh instance from disk (no state transfer) and run its start hook, e.g. after opening a project.",
            json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false}),
            json!({"type":"object"}),
            |services, input| {
                let id = id_input(&input)?;
                host(services)?.restart(&id, services)
            },
        )?;
        context.command(
            "reload_changed",
            "Hot-swap every active plugin whose manifest or module changed on disk.",
            empty.clone(),
            json!({"type":"object"}),
            |services, _| Ok(host(services)?.reload_changed()),
        )?;
        context.read_command(
            "data_export",
            "All persistent plugin data blocks by plugin id, including blocks of plugins that are not installed.",
            empty,
            json!({"type":"object"}),
            |services, _| {
                serde_json::to_value(
                    &services
                        .get::<PluginData>()
                        .ok_or_else(|| Error("plugin data unavailable".into()))?
                        .blocks,
                )
                .map_err(|error| Error(error.to_string()))
            },
        )?;
        context.command(
            "data_import",
            "Replace all plugin data blocks, for example when opening a project.",
            json!({"type":"object","additionalProperties":{"type":"object","properties":{"schema":{"type":"integer","minimum":1},"value":{}},"required":["schema","value"]}}),
            json!({"type":"object"}),
            |services, input| {
                let blocks: BTreeMap<String, DataBlock> = serde_json::from_value(input)
                    .map_err(|error| Error(format!("invalid plugin data: {error}")))?;
                if blocks.keys().any(|id| !crate::manifest::valid_identifier(id))
                    || blocks.values().any(|block| block.schema == 0)
                {
                    return Err(Error("plugin data needs valid ids and positive schemas".into()));
                }
                let count = blocks.len();
                services
                    .get_mut::<PluginData>()
                    .ok_or_else(|| Error("plugin data unavailable".into()))?
                    .blocks = blocks;
                Ok(json!({"blocks": count}))
            },
        )
    }
}

/// Invoke a read command of an active plugin without going through the bus.
pub fn panel(engine: &Engine, namespace: &str, panel: &str) -> Result<Value> {
    engine.observe(&format!("{namespace}.ui_panel"), json!({"panel": panel}))
}

/// Send a UI event to a plugin panel.
pub fn panel_event(
    engine: &mut Engine,
    namespace: &str,
    panel: &str,
    action: &str,
    value: Value,
) -> Result<Value> {
    engine.invoke(
        &format!("{namespace}.ui_event"),
        json!({"panel": panel, "action": action, "value": value}),
    )
}
