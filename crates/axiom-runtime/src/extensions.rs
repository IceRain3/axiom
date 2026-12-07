//! Agent-facing component discovery, queries and checkpoint commands.
use crate::commands::{command, read_command};
use crate::ComponentKind;
use axiom_core::{PluginContext, Result};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    name: String,
    kind: ComponentKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentRef {
    id: u32,
    component: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    #[serde(default)]
    all: Vec<String>,
    #[serde(default)]
    offset: usize,
    #[serde(default = "page_size")]
    limit: usize,
}

fn page_size() -> usize {
    100
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointRef {
    id: u32,
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    let empty = json!({"type": "object", "additionalProperties": false});
    let id = json!({"type": "integer", "minimum": 1, "maximum": u32::MAX});
    let ack = json!({"type": "object", "required": ["ok"],
        "properties": {"ok": {"const": true}}});
    let component_ref = json!({"type": "object", "required": ["id", "component"],
        "additionalProperties": false,
        "properties": {"id": id, "component": {"type": "string"}}});
    let checkpoint_ref = json!({"type": "object", "required": ["id"],
        "additionalProperties": false, "properties": {"id": id}});
    command(
        context,
        "register_component",
        "Declare a session-local native component column. Existing entities start without it.",
        json!({"type": "object", "required": ["name", "kind"], "additionalProperties": false,
            "properties": {"name": {"type": "string", "pattern": "^[a-z][a-z0-9_]{0,63}$"},
                "kind": {"enum": ["bool", "i64", "f64", "string", "vec2"]}}}),
        ack.clone(),
        |world, input: Register| {
            world.register_kind(&input.name, input.kind)?;
            Ok(json!({"ok": true}))
        },
    )?;
    read_command(
        context,
        "get_component",
        "Read one built-in or custom component. Missing components return an error.",
        component_ref.clone(),
        json!({}),
        |world, input: ComponentRef| world.get_component(input.id, &input.component),
    )?;
    command(
        context,
        "remove_component",
        "Remove an optional custom component; built-in fields cannot be removed.",
        component_ref,
        json!({"type": "object", "required": ["removed"],
            "properties": {"removed": {"type": "boolean"}}}),
        |world, input: ComponentRef| {
            Ok(json!({"removed": world.remove_component(input.id, &input.component)?}))
        },
    )?;
    read_command(
        context,
        "query",
        "Find entity IDs containing all named components. Returns a bounded page.",
        json!({"type": "object", "additionalProperties": false, "properties": {
            "all": {"type": "array", "maxItems": 35, "items": {"type": "string"}},
            "offset": {"type": "integer", "minimum": 0, "default": 0},
            "limit": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100}
        }}),
        json!({"type": "object", "required": ["total", "ids"],
            "properties": {"total": {"type": "integer"}, "ids": {"type": "array", "items": id}}}),
        |world, input: Query| {
            let (total, ids) = world.query(&input.all, input.offset, input.limit)?;
            Ok(json!({"total": total, "ids": ids}))
        },
    )?;
    read_command(
        context,
        "systems",
        "Inspect native systems in execution order; movement runs first.",
        empty.clone(),
        json!({"type": "array", "items": {"type": "string"}}),
        |world, _: Empty| Ok(json!(world.system_names())),
    )?;
    command(
        context,
        "checkpoint",
        "Keep an in-memory copy of world state. At most four checkpoints per session.",
        empty,
        json!({"type": "object", "required": ["id", "tick"],
            "properties": {"id": id, "tick": {"type": "integer"}}}),
        |world, _: Empty| {
            let id = world.checkpoint()?;
            Ok(json!({"id": id, "tick": world.tick()}))
        },
    )?;
    command(
        context,
        "rollback",
        "Restore a checkpoint without consuming it. Entity IDs are never recycled.",
        checkpoint_ref.clone(),
        json!({"type": "object", "required": ["tick"],
            "properties": {"tick": {"type": "integer"}}}),
        |world, input: CheckpointRef| {
            world.rollback(input.id)?;
            Ok(json!({"tick": world.tick()}))
        },
    )?;
    command(
        context,
        "drop_checkpoint",
        "Delete a checkpoint to release its memory.",
        checkpoint_ref,
        ack,
        |world, input: CheckpointRef| {
            world.drop_checkpoint(input.id)?;
            Ok(json!({"ok": true}))
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::RuntimePlugin;
    use axiom_core::Engine;
    use serde_json::json;

    #[test]
    fn agent_extends_world_and_rolls_back() {
        let mut engine = Engine::new();
        engine.add(RuntimePlugin).unwrap();
        engine
            .invoke(
                "world.register_component",
                json!({"name": "health", "kind": "i64"}),
            )
            .unwrap();
        let entity = engine
            .invoke("world.spawn", json!({"name": "player"}))
            .unwrap();
        let id = entity["id"].as_u64().unwrap();
        engine
            .invoke(
                "world.set_component",
                json!({"id": id, "component": "health", "value": 100}),
            )
            .unwrap();
        let checkpoint = engine.invoke("world.checkpoint", json!({})).unwrap();
        engine
            .invoke(
                "world.set_component",
                json!({"id": id, "component": "health", "value": 25}),
            )
            .unwrap();
        engine
            .invoke("world.rollback", json!({"id": checkpoint["id"]}))
            .unwrap();
        assert_eq!(
            engine
                .invoke(
                    "world.get_component",
                    json!({"id": id, "component": "health"}),
                )
                .unwrap(),
            json!(100)
        );
        let result = engine
            .invoke("world.query", json!({"all": ["health"]}))
            .unwrap();
        assert_eq!(result, json!({"total": 1, "ids": [id]}));
    }
}
