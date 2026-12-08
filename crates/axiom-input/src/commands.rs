use crate::{ActionMap, ControlValue, InputState, MAX_ACTIONS, MAX_BINDINGS, MAX_CONTROLS};
use axiom_core::{Error, Plugin, PluginContext, Result, Services};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Updates {
    controls: Vec<ControlValue>,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}
fn number() -> Value {
    json!({"type":"number","minimum":-1,"maximum":1})
}
fn control_id() -> Value {
    json!({"type":"integer","minimum":0,"maximum":MAX_CONTROLS-1})
}
fn control_schema() -> Value {
    object(
        json!({"control":control_id(),"value":number()}),
        &["control", "value"],
    )
}
fn map_schema() -> Value {
    let binding = object(
        json!({"control":control_id(),"scale":number()}),
        &["control", "scale"],
    );
    let action = object(
        json!({"name":{"type":"string","pattern":"^[a-z0-9_]{1,64}$"},"bindings":{"type":"array","minItems":1,"maxItems":MAX_BINDINGS,"items":binding}}),
        &["name", "bindings"],
    );
    object(
        json!({"version":{"const":1},"actions":{"type":"array","maxItems":MAX_ACTIONS,"items":action}}),
        &["version", "actions"],
    )
}
fn status_schema() -> Value {
    let action = object(
        json!({"name":{"type":"string"},"value":number(),"active":{"type":"boolean"},"pressed":{"type":"boolean"},"released":{"type":"boolean"}}),
        &["name", "value", "active", "pressed", "released"],
    );
    object(
        json!({"tick":{"type":"integer","minimum":0},"actions":{"type":"array","maxItems":MAX_ACTIONS,"items":action},"staged_controls":{"type":"array","maxItems":MAX_CONTROLS,"items":control_schema()}}),
        &["tick", "actions", "staged_controls"],
    )
}
fn status(input: &InputState) -> Value {
    let actions: Vec<_> = input.iter().map(|(name,value)|json!({"name":name,"value":value.value,"active":value.active,"pressed":value.pressed,"released":value.released})).collect();
    json!({"tick":input.tick(),"actions":actions,"staged_controls":input.active_controls().collect::<Vec<_>>()})
}
fn read(services: &Services) -> Result<&InputState> {
    services
        .get::<InputState>()
        .ok_or_else(|| Error("missing input service".into()))
}
fn write(services: &mut Services) -> Result<&mut InputState> {
    services
        .get_mut::<InputState>()
        .ok_or_else(|| Error("missing input service".into()))
}
fn empty(input: &Value) -> Result<()> {
    if input.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        Err(Error("expected empty object".into()))
    }
}
fn decode<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(error.to_string()))
}

pub struct InputPlugin;

impl Plugin for InputPlugin {
    fn name(&self) -> &'static str {
        "input"
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(InputState::default())?;
        context.on_phase(axiom_core::Phase::Input, |services, _| {
            write(services)?.sample()
        })?;
        context.read_command(
            "map",
            "Read current action bindings.",
            object(json!({}), &[]),
            map_schema(),
            |services, input| {
                empty(&input)?;
                Ok(json!(read(services)?.map()))
            },
        )?;
        context.command(
            "set_map",
            "Replace the action map. Clears controls and sampled state, resets input tick.",
            map_schema(),
            status_schema(),
            |services, input| {
                let state = write(services)?;
                state.replace_map(decode::<ActionMap>(input)?)?;
                Ok(status(state))
            },
        )?;
        context.command("set_controls","Stage a batch of normalized control values without sampling actions.",object(json!({"controls":{"type":"array","maxItems":MAX_CONTROLS,"items":control_schema()}}),&["controls"]),status_schema(),|services,input| {
            let updates: Updates = decode(input)?;
            let state = write(services)?;
            state.set_controls(&updates.controls)?;
            Ok(status(state))
        })?;
        context.command(
            "clear_controls",
            "Stage zero for every control; releases appear on the next sample.",
            object(json!({}), &[]),
            status_schema(),
            |services, input| {
                empty(&input)?;
                let state = write(services)?;
                state.clear_controls();
                Ok(status(state))
            },
        )?;
        context.command(
            "sample",
            "Advance one input tick and calculate signed action values and threshold edges.",
            object(json!({}), &[]),
            status_schema(),
            |services, input| {
                empty(&input)?;
                let state = write(services)?;
                state.sample()?;
                Ok(status(state))
            },
        )?;
        context.read_command(
            "status",
            "Read the sampled actions and pending nonzero raw controls.",
            object(json!({}), &[]),
            status_schema(),
            |services, input| {
                empty(&input)?;
                Ok(status(read(services)?))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;

    #[test]
    fn reflected_commands_share_native_input_and_observation_does_not_sample() {
        let mut engine = Engine::new();
        engine.add(InputPlugin).unwrap();
        engine.invoke("input.set_map",json!({"version":1,"actions":[{"name":"jump","bindings":[{"control":9,"scale":1}]}]})).unwrap();
        engine
            .invoke(
                "input.set_controls",
                json!({"controls":[{"control":9,"value":1}]}),
            )
            .unwrap();
        assert_eq!(
            engine.observe("input.status", json!({})).unwrap()["tick"],
            0
        );
        let result = engine.invoke("input.sample", json!({})).unwrap();
        assert_eq!(result["actions"][0]["pressed"], true);
        assert_eq!(
            engine
                .services()
                .get::<InputState>()
                .unwrap()
                .action("jump")
                .unwrap()
                .value,
            1.0
        );
        assert!(engine.observe("input.sample", json!({})).is_err());
        assert_eq!(engine.observe("input.status", json!({})).unwrap(), result);
        engine.invoke("input.clear_controls", json!({})).unwrap();
        assert_eq!(
            engine.invoke("input.sample", json!({})).unwrap()["actions"][0]["released"],
            true
        );
    }
}
