//! Public engine facade.
#![forbid(unsafe_code)]

pub use axiom_core::*;
pub use axiom_input::{
    Action, ActionMap, ActionValue, Binding, ControlValue, InputPlugin, InputState,
};
pub use axiom_runtime::{
    Column, Component, ComponentKind, Components, Entity, RuntimePlugin, SystemFn, SystemSpec, World,
    FIXED_DT,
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
        Action, ActionMap, ActionValue, Application, ApplicationState, Binding, Column,
        CommandAccess, Component, ComponentKind, Components, ControlValue, CorePlugin, Engine,
        Entity, Error, FrameReport, InputPlugin, InputState, Phase, PhaseContext, Plugin,
        PluginContext, Result, RuntimePlugin, Services, SystemFn, SystemSpec, World, FIXED_DT,
    };
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn native_world_and_input_follow_application_ticks() {
        let mut engine = Engine::new();
        engine.add(RuntimePlugin).unwrap().add(InputPlugin).unwrap();
        let id = engine
            .services_mut()
            .get_mut::<World>()
            .unwrap()
            .spawn("Mover".into(), [0.0, 0.0], [6.0, 0.0])
            .unwrap();
        assert_eq!(engine.services().get::<World>().unwrap().tick(), 0);
        let mut app = Application::new(engine);
        app.start().unwrap();
        let report = app.advance(0.1).unwrap();
        assert_eq!(report.fixed_steps, 6);
        let world = app.engine().services().get::<World>().unwrap();
        assert_eq!(world.tick(), 6);
        assert!((world.get(id).unwrap().position[0] - 0.6).abs() < 1e-9);
        assert_eq!(
            app.engine().services().get::<InputState>().unwrap().tick(),
            6
        );
        app.pause().unwrap();
        app.advance(1.0).unwrap();
        assert_eq!(app.engine().services().get::<World>().unwrap().tick(), 6);
        app.shutdown().unwrap();
    }
}
