//! Adapter that registers a sandboxed module as an ordinary engine plugin.
use crate::manifest::Manifest;
use crate::runtime::{CallError, CallResult, Description, GuestCommand, Loaded, Panel};
use axiom_core::{CommandAccess, Error, Phase, Plugin, PluginContext, Result, Services};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, TryLockError};

/// Mutable state of one installed plugin, shared by its command handlers,
/// lifecycle hooks and the `wasm` management plugin.
pub(crate) struct Slot {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub fingerprint: u64,
    pub loaded: Loaded,
    pub description: Description,
    pub faulted: Option<String>,
    pub reloads: u32,
}

pub(crate) type SlotRef = Arc<Mutex<Slot>>;

/// Run one top-level entry into a plugin. Engine services are moved into the
/// plugin store for the duration of a write entry so host imports can reach
/// other commands, and are always moved back afterwards. Calls never block:
/// a busy plugin (reentrant chain) is rejected instead of deadlocking.
pub(crate) fn enter<R>(
    slot: &SlotRef,
    services: Option<&mut Services>,
    call: impl FnOnce(&mut Loaded) -> CallResult<R>,
) -> Result<R> {
    let mut guard = match slot.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            return Err(Error(
                "plugin is already running (reentrant or concurrent call rejected)".into(),
            ))
        }
        Err(TryLockError::Poisoned(_)) => return Err(Error("plugin state is poisoned".into())),
    };
    let slot = &mut *guard;
    let id = slot.manifest.id.clone();
    if let Some(reason) = &slot.faulted {
        return Err(Error(format!(
            "plugin {id} is faulted ({reason}); fix it and call wasm.reload"
        )));
    }
    let mut services = services;
    if let Some(services) = services.as_deref_mut() {
        slot.loaded.store.data_mut().services = Some(std::mem::take(services));
    }
    let result = slot.loaded.refuel().and_then(|()| call(&mut slot.loaded));
    if let Some(services) = services {
        *services = slot
            .loaded
            .store
            .data_mut()
            .services
            .take()
            .unwrap_or_default();
    }
    match result {
        Ok(value) => Ok(value),
        Err(CallError::Guest(error)) => Err(error),
        Err(CallError::Fault(error)) => {
            slot.faulted = Some(error.0.clone());
            Err(Error(format!("plugin {id} faulted: {}", error.0)))
        }
    }
}

/// Whether a plugin has nothing to call: most plugins take no part in
/// frames, and entering each of them every time would add up. A faulted one
/// waits for a restart.
fn unused(slot: &SlotRef, none: impl FnOnce(&Loaded) -> bool) -> bool {
    slot.try_lock()
        .is_ok_and(|slot| slot.faulted.is_some() || none(&slot.loaded))
}

/// Run a lifecycle hook. What goes wrong in it, an error it returns too,
/// stops this plugin only: `wasm.list` tells why, `wasm.restart` begins it
/// again.
fn contain(
    slot: &SlotRef,
    services: &mut Services,
    hook: impl FnOnce(&mut Loaded) -> CallResult<()>,
) {
    if slot.try_lock().is_ok_and(|slot| slot.faulted.is_some()) {
        return;
    }
    if let Err(error) = enter(slot, Some(services), hook) {
        if let Ok(mut slot) = slot.try_lock() {
            slot.faulted.get_or_insert(error.0);
        }
    }
}

pub(crate) struct WasmPlugin {
    pub namespace: &'static str,
    pub dependencies: &'static [&'static str],
    pub slot: SlotRef,
}

pub(crate) fn leak(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

impl Plugin for WasmPlugin {
    fn name(&self) -> &'static str {
        self.namespace
    }

    fn dependencies(&self) -> &'static [&'static str] {
        self.dependencies
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        let commands: Vec<GuestCommand> = self
            .slot
            .lock()
            .map_err(|_| Error("plugin state is poisoned".into()))?
            .description
            .commands
            .clone();
        for command in commands {
            let slot = self.slot.clone();
            let name = command.name.clone();
            match command.access {
                CommandAccess::Write => context.command(
                    &command.name,
                    &command.description,
                    command.input_schema,
                    command.output_schema,
                    move |services, input| {
                        enter(&slot, Some(services), |loaded| {
                            loaded.changed();
                            loaded.invoke(&name, &input)
                        })
                    },
                )?,
                CommandAccess::Read => context.read_command(
                    &command.name,
                    &command.description,
                    command.input_schema,
                    command.output_schema,
                    move |_, input| enter(&slot, None, |loaded| loaded.invoke(&name, &input)),
                )?,
            }
        }
        // A plugin that fails stops taking part; the application goes on.
        let slot = self.slot.clone();
        context.on_phase(Phase::Start, move |services, _| {
            contain(&slot, services, Loaded::start);
            Ok(())
        })?;
        let slot = self.slot.clone();
        context.on_phase(Phase::Fixed, move |services, context| {
            if !unused(&slot, |loaded| loaded.hooks.fixed.is_none()) {
                contain(&slot, services, |loaded| loaded.fixed(context.tick));
            }
            Ok(())
        })?;
        let slot = self.slot.clone();
        context.on_phase(Phase::Frame, move |services, context| {
            if !unused(&slot, |loaded| loaded.hooks.frame.is_none()) {
                contain(&slot, services, |loaded| {
                    loaded.frame(context.frame, context.delta_seconds)
                });
            }
            Ok(())
        })?;
        let slot = self.slot.clone();
        context.on_phase(Phase::Stop, move |services, _| {
            contain(&slot, services, Loaded::stop);
            Ok(())
        })
    }
}

