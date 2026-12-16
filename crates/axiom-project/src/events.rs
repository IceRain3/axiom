//! Event components (Event System, Standalone Input Module, Physics and
//! Graphic Raycasters, Event Trigger) on scene objects. Settings and the
//! runtime live in `axiom_game::events`.
use crate::{EventComponentKind, Project};
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use glam::Vec3;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

impl Project {
    /// A copy with an event component of `kind` on `id` set from JSON
    /// settings (`Some(None)`: the defaults) or removed (`None`).
    pub fn stage_event(
        &self,
        id: u32,
        kind: EventComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown event object".into()));
        }
        let mut candidate = self.clone();
        candidate.events.set(id, kind, settings)?;
        candidate.events.validate(
            |id| candidate.scene.nodes.iter().any(|node| node.id == id),
            |id| candidate.cameras.components.contains_key(&id),
        )?;
        Ok(candidate)
    }

    /// Local mesh boxes of the assets under Graphic Raycasters, by path.
    pub(crate) fn graphic_bounds(&self, root: &Path) -> Result<BTreeMap<String, (Vec3, Vec3)>> {
        let mut bounds = BTreeMap::new();
        if self.events.graphic_raycasters.is_empty() {
            return Ok(bounds);
        }
        let under = |id: u32| {
            let mut current = Some(id);
            let mut steps = 0;
            while let Some(node) = current {
                if self.events.graphic_raycasters.contains_key(&node) {
                    return true;
                }
                steps += 1;
                if steps > 64 {
                    break;
                }
                current = self
                    .scene
                    .nodes
                    .iter()
                    .find(|item| item.id == node)
                    .and_then(|item| item.parent);
            }
            false
        };
        let mut store = AssetStore::default();
        for node in &self.scene.nodes {
            let Some(path) = &node.asset else { continue };
            if bounds.contains_key(path) || !under(node.id) {
                continue;
            }
            let id = store.load(root, Path::new(path))?;
            let asset = store.get(id)?;
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for vertex in &asset.mesh.vertices {
                let position = Vec3::from_array(vertex.position);
                min = min.min(position);
                max = max.max(position);
            }
            if min.is_finite() && max.is_finite() {
                bounds.insert(path.clone(), (min, max));
            }
        }
        Ok(bounds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};
    use serde_json::json;

    fn project() -> Project {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let node = |id, parent, asset: Option<&str>| Node {
            id,
            name: format!("Node {id}"),
            parent,
            transform: Transform::default(),
            asset: asset.map(str::to_owned),
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, None),
                node(2, Some(1), Some("__axiom_builtin__/cube.json")),
                node(3, None, None),
            ],
        })
        .unwrap();
        Project::from_scene(&root, &scene, None, None).unwrap()
    }

    #[test]
    fn event_components_are_staged_copied_and_deleted() {
        let project = project();
        let staged = project
            .stage_event(3, EventComponentKind::EventSystem, Some(None))
            .and_then(|p| p.stage_event(3, EventComponentKind::InputModule, Some(None)))
            .and_then(|p| p.stage_event(1, EventComponentKind::GraphicRaycaster, Some(None)))
            .and_then(|p| {
                p.stage_event(
                    2,
                    EventComponentKind::Trigger,
                    Some(Some(json!({"entries": [{"event": "pointer_click", "target": 3, "action": "select"}]}))),
                )
            })
            .unwrap();
        // Unity's rules: one Event System, a module beside it, a camera
        // for a Physics Raycaster.
        assert!(staged
            .stage_event(2, EventComponentKind::EventSystem, Some(None))
            .is_err());
        assert!(
            staged
                .stage_event(3, EventComponentKind::EventSystem, None)
                .is_err(),
            "the module needs it"
        );
        assert!(staged
            .stage_event(2, EventComponentKind::PhysicsRaycaster, Some(None))
            .is_err());
        // The cube under the Graphic Raycaster has a box.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let bounds = staged.graphic_bounds(&root).unwrap();
        let (min, max) = bounds["__axiom_builtin__/cube.json"];
        assert!(min.x < 0.0 && max.x > 0.0);
        // Saved with the project; copies leave the Event System out.
        let text = serde_json::to_string(&staged).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.events, staged.events);
        let clip = staged.export_objects(&[3]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Under(None))
            .unwrap();
        assert!(pasted.events.kinds(ids[0]).is_empty());
        // Deleting the target drops the trigger entry pointing at it.
        let (deleted, _) = staged.stage_delete(3).unwrap();
        assert!(deleted.events.triggers[&2].entries.is_empty());
        assert!(deleted.events.event_systems.is_empty());
    }
}
