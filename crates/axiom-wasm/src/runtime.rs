//! Sandboxed module instances and the guest ABI (revision 1).
//!
//! Guest exports: `memory`, `axiom_abi() -> i32`, `axiom_alloc(len) -> ptr`,
//! `axiom_describe() -> packed`, `axiom_invoke(name_ptr, name_len, input_ptr,
//! input_len) -> packed`; optional `axiom_on_start() -> i64`,
//! `axiom_on_fixed(tick: i64) -> i64`, `axiom_on_frame(frame: i64, dt: f64)
//! -> i64`, `axiom_on_stop() -> i64`, `axiom_save_state() -> packed`,
//! `axiom_load_state(ptr, len) -> i64`. Packed values are `ptr << 32 | len`
//! of a guest-owned buffer that stays valid until the next entry call.
//! Hooks return 0 on success or a packed JSON error envelope.
//!
//! Host imports (module "axiom"): `call`, `result`, `log`, `data_get`,
//! `data_set`. There is no file, clock, network or process access.
use crate::manifest::{Capabilities, Manifest, ABI_VERSION};
use axiom_core::{CommandAccess, Error, Result, Services};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use wasmi::{
    Caller, Config, Engine as WasmEngine, Extern, Instance, Linker, Memory, Module, Store,
    StoreLimits, StoreLimitsBuilder, TypedFunc,
};

/// Largest message exchanged across the boundary in either direction.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_LOG_LINES: usize = 128;
const MAX_LOG_LINE: usize = 2048;
const HOST_IMPORTS: [&str; 5] = ["call", "result", "log", "data_get", "data_set"];

fn wasm_engine() -> WasmEngine {
    let mut config = Config::default();
    config.consume_fuel(true);
    WasmEngine::new(&config)
}

/// Persistent per-plugin data block, kept even when the plugin is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataBlock {
    pub schema: u32,
    pub value: Value,
}

/// Engine service holding all plugin data blocks by plugin id.
#[derive(Debug, Default)]
pub struct PluginData {
    pub blocks: BTreeMap<String, DataBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GuestCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub access: CommandAccess,
    #[serde(default = "any_schema")]
    pub input_schema: Value,
    #[serde(default = "any_schema")]
    pub output_schema: Value,
}

fn any_schema() -> Value {
    json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub id: String,
    pub title: String,
    /// Read command whose result the host passes to `ui_panel` as
    /// `context` (panels cannot call the engine themselves). The plugin's
    /// capabilities must allow observing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Shown in its own OS window, opened by a menu entry with `opens`,
    /// instead of a dock tab listed in «Окно».
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub window: bool,
}

/// An editor menu item: the host shows it under `menu` (an existing menu
/// such as "Правка", or a new top-level one), binds `shortcut`, optionally
/// repeats it in object context menus, and calls the plugin's write command
/// `menu` with `{action}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MenuEntry {
    pub menu: String,
    pub label: String,
    pub action: String,
    /// "Ctrl+D", "Ctrl+Shift+V", "F2", "Delete"…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// Also listed in the object context menu (Hierarchy, Scene).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context: bool,
    /// Instead of running `action` (then empty), open this window panel of
    /// the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// Position among the plugin items of the menu, lower first.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: i32,
    /// Icon next to the item where the editor shows icons (Add Component).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Description {
    #[serde(default)]
    pub commands: Vec<GuestCommand>,
    #[serde(default)]
    pub panels: Vec<Panel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<MenuEntry>,
}

/// Failure of an entry call. Guest errors are ordinary command failures;
/// faults (traps, fuel exhaustion, ABI violations) leave the instance in an
/// unknown state and disable it until reload.
#[derive(Debug)]
pub(crate) enum CallError {
    Guest(Error),
    Fault(Error),
}

impl From<wasmi::Error> for CallError {
    fn from(error: wasmi::Error) -> Self {
        let message = match error.as_trap_code() {
            Some(wasmi::TrapCode::OutOfFuel) => {
                "fuel exhausted (raise limits.fuel or reduce work per call)".to_string()
            }
            _ => error.to_string(),
        };
        Self::Fault(Error(format!("trap: {message}")))
    }
}

fn fault(message: impl Into<String>) -> CallError {
    CallError::Fault(Error(message.into()))
}

pub(crate) type CallResult<T> = std::result::Result<T, CallError>;