/// Commands an implementation must keep to be hot-swapped without restart.
/// Each entry is (name, is_write).
pub(crate) fn command_signature(description: &Description) -> Vec<(String, bool)> {
    let mut signature: Vec<_> = description
        .commands
        .iter()
        .map(|command| (command.name.clone(), command.access == CommandAccess::Write))
        .collect();
    signature.sort_by(|a, b| a.0.cmp(&b.0));
    signature
}

/// Validate a description returned by a guest.
pub(crate) fn validate_description(description: &Description) -> Result<()> {
    let mut names = std::collections::BTreeSet::new();
    if description.commands.len() > 256 || description.panels.len() > 32 {
        return Err(Error("too many commands or panels".into()));
    }
    for command in &description.commands {
        if !crate::manifest::valid_identifier(&command.name) {
            return Err(Error(format!("invalid command name {:?}", command.name)));
        }
        if !names.insert(command.name.as_str()) {
            return Err(Error(format!("duplicate command {}", command.name)));
        }
    }
    let mut panels = std::collections::BTreeSet::new();
    for Panel {
        id, title, context, ..
    } in &description.panels
    {
        let command_ok = |name: &str| {
            name.len() <= 128 && name.split('.').all(crate::manifest::valid_identifier)
        };
        if !crate::manifest::valid_identifier(id)
            || title.is_empty()
            || title.len() > 64
            || context.as_deref().is_some_and(|name| !command_ok(name))
        {
            return Err(Error(format!("invalid panel {id:?}")));
        }
        if !panels.insert(id.as_str()) {
            return Err(Error(format!("duplicate panel {id}")));
        }
    }
    let has = |name: &str, access: CommandAccess| {
        description
            .commands
            .iter()
            .any(|command| command.name == name && command.access == access)
    };
    if description.menus.len() > 32 {
        return Err(Error("too many menu entries".into()));
    }
    let mut actions = std::collections::BTreeSet::new();
    for entry in &description.menus {
        let text_ok = |text: &str| !text.trim().is_empty() && text.len() <= 64;
        // An item either runs an action or opens a window panel.
        let target_ok = match &entry.opens {
            Some(panel) => {
                entry.action.is_empty()
                    && description
                        .panels
                        .iter()
                        .any(|known| known.window && known.id == *panel)
            }
            None => crate::manifest::valid_identifier(&entry.action),
        };
        if !text_ok(&entry.menu)
            || !text_ok(&entry.label)
            || !target_ok
            || !(-1000..=1000).contains(&entry.order)
            || entry
                .shortcut
                .as_ref()
                .is_some_and(|shortcut| !text_ok(shortcut))
            || entry
                .icon
                .as_ref()
                .is_some_and(|icon| !crate::manifest::valid_identifier(icon) || icon.len() > 32)
        {
            return Err(Error(format!("invalid menu entry {:?}", entry.label)));
        }
        if entry.opens.is_none() && !actions.insert(entry.action.as_str()) {
            return Err(Error(format!("duplicate menu action {}", entry.action)));
        }
    }
    if description.menus.iter().any(|entry| entry.opens.is_none())
        && !has("menu", CommandAccess::Write)
    {
        return Err(Error(
            "plugins with menu entries must export write command menu".into(),
        ));
    }
    if !description.panels.is_empty()
        && (!has("ui_panel", CommandAccess::Read) || !has("ui_event", CommandAccess::Write))
    {
        return Err(Error(
            "plugins with panels must export read command ui_panel and write command ui_event"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn description(value: serde_json::Value) -> Description {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn menu_items_open_only_window_panels_of_the_plugin() {
        let panel = |window: bool| {
            json!({
                "commands": [
                    {"name": "ui_panel", "description": "", "access": "read"},
                    {"name": "ui_event", "description": "", "access": "write"}
                ],
                "panels": [{"id": "input", "title": "Player Input", "window": window}],
                "menus": [{"menu": "Файл", "label": "Настройки", "action": "", "opens": "input", "order": 10}]
            })
        };
        // No `menu` command is needed for an item that opens a window.
        validate_description(&description(panel(true))).unwrap();
        assert!(validate_description(&description(panel(false))).is_err());
        let mut other = panel(true);
        other["menus"][0]["opens"] = json!("missing");
        assert!(validate_description(&description(other)).is_err());
        let mut action = panel(true);
        action["menus"][0]["action"] = json!("run");
        assert!(validate_description(&description(action)).is_err());
        let mut far = panel(true);
        far["menus"][0]["order"] = json!(5000);
        assert!(validate_description(&description(far)).is_err());
        // Icons are identifiers (the editor's icon names).
        let mut icon = panel(true);
        icon["menus"][0]["icon"] = json!("rigidbody");
        validate_description(&description(icon.clone())).unwrap();
        for bad in ["Rigid Body", "", "a/b"] {
            icon["menus"][0]["icon"] = json!(bad);
            assert!(
                validate_description(&description(icon.clone())).is_err(),
                "{bad}"
            );
        }
    }
}
