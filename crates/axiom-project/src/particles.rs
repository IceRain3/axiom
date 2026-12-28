//! Particle System components (Unity's Particle System, simplified) on
//! scene objects. Settings are authored data; simulation and drawing live in
//! `axiom_game::particles` and run in hosts, never through JSON per frame.
use crate::Project;
use axiom_core::{Error, Result};
pub use axiom_game::particles::{ParticleSettings, ParticleShape, MAX_PARTICLES, MAX_SYSTEMS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Particles {
    pub components: BTreeMap<u32, ParticleSettings>,
}

impl Particles {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    pub(crate) fn validate(&self, project: &Project) -> Result<()> {
        if self.components.len() > MAX_SYSTEMS {
            return Err(Error(format!(
                "a scene can have at most {MAX_SYSTEMS} particle systems"
            )));
        }
        if self.is_empty() {
            return Ok(());
        }
        let nodes = project.nodes_by_id();
        for (id, settings) in &self.components {
            if !nodes.contains_key(id) {
                return Err(Error("particle system on an unknown object".into()));
            }
            settings.validate()?;
        }
        Ok(())
    }
}

impl Project {
    /// A copy with a Particle System added, replaced (Some) or removed (None).
    pub fn stage_particles(&self, id: u32, settings: Option<ParticleSettings>) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(Error("unknown particle object".into()));
        }
        let mut candidate = self.clone();
        match settings {
            Some(settings) => {
                settings.validate()?;
                candidate.particles.components.insert(id, settings);
            }
            None => {
                candidate
                    .particles
                    .components
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no particle system".into()))?;
            }
        }
        candidate.particles.validate(&candidate)?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};
    use std::path::Path;

    fn project() -> Project {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "Fire".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        Project::from_scene(&root, &scene, None, None).unwrap()
    }

    #[test]
    fn particle_systems_stage_validate_roundtrip_and_delete() {
        let project = project();
        let settings = ParticleSettings {
            shape: ParticleShape::Cube,
            burst: 30,
            ..ParticleSettings::default()
        };
        let staged = project.stage_particles(1, Some(settings.clone())).unwrap();
        assert_eq!(staged.particles.components[&1], settings);
        let text = serde_json::to_string(&staged).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        loaded.validated_scene().unwrap();
        assert_eq!(loaded.particles, staged.particles);
        // Old projects without the field still load.
        assert!(!serde_json::to_string(&project)
            .unwrap()
            .contains("particles"));
        let bad = ParticleSettings {
            rate: -1.0,
            ..ParticleSettings::default()
        };
        assert!(project.stage_particles(1, Some(bad)).is_err());
        assert!(project.stage_particles(9, Some(settings.clone())).is_err());
        assert!(project.stage_particles(1, None).is_err());
        let removed = staged.stage_particles(1, None).unwrap();
        assert!(removed.particles.is_empty());
        // Copy and paste carry the component.
        let clip = staged.export_objects(&[1]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Beside)
            .unwrap();
        assert_eq!(pasted.particles.components[&ids[0]], settings);
        // Deleting the object removes it.
        let (deleted, _) = staged.stage_delete(1).unwrap();
        assert!(deleted.particles.is_empty());
    }
}
