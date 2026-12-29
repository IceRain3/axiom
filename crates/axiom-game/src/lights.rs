//! Lights of a running game: where their objects are now, with the colour
//! and strength scripts gave them, while the objects are in the game.
use crate::Game;
#[cfg(feature = "render")]
use axiom_render::shadows::ShadowSettings;
#[cfg(feature = "render")]
use glam::Mat4;
use glam::Vec3;
#[cfg(feature = "render")]
use std::cmp::Reverse;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneLightKind {
    Directional,
    Point,
    Spot,
}

/// A light object of the scene; its settings are the object's
/// [`LightLook`](crate::LightLook).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneLight {
    pub node: u32,
    pub kind: SceneLightKind,
    /// Shadows cast by the sun.
    pub shadows: bool,
    /// How far from the camera they reach, metres.
    pub shadow_distance: f32,
}

/// A light as it shines now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveLight {
    pub kind: SceneLightKind,
    pub shadows: bool,
    /// How far from the camera they reach, metres.
    pub shadow_distance: f32,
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
        let places = self.places();
        lights
            .iter()
            .filter_map(|light| {
                let look = self.look(light.node)?.light.filter(|look| look.on)?;
                let matrix = places.world(light.node)?;
                Some(LiveLight {
                    kind: light.kind,
                    shadows: light.shadows,
                    shadow_distance: light.shadow_distance,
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

/// A brightness that sorts.
#[cfg(feature = "render")]
#[derive(PartialEq)]
struct Brightness(f32);

#[cfg(feature = "render")]
impl Eq for Brightness {}

#[cfg(feature = "render")]
impl Ord for Brightness {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[cfg(feature = "render")]
impl PartialOrd for Brightness {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether a ball can be seen through a camera (true when in doubt).
#[cfg(feature = "render")]
fn sphere_in_view(view_projection: Mat4, centre: Vec3, radius: f32) -> bool {
    let [x, y, z, w] = [0, 1, 2, 3].map(|row| view_projection.row(row));
    [w + x, w - x, w + y, w - y, z, w - z]
        .into_iter()
        .all(|plane| {
            let distance = plane.dot(centre.extend(1.0));
            // A broken matrix hides nothing.
            distance.is_nan() || distance >= -radius * plane.truncate().length()
        })
}

/// The renderer's lights: the suns, the brightest first, and the local lights
/// that shine brightest at `eye`; the shadows of the first sun.
#[cfg(feature = "render")]
pub fn light_rig(
    lights: &[LiveLight],
    eye: Vec3,
) -> (axiom_render::lighting::LightRig, ShadowSettings) {
    view_light_rig(lights, eye, None)
}

/// Like [`light_rig`], for a camera: lights that reach nothing in its view
/// give way to the ones that do.
#[cfg(feature = "render")]
pub fn view_light_rig(
    lights: &[LiveLight],
    eye: Vec3,
    view_projection: Option<Mat4>,
) -> (axiom_render::lighting::LightRig, ShadowSettings) {
    use axiom_render::lighting::{
        choose_suns, LightRig, Lighting, LocalLight, SpotCone, MAX_LOCAL_LIGHTS, UNIFORM_LIGHTS,
    };
    let suns: Vec<&LiveLight> = lights
        .iter()
        .filter(|light| light.kind == SceneLightKind::Directional && light.intensity > 0.0)
        .collect();
    let shining = |sun: &LiveLight| Lighting {
        direction: sun.back.to_array(),
        color: sun.color,
        intensity: sun.intensity.min(32.0),
    };
    let all = suns.iter().map(|sun| (shining(sun), sun.shadows));
    let (first, others) = choose_suns(all);
    let sun = first.map(|at| suns[at]);
    let mut local: Vec<&LiveLight> = lights
        .iter()
        .filter(|light| light.kind != SceneLightKind::Directional && light.intensity > 0.0)
        .collect();
    if local.len() > UNIFORM_LIGHTS {
        // In view first, then by brightness seen from the camera. The range
        // does not count: a wide lamp far away is not worth a near small one.
        local.sort_by_cached_key(|light| {
            let hidden = view_projection
                .is_some_and(|view| !sphere_in_view(view, light.position, light.range));
            let color = light.color.into_iter().fold(0.0, f32::max);
            let distance = light.position.distance_squared(eye).max(0.25);
            (
                hidden,
                Reverse(Brightness(light.intensity * color / distance)),
            )
        });
        local.truncate(MAX_LOCAL_LIGHTS);
    }
    let rig = LightRig {
        directional: sun.map_or(
            Lighting {
                intensity: 0.0,
                ..Lighting::default()
            },
            shining,
        ),
        local: local
            .into_iter()
            .map(|light| LocalLight {
                position: light.position.to_array(),
                color: light.color,
                intensity: light.intensity.min(128.0),
                range: light.range.clamp(0.1, 1000.0),
                cone: (light.kind == SceneLightKind::Spot).then(|| {
                    let (inner_degrees, outer_degrees) = cone_degrees(light.spot_angle);
                    SpotCone {
                        direction: (-light.back).to_array(),
                        inner_degrees,
                        outer_degrees,
                    }
                }),
                shadows: light.shadows,
            })
            // One that is lost far outside of the world lights nothing.
            .filter(|light| light.validate().is_ok())
            .collect(),
        more: others.into_iter().map(|at| shining(suns[at])).collect(),
    };
    let shadows = sun.map_or(ShadowSettings::default(), |sun| ShadowSettings {
        enabled: sun.shadows,
        distance: sun.shadow_distance,
        ..ShadowSettings::default()
    });
    (rig, shadows)
}

/// Tells once when a running game has more suns than shine, as when scripts
/// make them.
#[cfg(feature = "render")]
#[derive(Debug, Default)]
pub struct SunWatch {
    told: bool,
}

#[cfg(feature = "render")]
fn suns_of(lights: &[LiveLight]) -> usize {
    let shines = |light: &&LiveLight| {
        matches!(light.kind, SceneLightKind::Directional) && light.intensity > 0.0
    };
    lights.iter().filter(shines).count()
}

#[cfg(feature = "render")]
impl SunWatch {
    /// For a game that was told of the lights it begins with already.
    pub fn after(lights: &[LiveLight]) -> Self {
        Self {
            told: suns_of(lights) > axiom_render::lighting::MAX_SUNS,
        }
    }

    /// What to tell about the lights there are now.
    pub fn look(&mut self, lights: &[LiveLight]) -> Option<String> {
        use axiom_render::lighting::MAX_SUNS;
        let count = suns_of(lights);
        if self.told || count <= MAX_SUNS {
            return None;
        }
        self.told = true;
        Some(format!("at most {MAX_SUNS} directional lights shine at once, the brightest ones; the scene has {count}: switch some off"))
    }
}

#[cfg(all(test, feature = "render"))]
mod tests {
    use super::*;

    fn lamp(position: [f32; 3], range: f32, intensity: f32) -> LiveLight {
        LiveLight {
            kind: SceneLightKind::Point,
            shadows: false,
            shadow_distance: 80.0,
            position: Vec3::from_array(position),
            back: Vec3::Z,
            color: [1.0; 3],
            intensity,
            range,
            spot_angle: 60.0,
        }
    }

    fn places(rig: axiom_render::lighting::LightRig) -> Vec<[f32; 3]> {
        rig.local.iter().map(|light| light.position).collect()
    }

    #[test]
    fn near_and_bright_lamps_shine_before_far_wide_ones() {
        // Lamps of the next rooms with a wide range, and small ones here.
        let far = (0..8).map(|n| lamp([12.0 + n as f32, 2.0, 0.0], 12.0, 2.0));
        let near = (0..4).map(|n| lamp([n as f32 - 2.0, 2.0, -4.0], 3.5, 2.0));
        let lights: Vec<_> = far.chain(near).collect();
        let chosen = places(light_rig(&lights, Vec3::ZERO).0);
        assert_eq!(chosen.len(), 12, "all shine");
        assert!(chosen[..4].iter().all(|place| place[2] == -4.0));
        // A strong lamp counts from farther away.
        let mut lights = lights;
        lights.push(lamp([0.0, 0.0, -30.0], 60.0, 5000.0));
        assert_eq!(
            places(light_rig(&lights, Vec3::ZERO).0)[0],
            [0.0, 0.0, -30.0]
        );
    }

    #[test]
    fn lamps_out_of_view_give_way() {
        let camera = axiom_render::scene3d::Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let view = camera.view_projection(1.5).ok();
        let behind = (0..8).map(|n| lamp([n as f32 - 4.0, 0.0, 5.0], 3.0, 9.0));
        let ahead = (0..3).map(|n| lamp([n as f32, 0.0, -20.0], 3.0, 1.0));
        let mut lights: Vec<_> = behind.chain(ahead).collect();
        let chosen = places(view_light_rig(&lights, Vec3::ZERO, view).0);
        assert!(chosen[..3].iter().all(|place| place[2] == -20.0));
        assert_eq!(chosen.len(), 11);
        // Behind the camera, but its light reaches into the view.
        lights.push(lamp([0.0, 0.0, 2.0], 8.0, 1.0));
        let chosen = places(view_light_rig(&lights, Vec3::ZERO, view).0);
        assert_eq!(chosen[0], [0.0, 0.0, 2.0]);
    }

    #[test]
    fn suns_of_scripts_are_told_of_once() {
        let sun = |intensity: f32| LiveLight {
            kind: SceneLightKind::Directional,
            ..lamp([0.0; 3], 1.0, intensity)
        };
        let lamps = vec![lamp([0.0; 3], 1.0, 1.0); 9];
        let mut watch = SunWatch::default();
        assert_eq!(watch.look(&[sun(1.0)]), None);
        assert_eq!(watch.look(&lamps), None);
        assert_eq!(watch.look(&vec![sun(1.0); 4]), None);
        let dark = [vec![sun(1.0); 4], vec![sun(0.0); 2]].concat();
        assert_eq!(watch.look(&dark), None, "those that are off");
        let told = watch.look(&vec![sun(1.0); 6]).unwrap();
        assert!(
            told.contains("at most 4") && told.contains("has 6"),
            "{told}"
        );
        assert_eq!(watch.look(&vec![sun(1.0); 6]), None);
        assert_eq!(watch.look(&vec![sun(1.0); 7]), None);
        // Scripts made them before anybody looked for the first time.
        assert!(SunWatch::default().look(&vec![sun(1.0); 6]).is_some());
        // The scene had them, and that was told when it started.
        let mut watch = SunWatch::after(&vec![sun(1.0); 6]);
        assert_eq!(watch.look(&vec![sun(1.0); 7]), None);
    }

    #[test]
    fn all_suns_shine_and_the_brightest_has_shadows() {
        let sun = |intensity: f32, shadows: bool| LiveLight {
            kind: SceneLightKind::Directional,
            shadows,
            shadow_distance: intensity * 10.0,
            ..lamp([0.0; 3], 1.0, intensity)
        };
        let of = |suns: &[LiveLight]| {
            let (rig, shadows) = light_rig(suns, Vec3::ZERO);
            rig.validate().unwrap();
            let more: Vec<f32> = rig.more.iter().map(|sun| sun.intensity).collect();
            (rig.directional.intensity, more, shadows.enabled)
        };
        assert_eq!(
            of(&[sun(1.0, true), sun(3.0, true)]),
            (3.0, vec![1.0], true)
        );
        // A brighter one without shadows does not take them away.
        assert_eq!(
            of(&[sun(1.0, true), sun(3.0, false)]),
            (1.0, vec![3.0], true)
        );
        assert_eq!(
            of(&[sun(1.0, false), sun(3.0, false)]),
            (3.0, vec![1.0], false)
        );
        assert_eq!(of(&[sun(0.0, true), sun(2.0, false)]), (2.0, vec![], false));
        assert_eq!(of(&[]), (0.0, vec![], false));
        let many: Vec<_> = (1..=6).map(|at| sun(at as f32, false)).collect();
        assert_eq!(
            of(&many),
            (6.0, vec![5.0, 4.0, 3.0], false),
            "the brightest four"
        );
    }
}
