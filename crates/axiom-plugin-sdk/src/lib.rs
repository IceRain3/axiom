//! Guest SDK for Axiom WASM plugins.
//!
//! ```ignore
//! use axiom_plugin_sdk::prelude::*;
//!
//! #[derive(Default)]
//! struct Counter { value: i64 }
//!
//! impl Plugin for Counter {
//!     fn describe() -> Description {
//!         Description::new()
//!             .command(Command::write("add").describe("Add to the counter."))
//!             .command(Command::read("value"))
//!     }
//!
//!     fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
//!         match name {
//!             "add" => { self.value += input.as_i64().unwrap_or(1); Ok(json!(self.value)) }
//!             "value" => Ok(json!(self.value)),
//!             _ => Err(PluginError::unknown_command(name)),
//!         }
//!     }
//! }
//!
//! axiom_plugin!(Counter);
//! ```
//!
//! Build with `cargo build --release --target wasm32-unknown-unknown`, or
//! `axiom plugin build <crate-dir>`. Outside wasm32 the host functions return
//! `host_unavailable`, so plugin logic can be unit-tested natively.

pub mod form;
pub mod host;
pub mod ui;

#[doc(hidden)]
pub mod abi;

use serde::{Deserialize, Serialize};
pub use serde_json::{self, json, Value};

/// Guest ABI revision implemented by this SDK.
pub const ABI_VERSION: i32 = 1;

/// Structured error returned to the engine as `{"error": {code, message}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginError {
    pub code: String,
    pub message: String,
}

impl PluginError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    /// Invalid input; tell the caller what to send instead.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }

    pub fn unknown_command(name: &str) -> Self {
        Self::new("unknown_command", format!("no command {name}"))
    }
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PluginError {}

pub type PluginResult<T = Value> = Result<T, PluginError>;

/// Read or write access, mirroring engine command access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}

/// One command exposed under the plugin namespace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub access: Access,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl Command {
    /// A command that may change plugin or engine state. Write commands may
    /// call engine commands allowed by the manifest capabilities.
    pub fn write(name: &str) -> Self {
        Self::new(name, Access::Write)
    }

    /// An observation. Read commands must not change state and cannot call
    /// the engine; they answer from the plugin's own state.
    pub fn read(name: &str) -> Self {
        Self::new(name, Access::Read)
    }

    fn new(name: &str, access: Access) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            access,
            input_schema: json!({}),
            output_schema: json!({}),
        }
    }

    pub fn describe(mut self, description: &str) -> Self {
        self.description = description.into();
        self
    }

    /// JSON Schema of the input; agents read it through `describe`.
    pub fn input(mut self, schema: Value) -> Self {
        self.input_schema = schema;
        self
    }

    pub fn output(mut self, schema: Value) -> Self {
        self.output_schema = schema;
        self
    }
}

/// An editor panel rendered from `ui_panel` and driven by `ui_event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelInfo {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Opens in its own OS window from a menu item (see
    /// [`MenuEntry::opens`]) instead of being a dock tab listed in «Окно».
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub window: bool,
}

/// An editor menu item (see [`Description::menu`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuEntry {
    pub menu: String,
    pub label: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context: bool,
    /// A window panel of this plugin that the item opens (no action runs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// Position among plugin items of the menu: lower first (default 0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: i32,
    /// Icon shown next to the item where the editor shows icons (Add
    /// Component lists the component's Inspector icon), e.g. "rigidbody".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

impl MenuEntry {
    /// An item labelled `label` in the editor menu `menu` ("Правка", or a
    /// new top-level menu) that runs `action`.
    pub fn new(menu: &str, label: &str, action: &str) -> Self {
        Self {
            menu: menu.into(),
            label: label.into(),
            action: action.into(),
            shortcut: None,
            context: false,
            opens: None,
            order: 0,
            icon: None,
        }
    }

    /// An item that opens the window panel `panel` of this plugin
    /// (declared with [`Description::window_with_context`]).
    pub fn opens(menu: &str, label: &str, panel: &str) -> Self {
        Self {
            opens: Some(panel.into()),
            ..Self::new(menu, label, "")
        }
    }