pub(crate) struct HostState {
    pub services: Option<Services>,
    pub plugin: String,
    pub capabilities: Capabilities,
    pub data_schema: u32,
    pub pending: Vec<u8>,
    pub logs: VecDeque<String>,
    limits: StoreLimits,
}

impl HostState {
    fn log(&mut self, line: String) {
        if self.logs.len() >= MAX_LOG_LINES {
            self.logs.pop_front();
        }
        self.logs.push_back(line);
    }
}

fn envelope_error(code: &str, message: impl Into<String>) -> Value {
    json!({"error": {"code": code, "message": message.into()}})
}

fn host_call(state: &mut HostState, name: &str, input: Value) -> Value {
    let plugin = state.plugin.clone();
    let Some(services) = state.services.as_mut() else {
        return envelope_error(
            "host_unavailable",
            "engine access is unavailable in read commands, UI panels and state transfer",
        );
    };
    let info = match services.describe(name) {
        Ok(info) => info,
        Err(error) => return envelope_error("unknown_command", error.0),
    };
    if !state.capabilities.allows(name, info.access) {
        let needed = match info.access {
            CommandAccess::Read => "observe",
            CommandAccess::Write => "call",
        };
        return envelope_error(
            "capability_denied",
            format!("plugin {plugin} may not use {name}; add \"{needed}:{name}\" to its manifest capabilities and approve it"),
        );
    }
    let result = match info.access {
        CommandAccess::Read => services.observe(name, input),
        CommandAccess::Write => services.call(name, input),
    };
    match result {
        Ok(value) => json!({"ok": value}),
        Err(error) => envelope_error("command_failed", error.0),
    }
}

fn host_data_get(state: &mut HostState) -> Value {
    if !state.capabilities.data() {
        return envelope_error("capability_denied", "add \"data\" to manifest capabilities");
    }
    let Some(services) = state.services.as_ref() else {
        return envelope_error("host_unavailable", "data is unavailable in read commands");
    };
    let block = services
        .get::<PluginData>()
        .and_then(|data| data.blocks.get(&state.plugin))
        .cloned();
    json!({"ok": block})
}

fn host_data_set(state: &mut HostState, value: Value) -> Value {
    if !state.capabilities.data() {
        return envelope_error("capability_denied", "add \"data\" to manifest capabilities");
    }
    let schema = state.data_schema;
    let plugin = state.plugin.clone();
    let Some(data) = state
        .services
        .as_mut()
        .and_then(|services| services.get_mut::<PluginData>())
    else {
        return envelope_error("host_unavailable", "data is unavailable in read commands");
    };
    data.blocks.insert(plugin, DataBlock { schema, value });
    json!({"ok": null})
}

fn guest_memory(caller: &Caller<'_, HostState>) -> std::result::Result<Memory, wasmi::Error> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| wasmi::Error::new("guest does not export memory"))
}

