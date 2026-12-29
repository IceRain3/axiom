//! Scene lighting and post-processing settings as one editable value
//! (the Lighting window). Local lights stay in the rig and are untouched.
use crate::Project;
use axiom_core::Result;
use axiom_render::{
    environment::EnvironmentSettings, lighting::Lighting, postprocess::PostSettings,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightingSettings {
    /// The sun: direction toward the light, linear color, intensity.
    pub directional: Lighting,
    pub environment: EnvironmentSettings,
    pub post: PostSettings,
    #[serde(default)]
    pub fog: axiom_core::fog::Fog,
    pub shadows: bool,
    /// Point and spot lights of the rig.
    pub local_lights: bool,
    pub normal_mapping: bool,
    /// Samples of each pixel at the edges: 0, 2, 4 or 8.
    #[serde(default = "usual")]
    pub antialiasing: u32,
}

fn usual() -> u32 {
    crate::ANTIALIASING
}

impl LightingSettings {
    pub fn validate(&self) -> Result<()> {
        self.directional.validate()?;
        self.environment.validate()?;
        self.fog.validate()?;
        if !axiom_game::app::smooth(&self.antialiasing) {
            return Err(axiom_core::Error(format!(
                "antialiasing is 0, 2, 4 or 8 samples, not {}",
                self.antialiasing
            )));
        }
        self.post.validate()
    }
}

impl Project {
    pub fn lighting_settings(&self) -> LightingSettings {
        LightingSettings {
            directional: self.visual.lighting.directional,
            environment: self.visual.environment,
            post: self.visual.post,
            fog: self.visual.fog,
            shadows: self.visual.shadows,
            local_lights: self.visual.local_enabled,
            normal_mapping: self.visual.normal_mapping,
            antialiasing: self.visual.samples(),
        }
    }

    /// A copy with validated lighting settings applied.
    pub fn stage_lighting(&self, settings: LightingSettings) -> Result<Project> {
        settings.validate()?;
        let mut candidate = self.clone();
        let visual = &mut candidate.visual;
        visual.lighting.directional = settings.directional;
        visual.environment = settings.environment;
        visual.post = settings.post;
        visual.fog = settings.fog;
        visual.shadows = settings.shadows;
        visual.local_enabled = settings.local_lights;
        visual.normal_mapping = settings.normal_mapping;
        visual.antialiasing = Some(settings.antialiasing).filter(|own| *own != usual());
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};

    #[test]
    fn lighting_round_trips_and_rejects_invalid_values() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "A".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        let project = Project::from_scene(&root, &scene, None, None).unwrap();
        let mut settings = project.lighting_settings();
        settings.directional.intensity = 5.0;
        settings.shadows = !settings.shadows;
        settings.post.enabled = true;
        let staged = project.stage_lighting(settings).unwrap();
        assert_eq!(staged.lighting_settings(), settings);
        assert_eq!(staged.scene, project.scene);

        settings.directional.intensity = 99.0;
        assert!(project.stage_lighting(settings).is_err());
        settings.directional.intensity = 3.0;
        settings.directional.direction = [0.0; 3];
        assert!(project.stage_lighting(settings).is_err());
        settings.directional.direction = [0.0, 1.0, 0.0];
        settings.environment.intensity = -1.0;
        assert!(project.stage_lighting(settings).is_err());
    }
}
