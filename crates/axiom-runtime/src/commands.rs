//! JSON boundary for world inspection and mutations.
use crate::{World, FIXED_DT, MAX_STEPS};
use axiom_core::{Error, PluginContext, Result};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spawn {
    name: String,
    #[serde(default)]
    position: [f64; 2],
    #[serde(default)]
    velocity: [f64; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetComponent {
    id: u32,
    component: String,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    steps: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default)]
    offset: usize,
    #[serde(default = "page_size")]
    limit: usize,
}

fn page_size() -> usize {
    100
}

fn decode<T: DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(error.to_string()))
}

pub(crate) fn command<T: DeserializeOwned>(
    context: &mut PluginContext,
    name: &str,
    description: &str,
    schema: Value,
    output: Value,
    handler: impl Fn(&mut World, T) -> Result<Value> + Send + Sync + 'static,
) -> Result<()> {
    context.command(name, description, schema, output, move |services, input| {
        let input = decode(input)?;
        let world = services
            .get_mut::<World>()
            .ok_or_else(|| Error("missing world service".into()))?;
        handler(world, input)
    })
}

pub(crate) fn read_command<T: DeserializeOwned>(
    context: &mut PluginContext,
    name: &str,
    description: &str,
    schema: Value,
    output: Value,
    handler: impl Fn(&World, T) -> Result<Value> + Send + Sync + 'static,
) -> Result<()> {
    context.read_command(name, description, schema, output, move |services, input| {
        let input = decode(input)?;
        let world = services
            .get::<World>()
            .ok_or_else(|| Error("missing world service".into()))?;
        handler(world, input)
    })
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    let empty = json!({"type": "object", "additionalProperties": false});
    let id = json!({"type": "integer", "minimum": 1, "maximum": u32::MAX});
    let vector = json!({
        "type": "array", "minItems": 2, "maxItems": 2,
        "items": {"type": "number", "minimum": -1e9, "maximum": 1e9}
    });
    let name = json!({"type": "string", "minLength": 1, "maxLength": 128});
    let id_input = json!({
        "type": "object", "required": ["id"], "additionalProperties": false,
        "properties": {"id": id}
    });
    let entity = json!({
        "type": "object", "required": ["id", "name", "position", "velocity"],
        "additionalProperties": false,
        "properties": {"id": id, "name": name,
            "position": {"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}},
            "velocity": vector}
    });
    let ack = json!({
        "type": "object", "required": ["ok"], "additionalProperties": false,
        "properties": {"ok": {"const": true}}
    });

    read_command(
        context,
        "components",
        "Discover built-in and registered component fields and input schemas.",
        empty.clone(),
        json!({"type": "array", "items": {"type": "object", "required": ["name", "schema"]}}),
        |world, _: Empty| Ok(json!(world.component_descriptors())),
    )?;
    command(
        context,
        "spawn",
        "Create an entity. Position and velocity default to zero.",
        json!({"type": "object", "required": ["name"], "additionalProperties": false,
            "properties": {"name": name, "position": vector, "velocity": vector}}),
        id_input.clone(),
        |world, input: Spawn| {
            let id = world.spawn(input.name, input.position, input.velocity)?;
            Ok(json!({"id": id}))
        },
    )?;
    read_command(
        context,
        "get",
        "Inspect one entity by ID.",
        id_input.clone(),
        entity.clone(),
        |world, input: Id| Ok(json!(world.get(input.id)?)),
    )?;
    command(
        context,
        "despawn",
        "Remove an entity by ID. IDs are never reused in a session.",
        id_input,
        ack.clone(),
        |world, input: Id| {
            world.despawn(input.id)?;
            Ok(json!({"ok": true}))
        },
    )?;
    command(
        context,
        "set_component",
        "Set a component field. See world.components for available fields.",
        json!({"type": "object", "required": ["id", "component", "value"],
        "additionalProperties": false,
        "properties": {"id": id, "component": {"type": "string"}, "value": {}},
        "allOf": [
            {"if": {"properties": {"component": {"const": "name"}}}, "then": {"properties": {"value": name}}},
            {"if": {"properties": {"component": {"enum": ["position", "velocity"]}}}, "then": {"properties": {"value": vector}}}
        ]}),
        ack,
        |world, input: SetComponent| {
            match input.component.as_str() {
                "name" => world.set_name(input.id, decode(input.value)?)?,
                "position" => world.set_position(input.id, decode(input.value)?)?,
                "velocity" => world.set_velocity(input.id, decode(input.value)?)?,
                _ => world.set_custom(input.id, &input.component, input.value)?,
            }
            Ok(json!({"ok": true}))
        },
    )?;
    read_command(
        context,
        "list",
        "Inspect a page of entities in storage order; mutations may change that order.",
        json!({"type": "object", "additionalProperties": false, "properties": {
            "offset": {"type": "integer", "minimum": 0, "default": 0},
            "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100}
        }}),
        json!({"type": "object", "required": ["tick", "total", "entities"],
            "properties": {"tick": {"type": "integer"}, "total": {"type": "integer"},
                "entities": {"type": "array", "items": entity}}}),
        |world, input: List| {
            if !(1..=1000).contains(&input.limit) {
                return Err(Error("limit must be in 1..=1000".into()));
            }
            let entities = world.entities();
            let start = input.offset.min(entities.len());
            let end = start.saturating_add(input.limit).min(entities.len());
            Ok(
                json!({"tick": world.tick(), "total": entities.len(), "entities": &entities[start..end]}),
            )
        },
    )?;
    command(
        context,
        "step",
        "Advance the simulation by a bounded number of fixed 60 Hz ticks.",
        json!({"type": "object", "required": ["steps"], "additionalProperties": false,
            "properties": {"steps": {"type": "integer", "minimum": 1, "maximum": MAX_STEPS}}}),
        json!({"type": "object", "required": ["tick", "fixed_dt"],
            "properties": {"tick": {"type": "integer"}, "fixed_dt": {"type": "number"}}}),
        |world, input: Step| {
            world.step(input.steps)?;
            Ok(json!({"tick": world.tick(), "fixed_dt": FIXED_DT}))
        },
    )?;
    read_command(
        context,
        "status",
        "Inspect the simulation clock and entity count without serializing entities.",
        empty,
        json!({"type": "object", "required": ["tick", "fixed_dt", "entities"],
            "properties": {"tick": {"type": "integer"}, "fixed_dt": {"type": "number"}, "entities": {"type": "integer"}}}),
        |world, _: Empty| {
            Ok(
                json!({"tick": world.tick(), "fixed_dt": FIXED_DT, "entities": world.entities().len()}),
            )
        },
    )
}
