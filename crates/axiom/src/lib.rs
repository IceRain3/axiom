//! Public engine facade.
#![forbid(unsafe_code)]

pub use axiom_core::*;
pub use axiom_input::{
    Action, ActionMap, ActionValue, Binding, ControlValue, InputPlugin, InputState,
};
pub use axiom_runtime::{
    Column, Component, ComponentKind, Components, Entity, RuntimePlugin, SystemFn, World, FIXED_DT,
};
use serde_json::json;

pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn name(&self) -> &'static str {
        "core"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.read_command(
            "ping",
            "Check that the engine is reachable.",
            json!({"type": "object", "additionalProperties": false}),
            json!({"type": "object", "properties": {"status": {"const": "ok"}}, "required": ["status"], "additionalProperties": false}),
            |_, input| {
                if !input.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(Error("expected an empty object".into()));
                }
                Ok(json!({"status": "ok"}))
            },
        )
    }
}

pub mod prelude {
    pub use crate::{
        Action, ActionMap, ActionValue, Binding, Column, CommandAccess, Component, ComponentKind,
        Components, ControlValue, CorePlugin, Engine, Entity, Error, InputPlugin, InputState,
        Plugin, PluginContext, Result, RuntimePlugin, Services, SystemFn, World, FIXED_DT,
    };
}
