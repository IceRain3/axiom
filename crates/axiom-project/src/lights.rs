//! Light components attached to empty scene nodes (Unity's Light): a
//! directional sun, point and spot lights. Their pose comes from the node's
//! world transform; a light shines along the node's local -Z axis, like a
//! camera looks. Scenes without light objects keep the legacy light rig.
use crate::Project;
use axiom_core::{Error, Result};
use axiom_render::lighting::{LightRig, Lighting, LocalLight, SpotCone, MAX_LOCAL_LIGHTS};
use axiom_render::shadows::ShadowSettings;
use axiom_scene::Scene;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    Directional,
    Point,
    Spot,
}

impl LightKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Directional => "Directional Light",
            Self::Point => "Point Light",
            Self::Spot => "Spot Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightSettings {
    pub kind: LightKind,
    /// Linear RGB, each channel 0..1.
    pub color: [f32; 3],
    /// 0..32 for the sun, 0..128 for point and spot lights.
    pub intensity: f32,
    /// Reach of point and spot lights, 0.1..1000 units.
    pub range: f32,
    /// Full cone angle of a spot light, 4..178 degrees.
    pub spot_angle: f32,
    /// Shadows cast by the sun (point and spot lights cast none).
    pub shadows: bool,
    /// How far from the camera the sun's shadows reach, 5..1000 metres. The
    /// nearer, the sharper they are.
    #[serde(default = "shadow_distance")]
    pub shadow_distance: f32,
}

fn shadow_distance() -> f32 {
    axiom_render::shadows::DEFAULT_SHADOW_DISTANCE
}

impl LightSettings {
    pub fn new(kind: LightKind) -> Self {
        match kind {
            LightKind::Directional => Self {
                kind,
                color: [1.0, 0.96, 0.88],
                intensity: 3.0,
                range: 10.0,
                spot_angle: 30.0,
                shadows: true,
                shadow_distance: shadow_distance(),
            },
            LightKind::Point => Self {
                kind,
                color: [1.0, 0.92, 0.8],
                intensity: 8.0,
                range: 10.0,
                spot_angle: 30.0,
                shadows: false,
                shadow_distance: shadow_distance(),
            },
            LightKind::Spot => Self {
                kind,
                color: [1.0, 0.95, 0.85],
                intensity: 16.0,
                range: 15.0,
                spot_angle: 40.0,
                shadows: false,
                shadow_distance: shadow_distance(),
            },
        }
    }

    pub fn validate(&self) -> Result<()> {
        let max = match self.kind {
            LightKind::Directional => 32.0,
            _ => 128.0,
        };
        if self.color.iter().any(|v| !(0.0..=1.0).contains(v))
            || !(0.0..=max).contains(&self.intensity)
            || !(0.1..=1000.0).contains(&self.range)
            || !(4.0..=178.0).contains(&self.spot_angle)
            || !(5.0..=1000.0).contains(&self.shadow_distance)
        {
            return Err(Error("invalid light settings".into()));
        }
        Ok(())
    }

    /// Spot cone half-angles (inner, outer) accepted by the renderer.
    fn cone_degrees(&self) -> (f32, f32) {
        axiom_game::lights::cone_degrees(self.spot_angle)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lights {
    pub components: BTreeMap<u32, LightSettings>,
}

/// What the renderer draws: the sun, local lights and sun shadows.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLights {
    pub rig: LightRig,
    pub local_enabled: bool,
    pub shadows: ShadowSettings,
    /// Light objects not drawn (a second sun, local lights past the limit).
    pub ignored: Vec<u32>,
}

impl Lights {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    pub(crate) fn validate(&self, scene: &Scene, empty_nodes: &BTreeSet<u32>) -> Result<()> {
        for (&id, light) in &self.components {
            if !empty_nodes.contains(&id) {
                return Err(Error("a light must be a non-mesh scene node".into()));
            }
            light.validate()?;
            let axis = scene.world_matrix(id)?.z_axis.truncate();
            if !axis.is_finite() || axis.length_squared() < 1e-8 {
                return Err(Error("a light needs a non-zero scale".into()));
            }
        }
        Ok(())
    }

    /// Resolve light objects in document order: the first sun and up to
    /// [`MAX_LOCAL_LIGHTS`] point and spot lights.
    pub fn resolve(&self, scene: &Scene) -> Result<ResolvedLights> {
        let mut resolved = ResolvedLights {
            rig: LightRig {
                directional: Lighting {
                    intensity: 0.0,
                    ..Lighting::default()
                },
                local: Vec::new(),
            },
            local_enabled: true,
            shadows: ShadowSettings::default(),
            ignored: Vec::new(),
        };
        let mut sun = false;
        for node in &scene.document().nodes {
            let Some(light) = self.components.get(&node.id) else {
                continue;
            };
            let matrix = scene.world_matrix(node.id)?;
            // +Z points back toward the light; it shines along -Z.
            let back = matrix.z_axis.truncate().normalize_or_zero();
            match light.kind {
                LightKind::Directional if !sun => {
                    sun = true;
                    resolved.rig.directional = Lighting {
                        direction: back.to_array(),
                        color: light.color,
                        intensity: light.intensity,
                    };
                    resolved.shadows = ShadowSettings {
                        enabled: light.shadows,
                        distance: light.shadow_distance,
                    };
                }
                LightKind::Point | LightKind::Spot
                    if resolved.rig.local.len() < MAX_LOCAL_LIGHTS =>
                {
                    let cone = (light.kind == LightKind::Spot).then(|| {
                        let (inner, outer) = light.cone_degrees();
                        SpotCone {
                            direction: (-back).to_array(),
                            inner_degrees: inner,
                            outer_degrees: outer,
                        }
                    });
                    resolved.rig.local.push(LocalLight {
                        position: matrix.w_axis.truncate().to_array(),
                        color: light.color,
                        intensity: light.intensity,
                        range: light.range,
                        cone,
                    });
                }
                _ => resolved.ignored.push(node.id),
            }
        }
        resolved.rig.validate()?;
        Ok(resolved)
    }
}

impl Project {
    /// The light objects in document order, for a running game (see
    /// [`axiom_game::lights`]); empty for scenes with the legacy rig.
    pub fn scene_lights(&self) -> Vec<axiom_game::lights::SceneLight> {
        use axiom_game::lights::{SceneLight, SceneLightKind};
        self.scene
            .nodes
            .iter()
            .filter_map(|node| {
                let light = self.lights.components.get(&node.id)?;
                Some(SceneLight {
                    node: node.id,
                    kind: match light.kind {
                        LightKind::Directional => SceneLightKind::Directional,
                        LightKind::Point => SceneLightKind::Point,
                        LightKind::Spot => SceneLightKind::Spot,
                    },
                    shadows: light.shadows,
                    shadow_distance: light.shadow_distance,
                })
            })
            .collect()
    }

