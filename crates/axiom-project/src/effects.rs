//! Effect components (Halo, Lens Flare, Line and Trail Renderer, Projector,
//! Visual Effect) on scene objects. Settings live in
//! `axiom_game::effects`; drawing and simulation run in hosts.
use crate::{EffectKind, Project};
use axiom_core::{Error, Result};
use serde_json::Value;

impl Project {
    /// A copy with an effect component of `kind` on `id` set from JSON
    /// settings (`Some(None)`: the defaults) or removed (`None`).
    pub fn stage_effect(
        &self,
        id: u32,
        kind: EffectKind,
        settings: Option<Option<Value>>,
    ) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown effect object".into()));
        }
        let mut candidate = self.clone();
        candidate.effects.set(id, kind, settings)?;
        let nodes = candidate.nodes_by_id();
        candidate.effects.validate(|id| nodes.contains_key(&id))?;
        drop(nodes);
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};
    use serde_json::json;
    use std::path::Path;

    fn project() -> Project {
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
            nodes: vec![node(1, None), node(2, Some(1))],
        })
        .unwrap();
        Project::from_scene(&root, &scene, None, None).unwrap()
    }

    #[test]
    fn effects_are_staged_saved_copied_and_deleted_with_objects() {
        let project = project();
        let mut staged = project
            .stage_effect(2, EffectKind::Trail, Some(None))
            .unwrap();
        staged = staged
            .stage_effect(2, EffectKind::Halo, Some(Some(json!({"size": 3.0}))))
            .unwrap();
        assert!(project
            .stage_effect(9, EffectKind::Halo, Some(None))
            .is_err());
        assert!(staged
            .stage_effect(
                2,
                EffectKind::Projector,
                Some(Some(json!({"near": 5, "far": 1})))
            )
            .is_err());
        // Saved and loaded with the project.
        let text = serde_json::to_string(&staged).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.effects, staged.effects);
        // Copy and paste carries them to the new object.
        let clip = staged.export_objects(&[2]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Under(None))
            .unwrap();
        assert_eq!(pasted.effects.kinds(ids[0]).len(), 2);
        assert_eq!(pasted.effects.halos[&ids[0]].size, 3.0);
        // Deleting the parent deletes its child's effects.
        let (deleted, _) = staged.stage_delete(1).unwrap();
        assert!(deleted.effects.is_empty());
        let removed = staged.stage_effect(2, EffectKind::Trail, None).unwrap();
        assert_eq!(removed.effects.kinds(2), [EffectKind::Halo]);
    }
}
