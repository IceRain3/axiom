//! Collider authoring uses the existing serialized body specification.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::{BodySpec, Rules};

impl Project {
    pub fn collider(&self, id: u32) -> Option<&BodySpec> {
        self.rules
            .as_ref()?
            .bodies
            .iter()
            .find(|body| body.node == id)
    }

    /// Stage a single body-component edit. No mesh, transform, asset file,
    /// unrelated collider or authoring selection is changed.
    /// Hosts must obtain confirmation before a destructive removal.
    pub fn stage_collider(&self, id: u32, spec: Option<BodySpec>) -> Result<Self> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown collider object".into()));
        }
        let mut candidate = self.clone();
        if let Some(spec) = spec {
            if spec.node != id || self.cameras.components.contains_key(&id) {
                return Err(Error("colliders require a non-camera object".into()));
            }
            if self.scene.nodes.iter().any(|node| node.parent == Some(id)) {
                return Err(Error("colliders currently require a leaf object".into()));
            }
            let rules = candidate
                .rules
                .get_or_insert_with(|| Rules::physics_only(Vec::new()));
            if rules.pickups.contains(&id) {
                return Err(Error(
                    "a legacy pickup cannot also have a physics body".into(),
                ));
            }
            if let Some(body) = rules.bodies.iter_mut().find(|body| body.node == id) {
                *body = spec;
            } else {
                rules.bodies.push(spec);
            }
        } else {
            let rules = candidate
                .rules
                .as_mut()
                .ok_or_else(|| Error("object has no collider".into()))?;
            if !rules.bodies.iter().any(|body| body.node == id) {
                return Err(Error("object has no collider".into()));
            }
            rules.bodies.retain(|body| body.node != id);
            if rules.player == id {
                if matches!(rules.version, 1 | 2) {
                    // Confirmed by the caller: preserve unrelated physics, not
                    // a scripted player without a required dynamic body.
                    *rules = Rules::physics_only(std::mem::take(&mut rules.bodies));
                } else {
                    rules.player = 0;
                }
            }
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_game::{ColliderShape, CollisionFilter};

    #[test]
    fn sample_collider_edit_and_removal_preserve_objects_and_other_bodies() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let mut spec = project.collider(7).unwrap().clone();
        spec.shape = ColliderShape::Sphere;
        spec.half_extents = [0.75; 3];
        spec.collision = CollisionFilter { layers: 2, mask: 1 };
        let edited = project.stage_collider(7, Some(spec.clone())).unwrap();
        assert_eq!(edited.collider(7), Some(&spec));
        assert_eq!(edited.scene, project.scene);
        assert_eq!(edited.collider(8), project.collider(8));
        let removed = edited.stage_collider(7, None).unwrap();
        assert!(removed.collider(7).is_none());
        assert_eq!(removed.scene, project.scene);
        assert_eq!(removed.collider(8), project.collider(8));
        assert_eq!(removed.rules.as_ref().unwrap().version, 2);
        let mut runtime = removed.start_portable_game(&root).unwrap();
        assert!(runtime.game().entity_for_node(7).is_some());
        assert!(runtime
            .game()
            .render_objects()
            .any(|object| object.node == 7));
        runtime.shutdown().unwrap();
        let player_removed = project.stage_collider(1, None).unwrap();
        assert_eq!(player_removed.scene, project.scene);
        assert_eq!(player_removed.rules.as_ref().unwrap().version, 4);
        assert_eq!(player_removed.collider(8), project.collider(8));
    }
}