    /// Lights the renderer uses: light objects when the scene has any,
    /// otherwise the project's legacy light rig.
    pub fn resolved_lights(&self) -> Result<ResolvedLights> {
        if self.lights.is_empty() {
            return Ok(ResolvedLights {
                rig: self.visual.lighting.clone(),
                local_enabled: self.visual.local_enabled,
                shadows: ShadowSettings {
                    enabled: self.visual.shadows,
                    ..ShadowSettings::default()
                },
                ignored: Vec::new(),
            });
        }
        let inactive = self.inactive_objects();
        if inactive.is_empty() {
            return self.lights.resolve(&Scene::new(self.scene.clone())?);
        }
        let shining = Lights {
            components: self
                .lights
                .components
                .iter()
                .filter(|(id, _)| !inactive.contains(id))
                .map(|(&id, light)| (id, *light))
                .collect(),
        };
        shining.resolve(&Scene::new(self.scene.clone())?)
    }

    /// A copy with one light component edited (the node must have a light).
    pub fn stage_light(&self, id: u32, settings: LightSettings) -> Result<Project> {
        settings.validate()?;
        let mut candidate = self.clone();
        let current = candidate
            .lights
            .components
            .get_mut(&id)
            .ok_or_else(|| Error("the object has no light".into()))?;
        *current = settings;
        candidate.validated_scene()?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Transform};

    fn project(lights: &[(u32, LightKind)]) -> Project {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let nodes = (1..=lights.len() as u32 + 1)
            .map(|id| Node {
                id,
                name: format!("N{id}"),
                parent: None,
                transform: Transform {
                    translation: [id as f32, 2.0, 0.0],
                    // Pitched down: -Z turns toward -Y.
                    rotation: [-std::f32::consts::FRAC_PI_2, 0.0, 0.0],
                    ..Transform::default()
                },
                asset: None,
            })
            .collect();
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        for (id, kind) in lights {
            project.empty_nodes.insert(*id);
            project
                .lights
                .components
                .insert(*id, LightSettings::new(*kind));
        }
        project
    }

    #[test]
    fn scenes_without_lights_keep_the_legacy_rig() {
        let project = project(&[]);
        let resolved = project.resolved_lights().unwrap();
        assert_eq!(resolved.rig, project.visual.lighting);
        assert_eq!(resolved.shadows.enabled, project.visual.shadows);
    }

    #[test]
    fn light_objects_drive_the_sun_and_local_lights() {
        let project = project(&[
            (1, LightKind::Directional),
            (2, LightKind::Point),
            (3, LightKind::Spot),
            (4, LightKind::Directional),
        ]);
        project.validated_scene().unwrap();
        let resolved = project.resolved_lights().unwrap();
        // The sun shines down, so the direction toward it points up.
        let up = resolved.rig.directional.direction;
        assert!(up[1] > 0.99, "{up:?}");
        assert!(resolved.shadows.enabled);
        assert_eq!(resolved.rig.local.len(), 2);
        assert_eq!(resolved.rig.local[0].position, [2.0, 2.0, 0.0]);
        assert!(resolved.rig.local[0].cone.is_none());
        let cone = resolved.rig.local[1].cone.unwrap();
        assert!(cone.direction[1] < -0.99);
        assert_eq!((cone.inner_degrees, cone.outer_degrees), (15.0, 20.0));
        assert_eq!(resolved.ignored, [4]);
        // Light components are saved with the project.
        let text = serde_json::to_string(&project).unwrap();
        assert!(text.contains(r#""kind":"spot""#));
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.lights, project.lights);

        let mut sun = LightSettings::new(LightKind::Directional);
        sun.intensity = 5.0;
        let staged = project.stage_light(1, sun).unwrap();
        assert_eq!(staged.lights.components[&1].intensity, 5.0);
        sun.intensity = 64.0;
        assert!(project.stage_light(1, sun).is_err());
        assert!(project.stage_light(5, sun).is_err());
    }

    #[test]
    fn only_point_and_spot_lights_lose_their_sun() {
        let project = project(&[(1, LightKind::Point)]);
        let resolved = project.resolved_lights().unwrap();
        assert_eq!(resolved.rig.directional.intensity, 0.0);
        assert!(!resolved.shadows.enabled);
        let mut wrong = project.clone();
        wrong.empty_nodes.clear();
        assert!(wrong.validated_scene().is_err());
    }
}
