//! Validated, world-pose-preserving project hierarchy edits.
use super::Project;
use axiom_core::Result;
use axiom_scene::Scene;

impl Project {
    /// Stage a hierarchy move without mutating the source project. All native
    /// component constraints (scripts, colliders, cameras and gameplay rules)
    /// are revalidated before the candidate can be committed by the editor.
    pub fn stage_reparent(&self, id: u32, parent: Option<u32>) -> Result<Self> {
        let mut scene = Scene::new(self.scene.clone())?;
        scene.reparent_preserving_world(id, parent)?;
        if scene.document() == &self.scene {
            return Ok(self.clone());
        }
        let mut candidate = self.clone();
        candidate.scene = scene.document().clone();
        candidate.validated_scene()?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Transform};
    use std::path::Path;

    #[test]
    fn staged_reparent_is_atomic_and_keeps_project_components_attached_to_ids() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                Node {
                    id: 1,
                    name: "Group A".into(),
                    parent: None,
                    transform: Transform {
                        translation: [4.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
                Node {
                    id: 2,
                    name: "Group B".into(),
                    parent: None,
                    transform: Transform {
                        translation: [-2.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
                Node {
                    id: 3,
                    name: "Child".into(),
                    parent: Some(1),
                    transform: Transform {
                        translation: [1.0, 0.0, 0.0],
                        ..Default::default()
                    },
                    asset: None,
                },
            ],
        })
        .unwrap();
        let project = Project::from_scene(&root, &scene, None, None).unwrap();
        let before = scene.world_matrix(3).unwrap();
        let candidate = project.stage_reparent(3, Some(2)).unwrap();
        assert_eq!(
            candidate
                .scene
                .nodes
                .iter()
                .find(|n| n.id == 3)
                .unwrap()
                .parent,
            Some(2)
        );
        assert!(candidate
            .validated_scene()
            .unwrap()
            .world_matrix(3)
            .unwrap()
            .abs_diff_eq(before, 1.0e-5));
        assert_eq!(
            project
                .scene
                .nodes
                .iter()
                .find(|n| n.id == 3)
                .unwrap()
                .parent,
            Some(1)
        );
        assert!(project.stage_reparent(1, Some(3)).is_err());
    }
}