    /// Position among plugin items of the menu: lower first.
    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Keyboard shortcut such as "Ctrl+D" or "Ctrl+Shift+V".
    pub fn shortcut(mut self, shortcut: &str) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Icon of the item (the same names as Inspector component icons).
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Also show the item in object context menus (Hierarchy, Scene).
    pub fn in_context_menu(mut self) -> Self {
        self.context = true;
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Description {
    pub commands: Vec<Command>,
    pub panels: Vec<PanelInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<MenuEntry>,
}

impl Description {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn command(mut self, command: Command) -> Self {
        self.commands.push(command);
        self
    }

    /// Declare an editor menu item. Also adds the write command `menu`
    /// once; the editor calls it with `{"action": ...}`.
    pub fn menu(mut self, entry: MenuEntry) -> Self {
        if entry.opens.is_none() && !self.commands.iter().any(|command| command.name == "menu") {
            self.commands.push(
                Command::write("menu")
                    .describe("Run an editor menu action. `clipboard` is the pasted text when a paste shortcut ran it; an output `clipboard` string is put on the system clipboard.")
                    .input(json!({"type":"object","properties":{"action":{"type":"string"},"clipboard":{"type":"string"}},"required":["action"]})),
            );
        }
        self.menus.push(entry);
        self
    }

    /// Declare an editor panel. Also adds the required `ui_panel` (read)
    /// and `ui_event` (write) commands once.
    pub fn panel(mut self, id: &str, title: &str) -> Self {
        if self.panels.is_empty() {
            self.commands.push(
                Command::read("ui_panel")
                    .describe("Render a panel as a declarative UI tree.")
                    .input(json!({"type":"object","properties":{"panel":{"type":"string"}},"required":["panel"]})),
            );
            self.commands.push(
                Command::write("ui_event")
                    .describe("Apply a UI action from a panel.")
                    .input(json!({"type":"object","properties":{"panel":{"type":"string"},"action":{"type":"string"},"value":{}},"required":["panel","action"]})),
            );
        }
        self.panels.push(PanelInfo {
            id: id.into(),
            title: title.into(),
            context: None,
            window: false,
        });
        self
    }

    /// Like [`Description::panel`], with a read command (such as
    /// `project_session.lighting`) whose result the host passes to
    /// `ui_panel` as `context`. The manifest must allow observing it.
    pub fn panel_with_context(self, id: &str, title: &str, context: &str) -> Self {
        let mut description = self.panel(id, title);
        if let Some(panel) = description.panels.last_mut() {
            panel.context = Some(context.into());
        }
        description
    }

    /// Like [`Description::panel_with_context`], for a panel shown in its
    /// own OS window (like Settings) and opened by a menu item made with
    /// [`MenuEntry::opens`]; it is not listed in «Окно».
    pub fn window_with_context(self, id: &str, title: &str, context: &str) -> Self {
        let mut description = self.panel_with_context(id, title, context);
        if let Some(panel) = description.panels.last_mut() {
            panel.window = true;
        }
        description
    }
}

/// A UI event sent by the editor to `ui_event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiEvent {
    pub panel: String,
    pub action: String,
    #[serde(default)]
    pub value: Value,
}

/// Implemented by the plugin type passed to [`axiom_plugin!`]. One instance
/// lives for the lifetime of the module; the engine never calls it
/// concurrently or reentrantly.
pub trait Plugin: Default + 'static {
    fn describe() -> Description;

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult;

    fn on_start(&mut self) -> PluginResult<()> {
        Ok(())
    }

    /// Every fixed step, when implemented (the host stops calling the default).
    fn on_fixed(&mut self, _tick: u64) -> PluginResult<()> {
        Err(PluginError::new(abi::UNUSED, ""))
    }

    /// Every frame, when implemented (the host stops calling the default).
    fn on_frame(&mut self, _frame: u64, _delta_seconds: f64) -> PluginResult<()> {
        Err(PluginError::new(abi::UNUSED, ""))
    }

    fn on_stop(&mut self) -> PluginResult<()> {
        Ok(())
    }

    /// Bytes handed to the next version on hot reload.
    fn save_state(&self) -> Vec<u8> {
        Vec::new()
    }

    /// Receive bytes from the previous version on hot reload. Empty when the
    /// previous version saved nothing.
    fn load_state(&mut self, _state: &[u8]) -> PluginResult<()> {
        Ok(())
    }
}

/// Helper for plugins with serde state: JSON save/load in one line each.
pub fn save_json<T: Serialize>(state: &T) -> Vec<u8> {
    serde_json::to_vec(state).unwrap_or_default()
}

pub fn load_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> PluginResult<Option<T>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(bytes)
        .map(Some)
        .map_err(|error| PluginError::new("invalid_state", error.to_string()))
}

