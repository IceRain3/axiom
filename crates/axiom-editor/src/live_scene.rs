//! External scene edits use the same Editor and history as desktop authoring.
use crate::Editor;
use axiom_core::{Error, PluginContext, Result, Services};
use axiom_scene::{Node, Transform, MAX_NODES};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const MAX_EDITS: usize = 64;
const PAGE_SIZE: usize = 64;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Add {
        name: String,
        #[serde(default)]
        parent: Option<u32>,
        #[serde(default)]
        asset: Option<String>,
        #[serde(default)]
        transform: Transform,
    },
    Replace {
        node: Node,
    },
    Transform {
        id: u32,
        transform: Transform,
    },
    RemoveLeaf {
        id: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    expected_revision: u64,
    edits: Vec<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revision {
    expected_revision: u64,
}

fn default_limit() -> usize {
    PAGE_SIZE
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}

impl Editor {
    /// Apply a group of ordered edits to one candidate document. IDs allocated
    /// in a failed batch are not published; successful IDs are never reused.
    pub fn apply_batch(
        &mut self,
        expected_revision: u64,
        edits: Vec<Edit>,
        assets: &BTreeSet<String>,
    ) -> Result<Vec<u32>> {
        if self.revision() != expected_revision {
            return Err(Error("stale scene revision; inspect again".into()));
        }
        if edits.is_empty() || edits.len() > MAX_EDITS {
            return Err(Error("scene batch requires 1..64 edits".into()));
        }
        let mut document = self.scene().document().clone();
        let mut high_id = self.high_id;
        let mut added = Vec::new();
        for edit in edits {
            match edit {
                Edit::Add {
                    name,
                    parent,
                    asset,
                    transform,
                } => {
                    if document.nodes.len() >= MAX_NODES {
                        return Err(Error("scene node limit reached".into()));
                    }
                    high_id = high_id
                        .checked_add(1)
                        .ok_or_else(|| Error("node IDs exhausted".into()))?;
                    document.nodes.push(Node {
                        id: high_id,
                        name,
                        parent,
                        asset,
                        transform,
                    });
                    added.push(high_id);
                }
                Edit::Replace { node } => {
                    let target = document
                        .nodes
                        .iter_mut()
                        .find(|old| old.id == node.id)
                        .ok_or_else(|| Error("unknown node".into()))?;
                    *target = node;
                }
                Edit::Transform { id, transform } => {
                    let target = document
                        .nodes
                        .iter_mut()
                        .find(|node| node.id == id)
                        .ok_or_else(|| Error("unknown node".into()))?;
                    target.transform = transform;
                }
                Edit::RemoveLeaf { id } => {
                    if document.nodes.iter().any(|node| node.parent == Some(id)) {
                        return Err(Error("detach or delete children first".into()));
                    }
                    let index = document
                        .nodes
                        .iter()
                        .position(|node| node.id == id)
                        .ok_or_else(|| Error("unknown node".into()))?;
                    document.nodes.remove(index);
                }
            }
        }
        for node in &document.nodes {
            if let Some(path) = &node.asset {
                if !assets.contains(path) {
                    return Err(Error(format!("asset not loaded: {path}")));
                }
            }
        }
        self.commit(document)?;
        self.high_id = high_id;
        Ok(added)
    }
}

/// The desktop temporarily transfers ownership at a request boundary. No
/// duplicate Editor, independent history or background mutation exists.
#[derive(Default)]
pub struct SceneState {
    pub editor: Option<Editor>,
    pub assets: BTreeSet<String>,
    pub editable: bool,
}

impl SceneState {
    fn editor(&self) -> Result<&Editor> {
        self.editor
            .as_ref()
            .ok_or_else(|| Error("editor not attached".into()))
    }

    fn require_revision(&self, revision: u64) -> Result<()> {
        if !self.editable {
            return Err(Error(
                "scene edits unavailable in Play, animation preview or gizmo drag".into(),
            ));
        }
        if self.editor()?.revision() != revision {
            return Err(Error("stale scene revision; inspect again".into()));
        }
        Ok(())
    }

    fn status(&self) -> Result<Value> {
        let editor = self.editor()?;
        Ok(
            json!({"revision":editor.revision(),"total":editor.scene().document().nodes.len(),"dirty":editor.dirty(),"can_undo":editor.can_undo(),"can_redo":editor.can_redo(),"editable":self.editable,"assets":self.assets}),
        )
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}
fn id_schema() -> Value {
    json!({"type":"integer","minimum":1,"maximum":u32::MAX})
}
fn revision_schema() -> Value {
    json!({"type":"integer","minimum":0})
}
fn nullable(value: Value) -> Value {
    json!({"anyOf":[value,{"type":"null"}]})
}
fn transform_schema() -> Value {
    let v = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-1e6,"maximum":1e6}});
    object(
        json!({"translation":v,"rotation":v,"scale":{"type":"number","minimum":0.001,"maximum":1000}}),
        &["translation", "rotation", "scale"],
    )
}
fn edit_schema() -> Value {
    let name = json!({"type":"string","minLength":1,"maxLength":128});
    let parent = nullable(id_schema());
    let asset = nullable(json!({"type":"string","minLength":1,"maxLength":256}));
    let transform = transform_schema();
    let node = object(
        json!({"id":id_schema(),"name":name,"parent":parent,"asset":asset,"transform":transform}),
        &["id", "name"],
    );
    json!({"oneOf":[
        object(json!({"type":{"const":"add"},"name":name,"parent":parent,"asset":asset,"transform":transform}),&["type","name"]),
        object(json!({"type":{"const":"replace"},"node":node}),&["type","node"]),
        object(json!({"type":{"const":"transform"},"id":id_schema(),"transform":transform}),&["type","id","transform"]),
        object(json!({"type":{"const":"remove_leaf"},"id":id_schema()}),&["type","id"])
    ]})
}
fn decode<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|e| Error(e.to_string()))
}
fn read(services: &Services) -> Result<&SceneState> {
    services
        .get::<SceneState>()
        .ok_or_else(|| Error("missing scene state".into()))
}
fn write(services: &mut Services) -> Result<&mut SceneState> {
    services
        .get_mut::<SceneState>()
        .ok_or_else(|| Error("missing scene state".into()))
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    context.service(SceneState::default())?;
    let status = object(
        json!({"revision":revision_schema(),"total":{"type":"integer","minimum":0,"maximum":MAX_NODES},"dirty":{"type":"boolean"},"can_undo":{"type":"boolean"},"can_redo":{"type":"boolean"},"editable":{"type":"boolean"},"assets":{"type":"array","items":{"type":"string"}}}),
        &[
            "revision", "total", "dirty", "can_undo", "can_redo", "editable", "assets",
        ],
    );
    context.read_command("scene", "Read a page of authored scene nodes and current revision/history. World matrices are column-major.", object(json!({"offset":{"type":"integer","minimum":0,"maximum":MAX_NODES},"limit":{"type":"integer","minimum":1,"maximum":PAGE_SIZE}}),&[]), object(json!({"status":status,"offset":{"type":"integer"},"nodes":{"type":"array","maxItems":PAGE_SIZE,"items":{"type":"object","required":["node","world_matrix"]}}}),&["status","offset","nodes"]), |services,input| {
        let page: Page = decode(input)?;
        if page.offset > MAX_NODES || !(1..=PAGE_SIZE).contains(&page.limit) {
            return Err(Error("invalid scene page".into()));
        }
        let state = read(services)?;
        let nodes: Vec<_> = state.editor()?.scene().iter().skip(page.offset).take(page.limit).map(|(node,matrix)|json!({"node":node,"world_matrix":matrix.to_cols_array_2d()})).collect();
        Ok(json!({"status":state.status()?,"offset":page.offset,"nodes":nodes}))
    })?;
    context.command("edit_scene", "Atomically apply ordered node edits with an expected scene revision. Add allocates IDs; replace supplies a complete node. Only loaded assets. One shared Undo entry.", object(json!({"expected_revision":revision_schema(),"edits":{"type":"array","minItems":1,"maxItems":MAX_EDITS,"items":edit_schema()}}),&["expected_revision","edits"]),object(json!({"status":status,"added":{"type":"array","maxItems":MAX_EDITS,"items":id_schema()}}),&["status","added"]), |services,input| {
        let batch: Batch = decode(input)?;
        let state = write(services)?;
        state.require_revision(batch.expected_revision)?;
        let editor = state.editor.as_mut().expect("checked editor");
        let added = editor.apply_batch(batch.expected_revision,batch.edits,&state.assets)?;
        Ok(json!({"status":state.status()?,"added":added}))
    })?;
    for (name, description, undo) in [
        (
            "undo_scene",
            "Undo latest human or external scene edit, with revision guard.",
            true,
        ),
        (
            "redo_scene",
            "Redo latest undone scene edit, with revision guard.",
            false,
        ),
    ] {
        context.command(
            name,
            description,
            object(
                json!({"expected_revision":revision_schema()}),
                &["expected_revision"],
            ),
            status.clone(),
            move |services, input| {
                let revision: Revision = decode(input)?;
                let state = write(services)?;
                state.require_revision(revision.expected_revision)?;
                let editor = state.editor.as_mut().expect("checked editor");
                if undo {
                    editor.undo()?;
                } else {
                    editor.redo()?;
                }
                state.status()
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live;
    use axiom_core::Engine;
    use axiom_scene::Scene;

    fn fixture() -> Engine {
        let mut engine = live::engine().unwrap();
        let state = engine.services_mut().get_mut::<SceneState>().unwrap();
        let mut editor = Editor::new(Scene::default());
        editor.add(None, Some("demo.json".into())).unwrap();
        state.editor = Some(editor);
        state.assets.insert("demo.json".into());
        state.editable = true;
        engine
    }

    #[test]
    fn batch_and_human_history_share_authoritative_editor() {
        let mut engine = fixture();
        let reply = engine.invoke("live.edit_scene",json!({"expected_revision":1,"edits":[
            {"type":"transform","id":1,"transform":{"translation":[2,0,0],"rotation":[0,0,0],"scale":1}},
            {"type":"add","name":"Child","parent":1,"asset":"demo.json","transform":{"translation":[3,0,0],"rotation":[0,0,0],"scale":1}}
        ]})).unwrap();
        assert_eq!(reply["added"], json!([2]));
        assert_eq!(reply["status"]["revision"], 2);
        let page = engine
            .observe("live.scene", json!({"offset":1,"limit":1}))
            .unwrap();
        assert_eq!(page["nodes"][0]["world_matrix"][3][0], 5.0);
        let editor = engine
            .services_mut()
            .get_mut::<SceneState>()
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        editor.undo().unwrap();
        assert_eq!(editor.scene().document().nodes.len(), 1);
        assert_eq!(editor.scene().world_matrix(1).unwrap().w_axis.x, 0.0);
        assert_eq!(editor.revision(), 3);
        engine
            .invoke("live.redo_scene", json!({"expected_revision":3}))
            .unwrap();
        assert_eq!(
            engine.observe("live.scene", json!({})).unwrap()["status"]["total"],
            2
        );
        engine
            .invoke("live.undo_scene", json!({"expected_revision":4}))
            .unwrap();
        let editor = engine
            .services_mut()
            .get_mut::<SceneState>()
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        assert_eq!(editor.add(None, None).unwrap(), 3);
    }

    #[test]
    fn bad_batch_and_stale_revision_preserve_state_and_ids() {
        let mut engine = fixture();
        let before = engine.observe("live.scene", json!({})).unwrap();
        for edits in [
            json!([{"type":"add","name":"Valid"},{"type":"add","name":"Bad","asset":"unknown.json"}]),
            json!([{"type":"add","name":"Valid"},{"type":"transform","id":1,"transform":{"translation":[0,0,0],"rotation":[0,0,0],"scale":0}}]),
            json!([{"type":"add","name":"Valid"},{"type":"remove_leaf","id":999}]),
        ] {
            assert!(engine
                .invoke(
                    "live.edit_scene",
                    json!({"expected_revision":1,"edits":edits})
                )
                .is_err());
            assert_eq!(engine.observe("live.scene", json!({})).unwrap(), before);
        }
        assert!(engine
            .invoke(
                "live.edit_scene",
                json!({"expected_revision":0,"edits":[{"type":"add","name":"Stale"}]})
            )
            .is_err());
        assert_eq!(
            engine
                .invoke(
                    "live.edit_scene",
                    json!({"expected_revision":1,"edits":[{"type":"add","name":"Good"}]})
                )
                .unwrap()["added"],
            json!([2])
        );
    }

    #[test]
    fn preview_blocks_mutations_and_read_pages_are_bounded() {
        let mut engine = fixture();
        engine
            .services_mut()
            .get_mut::<SceneState>()
            .unwrap()
            .editable = false;
        assert!(engine
            .invoke("live.undo_scene", json!({"expected_revision":1}))
            .is_err());
        assert!(engine
            .invoke(
                "live.edit_scene",
                json!({"expected_revision":1,"edits":[{"type":"remove_leaf","id":1}]})
            )
            .is_err());
        assert!(engine.observe("live.edit_scene", json!({})).is_err());
        assert!(engine.observe("live.scene", json!({"limit":65})).is_err());
        assert_eq!(
            engine.observe("live.scene", json!({"offset":1})).unwrap()["nodes"],
            json!([])
        );
    }
}
