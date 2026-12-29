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
        let nodes = candidate.nodes_by_id();
        candidate.events.validate(
            |id| nodes.contains_key(&id),
            |id| candidate.cameras.components.contains_key(&id),
        )?;
        drop(nodes);
        Ok(candidate)
    }

    /// Local mesh boxes of the assets under Graphic Raycasters, by path.
    pub(crate) fn graphic_bounds(&self, root: &Path) -> Result<BTreeMap<String, (Vec3, Vec3)>> {
        let mut bounds = BTreeMap::new();
        if self.events.graphic_raycasters.is_empty() {
            return Ok(bounds);
        }
        let nodes = self.nodes_by_id();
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
                current = nodes.get(&node).and_then(|item| item.parent);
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

impl Project {
    /// A copy with a Player Input or Player Input Manager on `id` set from
    /// JSON settings (`Some(None)`: the defaults) or removed (`None`).
    pub fn stage_player(
        &self,
        id: u32,
        kind: crate::PlayerComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown input object".into()));
        }
        let mut candidate = self.clone();
        candidate.players.set(id, kind, settings)?;
        let nodes = candidate.nodes_by_id();
        candidate.players.validate(|id| nodes.contains_key(&id))?;
        drop(nodes);
        Ok(candidate)
    }
}

#[cfg(test)]
mod player_tests {
    use crate::PlayerComponentKind;
    use serde_json::json;

    #[test]
    fn players_are_staged_copied_and_limited() {
        let project = super::tests_project();
        let staged = project
            .stage_player(1, PlayerComponentKind::PlayerInput, Some(None))
            .and_then(|p| {
                p.stage_player(
                    3,
                    PlayerComponentKind::Manager,
                    Some(Some(
                        json!({"join_behavior": "join_action", "join_action": "jump"}),
                    )),
                )
            })
            .unwrap();
        assert!(
            staged
                .stage_player(2, PlayerComponentKind::Manager, Some(None))
                .is_err(),
            "one manager"
        );
        let clip = staged.export_objects(&[3]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Under(None))
            .unwrap();
        assert!(
            pasted.players.kinds(ids[0]).is_empty(),
            "the copy leaves the manager out"
        );
        let (deleted, _) = staged.stage_delete(1).unwrap();
        assert!(deleted.players.players.is_empty());
        let text = serde_json::to_string(&staged).unwrap();
        let loaded: crate::Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.players, staged.players);
    }
}

#[cfg(test)]
pub(crate) fn tests_project() -> Project {
    use axiom_scene::{Document, Node, Scene, Transform};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let node = |id, parent| Node {
        id,
        name: format!("Node {id}"),
        parent,
        transform: Transform::default(),
        asset: None,
    };
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![node(1, None), node(2, Some(1)), node(3, None)],
    })
    .unwrap();
    Project::from_scene(&root, &scene, None, None).unwrap()
}

impl Project {
    /// A copy with a layout component (Canvas, Rect Transform, …) on `id`
    /// set from JSON settings (`Some(None)`: the defaults) or removed.
    pub fn stage_ui(
        &self,
        id: u32,
        kind: crate::UiComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown UI object".into()));
        }
        let mut candidate = self.clone();
        candidate.ui.set(id, kind, settings)?;
        let nodes = candidate.nodes_by_id();
        candidate.ui.validate(|id| nodes.contains_key(&id))?;
        drop(nodes);
        Ok(candidate)
    }

    /// The scene's objects for UI layout, in hierarchy order.
    pub fn ui_nodes(&self) -> Vec<crate::UiNode> {
        let inactive = self.inactive_objects();
        // With a canvas an editor put under a lone element.
        let nodes = self.scene.nodes.iter();
        nodes
            .filter(|node| !self.extras.contains_key(&node.id))
            .map(|node| crate::UiNode {
                node: node.id,
                parent: node.parent,
                alive: !inactive.contains(&node.id),
            })
            .collect()
    }

    /// The canvases laid out for a screen of `screen` pixels.
    pub fn ui_layout(&self, screen: [f32; 2]) -> crate::UiLayout {
        axiom_game::ui::layout(&self.ui, &self.ui_nodes(), screen)
    }

    /// The same with the sizes of texts and pictures, whose files are there.
    pub fn ui_layout_in(&self, root: &std::path::Path, screen: [f32; 2]) -> crate::UiLayout {
        axiom_game::ui_text::layout_of(root, &self.ui, &self.ui_nodes(), screen)
    }
}

#[cfg(test)]
mod ui_tests {
    use crate::UiComponentKind;
    use serde_json::json;

    #[test]
    fn layout_components_are_staged_laid_out_and_copied() {
        let project = super::tests_project();
        let staged = project
            .stage_ui(1, UiComponentKind::Canvas, Some(None))
            .and_then(|p| p.stage_ui(1, UiComponentKind::CanvasScaler, Some(None)))
            .and_then(|p| {
                p.stage_ui(
                    2,
                    UiComponentKind::RectTransform,
                    Some(Some(
                        json!({"anchor_min": [0, 0], "anchor_max": [1, 1], "size_delta": [0, 0]}),
                    )),
                )
            })
            .unwrap();
        assert!(
            staged
                .stage_ui(3, UiComponentKind::CanvasScaler, Some(None))
                .is_err(),
            "a scaler needs a canvas"
        );
        let layout = staged.ui_layout([640.0, 480.0]);
        assert_eq!(
            layout.rects[&2].screen_bounds(),
            Some([0.0, 0.0, 640.0, 480.0])
        );
        let clip = staged.export_objects(&[2]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Under(Some(1)))
            .unwrap();
        assert!(pasted.ui.has(ids[0], UiComponentKind::RectTransform));
        let (deleted, _) = staged.stage_delete(1).unwrap();
        assert!(deleted.ui.is_empty());
    }
}