/// Parse a typed input, turning serde errors into `invalid_input`.
pub fn parse<T: for<'de> Deserialize<'de>>(input: Value) -> PluginResult<T> {
    serde_json::from_value(input).map_err(|error| PluginError::invalid(error.to_string()))
}

/// Export the ABI for a plugin type.
#[macro_export]
macro_rules! axiom_plugin {
    ($plugin:ty) => {
        thread_local! {
            static AXIOM_PLUGIN: ::std::cell::RefCell<Option<$plugin>> =
                const { ::std::cell::RefCell::new(None) };
        }

        fn axiom_with<R>(f: impl FnOnce(&mut $plugin) -> R) -> R {
            AXIOM_PLUGIN.with(|cell| {
                let mut slot = cell.borrow_mut();
                f(slot.get_or_insert_with(<$plugin as ::core::default::Default>::default))
            })
        }

        #[no_mangle]
        pub extern "C" fn axiom_abi() -> i32 {
            $crate::ABI_VERSION
        }

        #[no_mangle]
        pub extern "C" fn axiom_alloc(len: i32) -> i32 {
            $crate::abi::alloc(len)
        }

        #[no_mangle]
        pub extern "C" fn axiom_describe() -> i64 {
            $crate::abi::describe(<$plugin as $crate::Plugin>::describe())
        }

        #[no_mangle]
        pub extern "C" fn axiom_invoke(np: i32, nl: i32, ip: i32, il: i32) -> i64 {
            let (name, input) = $crate::abi::take_call(np, nl, ip, il);
            let result = match (name, input) {
                (Ok(name), Ok(input)) => {
                    axiom_with(|plugin| $crate::Plugin::invoke(plugin, &name, input))
                }
                (Err(error), _) | (_, Err(error)) => Err(error),
            };
            $crate::abi::envelope(result)
        }

        #[no_mangle]
        pub extern "C" fn axiom_on_start() -> i64 {
            $crate::abi::status(axiom_with(|plugin| $crate::Plugin::on_start(plugin)))
        }

        #[no_mangle]
        pub extern "C" fn axiom_on_fixed(tick: i64) -> i64 {
            $crate::abi::status(axiom_with(|plugin| {
                $crate::Plugin::on_fixed(plugin, tick as u64)
            }))
        }

        #[no_mangle]
        pub extern "C" fn axiom_on_frame(frame: i64, delta: f64) -> i64 {
            $crate::abi::status(axiom_with(|plugin| {
                $crate::Plugin::on_frame(plugin, frame as u64, delta)
            }))
        }

        #[no_mangle]
        pub extern "C" fn axiom_on_stop() -> i64 {
            $crate::abi::status(axiom_with(|plugin| $crate::Plugin::on_stop(plugin)))
        }

        #[no_mangle]
        pub extern "C" fn axiom_save_state() -> i64 {
            $crate::abi::bytes(axiom_with(|plugin| $crate::Plugin::save_state(plugin)))
        }

        #[no_mangle]
        pub extern "C" fn axiom_load_state(ptr: i32, len: i32) -> i64 {
            let state = $crate::abi::take_bytes(ptr, len);
            $crate::abi::status(axiom_with(|plugin| {
                $crate::Plugin::load_state(plugin, &state)
            }))
        }
    };
}

pub mod prelude {
    pub use crate::form::{self, Field};
    pub use crate::host::{self, log};
    pub use crate::ui::{
        self, AssetItem, AssetView, Assets, Crumb, Edge, GraphNode, MenuItem, Tree, TreeRow, Ui,
    };
    pub use crate::{
        axiom_plugin, json, load_json, parse, save_json, serde_json, Access, Command, Description,
        MenuEntry, Plugin, PluginError, PluginResult, UiEvent, Value,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_add_ui_commands_once() {
        let description = Description::new()
            .command(Command::write("go"))
            .panel("a", "A")
            .panel("b", "B");
        let names: Vec<_> = description
            .commands
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["go", "ui_panel", "ui_event"]);
        let json = serde_json::to_value(&description).unwrap();
        assert_eq!(json["commands"][1]["access"], "read");
        assert_eq!(json["panels"][1]["title"], "B");
    }

    #[test]
    fn state_helpers_round_trip() {
        let bytes = save_json(&json!({"x": 1}));
        assert_eq!(load_json::<Value>(&bytes).unwrap(), Some(json!({"x": 1})));
        assert_eq!(load_json::<Value>(&[]).unwrap(), None);
        assert!(load_json::<Value>(b"{").is_err());
        assert_eq!(parse::<u8>(json!("x")).unwrap_err().code, "invalid_input");
    }
}
