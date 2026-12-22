//! Lights of a running game: where their objects are now, with the colour
//! and strength scripts gave them, while the objects are in the game.
use crate::Game;
use glam::Vec3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneLightKind {
    Directional,
    Point,
    Spot,
}

/// A light object of the scene; its settings are the object's
/// [`LightLook`](crate::LightLook).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneLight {
    pub node: u32,
    pub kind: SceneLightKind,
    /// Shadows cast by the sun.
    pub shadows: bool,
}

/// A light as it shines now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveLight {
    pub kind: SceneLightKind,
    pub shadows: bool,
    pub position: Vec3,
    /// From the light; it shines the other way.
    pub back: Vec3,
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub spot_angle: f32,
}

/// Spot cone half-angles (inner, outer) in degrees for a full cone angle.
pub fn cone_degrees(spot_angle: f32) -> (f32, f32) {
    let outer = (spot_angle / 2.0).clamp(2.0, 89.0);
    let inner = (outer * 0.75).clamp(1.0, outer - 1.0);
    (inner, outer)
}

impl Game {
    /// The lights that shine now.
    pub fn live_lights(&self, lights: &[SceneLight]) -> Vec<LiveLight> {
        lights
            .iter()
            .filter_map(|light| {
                let look = self.look(light.node)?.light.filter(|look| look.on)?;
                let matrix = self.node_world(light.node)?;
                Some(LiveLight {
                    kind: light.kind,
                    shadows: light.shadows,
                    position: matrix.w_axis.truncate(),
                    back: matrix.z_axis.truncate().normalize_or_zero(),
                    color: look.color,
                    intensity: look.intensity,
                    range: look.range,
                    spot_angle: look.spot_angle,
                })
            })
            .filter(|light| light.back != Vec3::ZERO)
            .collect()
    }
}

/// The renderer's lights: the first sun and the local lights nearest to
/// `eye`; whether the sun casts shadows.
#[cfg(feature = "render")]
pub fn light_rig(lights: &[LiveLight], eye: Vec3) -> (axiom_render::lighting::LightRig, bool) {
    use axiom_render::lighting::{LightRig, Lighting, LocalLight, SpotCone, MAX_LOCAL_LIGHTS};
    let sun = lights
        .iter()
        .find(|light| light.kind == SceneLightKind::Directional);
    let mut local: Vec<&LiveLight> = lights
        .iter()
        .filter(|light| light.kind != SceneLightKind::Directional && light.intensity > 0.0)
        .collect();
    if local.len() > MAX_LOCAL_LIGHTS {
        local.sort_by(|a, b| {
            let distance = |light: &LiveLight| light.position.distance(eye) - light.range;
            distance(a).total_cmp(&distance(b))
        });
        local.truncate(MAX_LOCAL_LIGHTS);
    }
    let rig = LightRig {
        directional: sun.map_or(
            Lighting {
                intensity: 0.0,
                ..Lighting::default()
            },
            |sun| Lighting {
                direction: sun.back.to_array(),
                color: sun.color,
                intensity: sun.intensity.min(32.0),
            },
        ),
        local: local
            .into_iter()
            .map(|light| LocalLight {
                position: light.position.to_array(),
                color: light.color,
                intensity: light.intensity,
                range: light.range,
                cone: (light.kind == SceneLightKind::Spot).then(|| {
                    let (inner_degrees, outer_degrees) = cone_degrees(light.spot_angle);
                    SpotCone {
                        direction: (-light.back).to_array(),
                        inner_degrees,
                        outer_degrees,
                    }
                }),
            })
            .collect(),
    };
    (rig, sun.is_some_and(|sun| sun.shadows))
}
