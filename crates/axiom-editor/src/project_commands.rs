//! Command API of the authoring project (`project_session.*`). The same
//! operations the native tools perform, discoverable by agents and usable by
//! sandboxed tool plugins. Adding and deleting objects only *request* the
//! action: the editor shows its usual catalog or confirmation dialog, so no
//! command can silently delete user content.
use crate::shell::ProjectSession;
use axiom_core::{Error, PluginContext, Result, Services};
use serde::Deserialize;
use serde_json::{json, Value};

fn session(services: &Services) -> Result<&ProjectSession> {
    services
        .get::<ProjectSession>()
        .ok_or_else(|| Error("project session unavailable".into()))
}

fn session_mut(services: &mut Services) -> Result<&mut ProjectSession> {
    services
        .get_mut::<ProjectSession>()
        .ok_or_else(|| Error("project session unavailable".into()))
}

fn parse<T: for<'de> Deserialize<'de>>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|error| Error(format!("invalid input: {error}")))
}

/// Snapshot used by hierarchy tools: document order, parents, selection and
/// the revision guards for edits.
pub fn nodes(session: &ProjectSession) -> Value {
    let project = session.project();
    let nodes: Vec<Value> = project
        .scene
        .nodes
        .iter()
        .map(|node| {
            json!({
                "id": node.id,
                "name": node.name,
                "parent": node.parent,
                "camera": project.cameras.components.contains_key(&node.id),
                "asset": node.asset,
            })
        })
        .collect();
    json!({
        "generation": session.document_generation(),
        "revision": session.revision(),
        "selected": session.selected(),
        "nodes": nodes,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Select {
    id: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reparent {
    id: u32,
    parent: Option<u32>,
    #[serde(default)]
    generation: Option<u64>,
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parent {
    #[serde(default)]
    parent: Option<u32>,
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    let empty = json!({"type":"object","additionalProperties":false});
    let id = json!({"type":"object","properties":{"id":{"type":"integer","minimum":0}},"required":["id"],"additionalProperties":false});
    context.read_command(
        "nodes",
        "Scene objects in document order with parent, name, camera flag and asset, plus the selection and the generation/revision guards.",
        empty,
        json!({"type":"object","properties":{"generation":{"type":"integer"},"revision":{"type":"integer"},"selected":{"type":["integer","null"]},"nodes":{"type":"array"}}}),
        |services, _| Ok(nodes(session(services)?)),
    )?;
    context.command(
        "select",
        "Select an object by id, or clear the selection with null.",
        json!({"type":"object","properties":{"id":{"type":["integer","null"]}},"required":["id"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Select { id } = parse(input)?;
            session_mut(services)?.select(id)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "rename",
        "Rename an object; its transform is unchanged.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string"}},"required":["id","name"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Rename { id, name } = parse(input)?;
            let session = session_mut(services)?;
            let transform = session
                .project()
                .scene
                .nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.transform)
                .ok_or_else(|| Error(format!("no object {id}")))?;
            session.edit_node(id, name, transform)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "reparent",
        "Move an object under parent (null: scene root), keeping its world transform. Pass generation and revision from project_session.nodes to reject stale edits.",
        json!({"type":"object","properties":{"id":{"type":"integer"},"parent":{"type":["integer","null"]},"generation":{"type":"integer"},"revision":{"type":"integer"}},"required":["id","parent"],"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Reparent {
                id,
                parent,
                generation,
                revision,
            } = parse(input)?;
            let session = session_mut(services)?;
            let generation = generation.unwrap_or(session.document_generation());
            let revision = revision.unwrap_or(session.revision());
            session.reparent_object(id, parent, generation, revision)?;
            Ok(Value::Null)
        },
    )?;
    context.command(
        "request_add",
        "Open the editor's object catalog to add an object, optionally under a parent.",
        json!({"type":"object","properties":{"parent":{"type":["integer","null"]}},"additionalProperties":false}),
        json!({"type":"null"}),
        |services, input| {
            let Parent { parent } = parse(if input.is_null() { json!({}) } else { input })?;
            session_mut(services)?.request_add_object(parent);
            Ok(Value::Null)
        },
    )?;
    context.command(
        "request_delete",
        "Ask the editor to delete an object; the person confirms in the usual dialog.",
        id,
        json!({"type":"null"}),
        |services, input| {
            let Id { id } = parse(input)?;
            let session = session_mut(services)?;
            if !session
                .project()
                .scene
                .nodes
                .iter()
                .any(|node| node.id == id)
            {
                return Err(Error(format!("no object {id}")));
            }
            session.request_delete(id);
            Ok(Value::Null)
        },
    )
}