fn read_guest(
    caller: &Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> std::result::Result<Vec<u8>, wasmi::Error> {
    if ptr < 0 || len < 0 || len as usize > MAX_MESSAGE_BYTES {
        return Err(wasmi::Error::new("invalid guest buffer"));
    }
    let mut buffer = vec![0; len as usize];
    guest_memory(caller)?
        .read(caller, ptr as usize, &mut buffer)
        .map_err(|_| wasmi::Error::new("guest buffer out of bounds"))?;
    Ok(buffer)
}

fn read_json(
    caller: &Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> std::result::Result<Value, wasmi::Error> {
    let bytes = read_guest(caller, ptr, len)?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| wasmi::Error::new("guest sent invalid JSON"))
}

fn set_pending(state: &mut HostState, value: &Value) -> i32 {
    let mut bytes = serde_json::to_vec(value).unwrap_or_default();
    if bytes.len() > MAX_MESSAGE_BYTES {
        bytes = serde_json::to_vec(&envelope_error(
            "too_large",
            "response exceeds the message limit",
        ))
        .unwrap_or_default();
    }
    let len = bytes.len() as i32;
    state.pending = bytes;
    len
}

fn linker(engine: &WasmEngine) -> Result<Linker<HostState>> {
    let mut linker = Linker::new(engine);
    let error = |error: wasmi::errors::LinkerError| Error(error.to_string());
    linker
        .func_wrap(
            "axiom",
            "call",
            |mut caller: Caller<'_, HostState>, np: i32, nl: i32, ip: i32, il: i32| {
                let name = String::from_utf8(read_guest(&caller, np, nl)?)
                    .map_err(|_| wasmi::Error::new("command name is not UTF-8"))?;
                let input = read_json(&caller, ip, il)?;
                let response = host_call(caller.data_mut(), &name, input);
                Ok(set_pending(caller.data_mut(), &response))
            },
        )
        .map_err(error)?;
    linker
        .func_wrap(
            "axiom",
            "result",
            |mut caller: Caller<'_, HostState>, ptr: i32| {
                let bytes = std::mem::take(&mut caller.data_mut().pending);
                if ptr < 0 {
                    return Err(wasmi::Error::new("invalid result buffer"));
                }
                guest_memory(&caller)?
                    .write(&mut caller, ptr as usize, &bytes)
                    .map_err(|_| wasmi::Error::new("result buffer out of bounds"))?;
                Ok(bytes.len() as i32)
            },
        )
        .map_err(error)?;
    linker
        .func_wrap(
            "axiom",
            "log",
            |mut caller: Caller<'_, HostState>, level: i32, ptr: i32, len: i32| {
                let bytes = read_guest(&caller, ptr, len.min(MAX_LOG_LINE as i32))?;
                let level = match level {
                    0 => "error",
                    1 => "warn",
                    2 => "info",
                    _ => "debug",
                };
                let text = String::from_utf8_lossy(&bytes);
                let line = format!("[{level}] {text}");
                caller.data_mut().log(line);
                Ok(())
            },
        )
        .map_err(error)?;
    linker
        .func_wrap("axiom", "data_get", |mut caller: Caller<'_, HostState>| {
            let response = host_data_get(caller.data_mut());
            Ok(set_pending(caller.data_mut(), &response))
        })
        .map_err(error)?;
    linker
        .func_wrap(
            "axiom",
            "data_set",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                let value = read_json(&caller, ptr, len)?;
                let response = host_data_set(caller.data_mut(), value);
                Ok(set_pending(caller.data_mut(), &response))
            },
        )
        .map_err(error)?;
    Ok(linker)
}

/// A module that was translated, for all instances of it. Each has an engine
/// of its own: an engine keeps what it ever translated until it is dropped.
#[derive(Clone)]
pub(crate) struct Compiled {
    engine: WasmEngine,
    module: Module,
    bytes: std::sync::Arc<[u8]>,
}

impl Compiled {
    /// `known` when it was made from the same bytes, else another one.
    pub fn of(known: Option<&Self>, bytes: &[u8]) -> Result<Self> {
        if let Some(known) = known.filter(|known| *known.bytes == *bytes) {
            return Ok(known.clone());
        }
        let engine = wasm_engine();
        Ok(Self {
            module: compile(&engine, bytes)?,
            engine,
            bytes: bytes.into(),
        })
    }
}

/// Compile a module and reject any import outside the host ABI.
fn compile(engine: &WasmEngine, bytes: &[u8]) -> Result<Module> {
    let module =
        Module::new(engine, bytes).map_err(|error| Error(format!("invalid module: {error}")))?;
    for import in module.imports() {
        if import.module() != "axiom" || !HOST_IMPORTS.contains(&import.name()) {
            return Err(Error(format!(
                "forbidden import {}.{}; plugins may only import axiom.{{{}}}",
                import.module(),
                import.name(),
                HOST_IMPORTS.join(",")
            )));
        }
    }
    Ok(module)
}

pub(crate) struct Hooks {
    pub start: Option<TypedFunc<(), i64>>,
    pub fixed: Option<TypedFunc<i64, i64>>,
    pub frame: Option<TypedFunc<(i64, f64), i64>>,
    pub stop: Option<TypedFunc<(), i64>>,
}

/// One live sandboxed instance with its own store, memory and fuel budget.
pub(crate) struct Loaded {
    pub store: Store<HostState>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    describe: TypedFunc<(), i64>,
    invoke: TypedFunc<(i32, i32, i32, i32), i64>,
    pub hooks: Hooks,
    save_state: Option<TypedFunc<(), i64>>,
    load_state: Option<TypedFunc<(i32, i32), i64>>,
    fuel: u64,
    compiled: Compiled,
    /// Changes whenever the plugin's own state may have (never repeats, not
    /// even after a reload), so results of its read commands can be kept.
    pub version: u64,
}

/// Status of a lifecycle hook the plugin does not implement.
const HOOK_UNUSED: i64 = -1;

