//! Compatibility exports for the native project model.
pub use axiom_project::{Project, View};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{live::Visual, Editor};
    use axiom_assets::MaterialSettings;
    use axiom_scene::Scene;

    fn fixture(scene: Scene) -> Project {
        let materials = scene
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.asset.as_ref())
            .map(|path| (path.clone(), MaterialSettings::default()))
            .collect();
        let high_id = scene
            .document()
            .nodes
            .iter()
            .map(|node| node.id)
            .max()
            .unwrap_or(0);
        Project {
            version: 1,
            scene: scene.document().clone(),
            high_id,
            empty_nodes: Default::default(),
            cameras: Default::default(),
            scripts: Default::default(),
            surfaces: Default::default(),
            visual: Visual {
                materials,
                ..Default::default()
            },
            view: View::default(),
            rules: None,
            animation: None,
            plugin_data: Default::default(),
        }
    }

    #[test]
    fn project_roundtrip_preserves_visuals_and_node_id_watermark() {
        let scene =
            Scene::from_json(include_bytes!("../../../assets/scenes/materials.json")).unwrap();
        let mut project = fixture(scene);
        project.high_id = 20;
        project.visual.post.enabled = true;
        project.visual.environment.enabled = true;
        project.visual.environment.intensity = 2.0;
        project
            .visual
            .materials
            .get_mut("materials/pbr-0-0.json")
            .unwrap()
            .tint = [0.1, 0.3, 1.0, 1.0];
        let bytes = serde_json::to_vec(&project).unwrap();
        let reopened = Project::from_json(&bytes).unwrap();
        assert_eq!(reopened.scene, project.scene);
        assert_eq!(reopened.visual, project.visual);
        assert_eq!(reopened.view, project.view);
        let mut editor =
            Editor::with_high_id(reopened.validated_scene().unwrap(), reopened.high_id).unwrap();
        assert_eq!(editor.revision(), 0);
        assert!(!editor.dirty());
        assert_eq!(editor.add(None, None).unwrap(), 21);
    }
}
