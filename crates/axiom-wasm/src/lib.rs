//! Sandboxed WebAssembly plugins for Axiom.
//!
//! A plugin is a directory with `axiom-plugin.json` and a `.wasm` module.
//! [`load`] discovers plugins, checks approval, role selection and role
//! contracts, and installs each one as an ordinary engine plugin: its
//! commands appear in `inspect`, the harness and the editor exactly like
//! native commands. Plugins run in a wasmi sandbox with no file, clock,
//! network or process access, a per-call fuel budget, a memory ceiling and
//! an explicit capability allowlist for engine commands. The `wasm`
//! management plugin lists plugins, reports why any were skipped and
//! hot-swaps changed modules without restarting the engine.
//!
//! See docs/wasm-plugins.md for the manifest, ABI and contract formats.
#![forbid(unsafe_code)]

mod contract;
mod host;
mod manifest;
mod plugin;
mod runtime;

pub use contract::{contract_file, Contract, ContractCommand, ContractTest, Expect, Step};
pub use host::{
    approve, check, discover, load, panel, panel_event, HostConfig, LoadOptions, LoadReport,
    PluginStatus, State, WasmHost, CONFIG_FILE,
};
pub use manifest::{
    Capabilities, Limits, Manifest, RoleRef, ABI_VERSION, DEFAULT_FUEL, DEFAULT_MEMORY_MB,
    MANIFEST_FILE, MAX_FUEL, MAX_MEMORY_MB,
};
pub use runtime::{
    DataBlock, Description, GuestCommand, MenuEntry, Panel, PluginData, MAX_MESSAGE_BYTES,
};