fn next_version() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn optional<P: wasmi::WasmParams, R: wasmi::WasmResults>(
    instance: &Instance,
    store: &Store<HostState>,
    name: &str,
) -> Result<Option<TypedFunc<P, R>>> {
    if instance.get_export(store, name).is_none() {
        return Ok(None);
    }
    instance
        .get_typed_func(store, name)
        .map(Some)
        .map_err(|error| Error(format!("export {name} has the wrong signature: {error}")))
}

fn required<P: wasmi::WasmParams, R: wasmi::WasmResults>(
    instance: &Instance,
    store: &Store<HostState>,
    name: &str,
) -> Result<TypedFunc<P, R>> {
    optional(instance, store, name)?.ok_or_else(|| Error(format!("missing required export {name}")))
}

impl Loaded {
    pub fn instantiate(compiled: Compiled, manifest: &Manifest) -> Result<Self> {
        let Compiled { engine, module, .. } = &compiled;
        let limits = StoreLimitsBuilder::new()
            .memory_size(manifest.memory_bytes())
            .instances(1)
            .memories(1)
            .tables(4)
            .table_elements(100_000)
            .build();
        let state = HostState {
            services: None,
            plugin: manifest.id.clone(),
            capabilities: Capabilities::parse(&manifest.capabilities)?,
            data_schema: manifest.data_schema,
            pending: Vec::new(),
            logs: VecDeque::new(),
            limits,
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.limits);
        let fuel = manifest.fuel();
        store
            .set_fuel(fuel)
            .map_err(|error| Error(error.to_string()))?;
        let instance = linker(engine)?
            .instantiate_and_start(&mut store, module)
            .map_err(|error| Error(format!("instantiation failed: {error}")))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| Error("missing required export memory".into()))?;
        let abi: TypedFunc<(), i32> = required(&instance, &store, "axiom_abi")?;
        let version = abi
            .call(&mut store, ())
            .map_err(|error| Error(format!("axiom_abi failed: {error}")))?;
        if version != ABI_VERSION as i32 {
            return Err(Error(format!(
                "module reports abi {version}; this host implements {ABI_VERSION}"
            )));
        }
        Ok(Self {
            alloc: required(&instance, &store, "axiom_alloc")?,
            describe: required(&instance, &store, "axiom_describe")?,
            invoke: required(&instance, &store, "axiom_invoke")?,
            hooks: Hooks {
                start: optional(&instance, &store, "axiom_on_start")?,
                fixed: optional(&instance, &store, "axiom_on_fixed")?,
                frame: optional(&instance, &store, "axiom_on_frame")?,
                stop: optional(&instance, &store, "axiom_on_stop")?,
            },
            save_state: optional(&instance, &store, "axiom_save_state")?,
            load_state: optional(&instance, &store, "axiom_load_state")?,
            memory,
            store,
            fuel,
            version: next_version(),
            compiled,
        })
    }

    /// What it is an instance of.
    pub fn compiled(&self) -> &Compiled {
        &self.compiled
    }

    /// The plugin's state may have changed.
    pub fn changed(&mut self) {
        self.version = next_version();
    }

    /// Refill fuel before each top-level entry call.
    pub fn refuel(&mut self) -> CallResult<()> {
        self.store
            .set_fuel(self.fuel)
            .map_err(|error| fault(error.to_string()))
    }

    fn write(&mut self, bytes: &[u8]) -> CallResult<(i32, i32)> {
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(CallError::Guest(Error("message exceeds 1 MiB".into())));
        }
        if bytes.is_empty() {
            return Ok((0, 0));
        }
        let ptr = self.alloc.call(&mut self.store, bytes.len() as i32)?;
        if ptr <= 0 {
            return Err(fault("axiom_alloc returned an invalid pointer"));
        }
        self.memory
            .write(&mut self.store, ptr as usize, bytes)
            .map_err(|_| fault("axiom_alloc returned an out-of-bounds buffer"))?;
        Ok((ptr, bytes.len() as i32))
    }

    fn read(&self, packed: i64) -> CallResult<Vec<u8>> {
        let ptr = (packed as u64 >> 32) as usize;
        let len = (packed as u64 & 0xffff_ffff) as usize;
        if len > MAX_MESSAGE_BYTES {
            return Err(fault("guest response exceeds 1 MiB"));
        }
        let mut buffer = vec![0; len];
        self.memory
            .read(&self.store, ptr, &mut buffer)
            .map_err(|_| fault("guest response out of bounds"))?;
        Ok(buffer)
    }

    fn read_json(&self, packed: i64) -> CallResult<Value> {
        serde_json::from_slice(&self.read(packed)?)
            .map_err(|error| fault(format!("guest returned invalid JSON: {error}")))
    }

    fn envelope(&self, packed: i64) -> CallResult<Value> {
        let value = self.read_json(packed)?;
        if let Some(ok) = value.get("ok") {
            return Ok(ok.clone());
        }
        if let Some(error) = value.get("error") {
            let code = error.get("code").and_then(Value::as_str).unwrap_or("error");
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("plugin reported an error");
            return Err(CallError::Guest(Error(format!("{code}: {message}"))));
        }
        Err(fault(
            "guest response must be {\"ok\":..} or {\"error\":..}",
        ))
    }

    fn status(&self, packed: i64) -> CallResult<()> {
        if packed == 0 {
            Ok(())
        } else {
            self.envelope(packed).map(|_| ())
        }
    }

    pub fn describe(&mut self) -> CallResult<Description> {
        let packed = self.describe.call(&mut self.store, ())?;
        let value = self.read_json(packed)?;
        serde_json::from_value(value)
            .map_err(|error| fault(format!("invalid description: {error}")))
    }

    pub fn invoke(&mut self, name: &str, input: &Value) -> CallResult<Value> {
        let input = serde_json::to_vec(input).map_err(|error| fault(error.to_string()))?;
        let (np, nl) = self.write(name.as_bytes())?;
        let (ip, il) = self.write(&input)?;
        let packed = self.invoke.call(&mut self.store, (np, nl, ip, il))?;
        self.envelope(packed)
    }

    pub fn start(&mut self) -> CallResult<()> {
        match self.hooks.start {
            Some(hook) => {
                self.changed();
                let packed = hook.call(&mut self.store, ())?;
                self.status(packed)
            }
            None => Ok(()),
        }
    }

    pub fn fixed(&mut self, tick: u64) -> CallResult<()> {
        match self.hooks.fixed {
            Some(hook) => {
                let packed = hook.call(&mut self.store, tick as i64)?;
                if packed == HOOK_UNUSED {
                    self.hooks.fixed = None;
                    return Ok(());
                }
                self.changed();
                self.status(packed)
            }
            None => Ok(()),
        }
    }

    pub fn frame(&mut self, frame: u64, delta: f64) -> CallResult<()> {
        match self.hooks.frame {
            Some(hook) => {
                let packed = hook.call(&mut self.store, (frame as i64, delta))?;
                if packed == HOOK_UNUSED {
                    self.hooks.frame = None;
                    return Ok(());
                }
                self.changed();
                self.status(packed)
            }
            None => Ok(()),
        }
    }

    pub fn stop(&mut self) -> CallResult<()> {
        match self.hooks.stop {
            Some(hook) => {
                self.changed();
                let packed = hook.call(&mut self.store, ())?;
                self.status(packed)
            }
            None => Ok(()),
        }
    }

    pub fn can_transfer_state(&self) -> bool {
        self.save_state.is_some()
    }

    pub fn accepts_state(&self) -> bool {
        self.load_state.is_some()
    }

    pub fn save_state(&mut self) -> CallResult<Vec<u8>> {
        let hook = self
            .save_state
            .ok_or_else(|| CallError::Guest(Error("no axiom_save_state".into())))?;
        let packed = hook.call(&mut self.store, ())?;
        self.read(packed)
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> CallResult<()> {
        self.changed();
        let hook = self
            .load_state
            .ok_or_else(|| CallError::Guest(Error("no axiom_load_state".into())))?;
        let (ptr, len) = self.write(bytes)?;
        let packed = hook.call(&mut self.store, (ptr, len))?;
        self.status(packed)
    }

    pub fn logs(&self) -> &VecDeque<String> {
        &self.store.data().logs
    }

    pub fn take_logs(&mut self) -> VecDeque<String> {
        std::mem::take(&mut self.store.data_mut().logs)
    }

    pub fn restore_logs(&mut self, logs: VecDeque<String>) {
        let current = std::mem::replace(&mut self.store.data_mut().logs, logs);
        for line in current {
            self.store.data_mut().log(line);
        }
    }
}
