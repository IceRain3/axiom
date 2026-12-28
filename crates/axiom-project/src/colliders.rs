//! Collider authoring uses the existing serialized body specification.
use super::Project;
use axiom_core::{Error, Result};
use axiom_game::{BodySpec, ColliderShape, Rules};

/// A Rigidbody without a collider.
pub fn bare(body: &BodySpec) -> BodySpec {
    let material = axiom_game::BodyPhysics::fresh();
    BodySpec {
        node: body.node,
        half_extents: [0.5; 3],
        shape: ColliderShape::None,
        collision: Default::default(),
        dynamic: body.dynamic,
        physics: axiom_game::BodyPhysics {
            friction: material.friction,
            bounciness: material.bounciness,
            friction_combine: material.friction_combine,
            bounce_combine: material.bounce_combine,
            trigger: false,
            ..body.physics
        },
        collider: Default::default(),
    }
}

/// A collider on an object with a Rigidbody: both together.
pub fn on_rigidbody(mut collider: BodySpec, body: &BodySpec) -> BodySpec {
    collider.dynamic = body.dynamic;
    collider.physics = axiom_game::BodyPhysics {
        friction: collider.physics.friction,
        bounciness: collider.physics.bounciness,
        friction_combine: collider.physics.friction_combine,
        bounce_combine: collider.physics.bounce_combine,
        trigger: collider.physics.trigger,
        ..body.physics
    };
    collider
}

impl Project {
    /// Whether the object has a collider, not only a Rigidbody.
    pub fn has_collider(&self, id: u32) -> bool {
        self.collider(id)
            .is_some_and(|body| body.shape != ColliderShape::None)
    }

    /// The collider of an object with its Rigidbody. A Rigidbody alone has
    /// no shape ([`ColliderShape::None`]).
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
            if spec.node != id {
                return Err(Error("the collider is of another object".into()));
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
            let extras: Vec<u32> = candidate
                .extras_of(id)
                .filter(|node| candidate.extras[node].component == crate::Repeatable::Collider)
                .collect();
            let rules = candidate
                .rules
                .as_mut()
                .ok_or_else(|| Error("object has no collider".into()))?;
            let Some(old) = rules.bodies.iter().find(|body| body.node == id).cloned() else {
                return Err(Error("object has no collider".into()));
            };
            // The object's next collider takes the place of the first; the
            // Rigidbody stays, with the shape and material of that one.
            let next = extras
                .iter()
                .find_map(|node| rules.bodies.iter().find(|body| body.node == *node))
                .cloned();
            if let Some(next) = next {
                let node = next.node;
                let mut spec = next.clone();
                spec.node = id;
                let spec = on_rigidbody(spec, &old);
                rules
                    .bodies
                    .retain(|body| body.node != id && body.node != node);
                rules.bodies.push(spec);
                candidate.settle_extras();
                candidate.validated_scene()?;
                return Ok(candidate);
            }
            rules.bodies.retain(|body| body.node != id);
            if old.dynamic && old.shape != ColliderShape::None && rules.player != id {
                // The Rigidbody stays by itself.
                rules.bodies.push(bare(&old));
            }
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
    use axiom_game::CollisionFilter;

    #[test]
    fn a_rigidbody_stays_without_its_collider() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let mut spec = project.collider(7).unwrap().clone();
        spec.dynamic = true;
        spec.physics.mass = 7.0;
        let with = project.stage_collider(7, Some(spec)).unwrap();
        let bare = with.stage_collider(7, None).unwrap();
        let body = bare.collider(7).unwrap();
        assert!(body.dynamic && body.physics.mass == 7.0);
        assert_eq!(body.shape, ColliderShape::None);
        assert!(!bare.has_collider(7));
        let text = serde_json::to_string(&bare).unwrap();
        let read: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(read.collider(7), Some(body));
        read.start_portable_game(&root).unwrap().shutdown().unwrap();
        // Taken away as well it leaves nothing.
        assert!(bare.stage_collider(7, None).unwrap().collider(7).is_none());
    }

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
