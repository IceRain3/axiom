use crate::{Document, Scene, Transform, MAX_NODES};
use axiom_core::{Error, Plugin, PluginContext, Result};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeRef {
    id: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    id: u32,
    transform: Transform,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parent {
    id: u32,
    parent: Option<u32>,
}

fn decode<T: DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(error.to_string()))
}

fn empty(input: &Value) -> Result<()> {
    if input.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        Err(Error("expected an empty object".into()))
    }
}

fn transform_schema() -> Value {
    let vector = json!({"type": "array", "minItems": 3, "maxItems": 3,
        "items": {"type": "number", "minimum": -1e6, "maximum": 1e6}});
    json!({"type": "object", "additionalProperties": false,
    "required": ["translation", "rotation", "scale"], "properties": {
        "translation": vector, "rotation": vector,
        "scale": scale_schema()
    }})
}

/// A scale per axis `[x, y, z]`, or one number for a uniform scale
/// (validated further by `Transform::matrix`).
pub fn scale_schema() -> Value {
    // Each axis is 0.001..1000 in magnitude; a negative axis mirrors.
    let axis = json!({"type": "number", "minimum": -1000, "maximum": 1000});
    json!({"oneOf": [axis, {"type": "array", "minItems": 3, "maxItems": 3, "items": axis}]})
}

pub struct ScenePlugin;

impl Plugin for ScenePlugin {
    fn name(&self) -> &'static str {
        "scene"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(Scene::default())?;
        let id = json!({"type": "integer", "minimum": 1, "maximum": u32::MAX});
        let parent = json!({"anyOf": [id, {"type": "null"}]});
        let document = json!({"type": "object", "additionalProperties": false,
        "required": ["version", "nodes"], "properties": {
            "version": {"const": 1},
            "nodes": {"type": "array", "maxItems": MAX_NODES, "items": {
                "type": "object", "additionalProperties": false, "required": ["id", "name"],
                "properties": {"id": id, "name": {"type": "string", "minLength": 1, "maxLength": 128},
                    "parent": parent, "transform": transform_schema(),
                    "asset": {"type": ["string", "null"], "maxLength": 256}}
            }}
        }});
        let ack = json!({"type": "object", "required": ["nodes"],
            "properties": {"nodes": {"type": "integer"}}});
        context.command(
            "replace",
            "Replace a scene document atomically. Parents must precede children.",
            document.clone(),
            ack,
            |services, input| {
                let doc: Document = decode(input)?;
                let scene = services
                    .get_mut::<Scene>()
                    .ok_or_else(|| Error("missing scene".into()))?;
                scene.replace(doc)?;
                Ok(json!({"nodes": scene.document().nodes.len()}))
            },
        )?;
        context.read_command(
            "export",
            "Return the current versioned scene document.",
            json!({"type": "object", "additionalProperties": false}),
            document,
            |services, input| {
                empty(&input)?;
                let scene = services
                    .get::<Scene>()
                    .ok_or_else(|| Error("missing scene".into()))?;
                Ok(json!(scene.document()))
            },
        )?;
        context.read_command(
            "world_matrix",
            "Read a node's resolved world transform as four column vectors.",
            json!({"type": "object", "required": ["id"], "additionalProperties": false,
                "properties": {"id": id}}),
            json!({"type": "array", "minItems": 4, "maxItems": 4, "items": {
                "type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}}}),
            |services, input| {
                let input: NodeRef = decode(input)?;
                let scene = services
                    .get::<Scene>()
                    .ok_or_else(|| Error("missing scene".into()))?;
                Ok(json!(scene.world_matrix(input.id)?.to_cols_array_2d()))
            },
        )?;
        let ok =
            json!({"type": "object", "required": ["ok"], "properties": {"ok": {"const": true}}});
        context.command(
            "set_transform",
            "Replace a local transform and recompute descendant world transforms.",
            json!({"type": "object", "required": ["id", "transform"], "additionalProperties": false,
                "properties": {"id": id, "transform": transform_schema()}}),
            ok.clone(),
            |services, input| {
                let input: Edit = decode(input)?;
                let scene = services
                    .get_mut::<Scene>()
                    .ok_or_else(|| Error("missing scene".into()))?;
                scene.set_transform(input.id, input.transform)?;
                Ok(json!({"ok": true}))
            },
        )?;
        context.command(
            "reparent",
            "Change parent while preserving local coordinates. Null detaches.",
            json!({"type": "object", "required": ["id", "parent"], "additionalProperties": false,
                "properties": {"id": id, "parent": parent}}),
            ok,
            |services, input| {
                let input: Parent = decode(input)?;
                let scene = services
                    .get_mut::<Scene>()
                    .ok_or_else(|| Error("missing scene".into()))?;
                scene.reparent(input.id, input.parent)?;
                Ok(json!({"ok": true}))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;

    #[test]
    fn reflected_scene_edit() {
        let mut engine = Engine::new();
        engine.add(ScenePlugin).unwrap();
        engine
            .invoke(
                "scene.replace",
                json!({"version": 1, "nodes": [
                    {"id": 1, "name": "root"},
                    {"id": 2, "name": "child", "parent": 1}
                ]}),
            )
            .unwrap();
        engine
            .invoke(
                "scene.set_transform",
                json!({"id": 1, "transform": {
                    "translation": [2, 0, 0], "rotation": [0, 0, 0], "scale": 1
                }}),
            )
            .unwrap();
        let matrix = engine
            .invoke("scene.world_matrix", json!({"id": 2}))
            .unwrap();
        assert_eq!(matrix[3], json!([2.0, 0.0, 0.0, 1.0]));
        assert!(engine
            .invoke("scene.reparent", json!({"id": 1, "parent": 2}))
            .is_err());
        assert_eq!(
            engine.invoke("scene.export", json!({})).unwrap()["nodes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}
