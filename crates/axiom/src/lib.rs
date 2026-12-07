//! Public engine facade.
#![forbid(unsafe_code)]

pub use axiom_core::*;
use serde_json::json;

pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn name(&self) -> &'static str {
        "core"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.command(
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
    pub use crate::{CorePlugin, Engine, Error, Plugin, PluginContext, Result, Services};
}
