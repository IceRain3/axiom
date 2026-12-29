//! Shadows of the sun around the camera, independent of GPU access.
//!
//! What the camera sees up to `distance` is cut into slices, each with a
//! shadow map of its own: near ones cover little ground and are sharp. The
//! maps move with the camera in whole texels, so that shadows of things
//! that stand still do not shimmer.
use crate::lighting::Lighting;
use crate::scene3d::Camera3d;
use axiom_core::{Error, Result};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

/// Texels on a side of one shadow map at first.
pub const SHADOW_RESOLUTION: u32 = 2048;
/// Slices of the view, each with a map.
pub const SHADOW_CASCADES: usize = 4;
/// How far the sun's shadows reach from the camera at first, metres.
pub const DEFAULT_SHADOW_DISTANCE: f32 = 80.0;
/// Things this far outside a slice toward the sun still throw shadows in it.
const CASTER_REACH: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShadowSettings {
    pub enabled: bool,
    /// Metres from the camera, 5..1000. Shadows fade out in the last tenth.
    pub distance: f32,
    /// Texels on a side of a map, 256..8192: more are sharper and slower.
    #[serde(default = "resolution")]
    pub resolution: u32,
}

fn resolution() -> u32 {
    SHADOW_RESOLUTION
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            distance: DEFAULT_SHADOW_DISTANCE,
            resolution: SHADOW_RESOLUTION,
        }
    }
}

/// The shadow map of one slice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cascade {
    /// World to clip space (depth 0..1, 0 toward the sun).
    pub view_projection: Mat4,
    /// Metres a texel covers.
    pub texel: f32,
    /// Metres between depth 0 and 1.
    pub depth: f32,
}

impl ShadowSettings {
    pub fn validate(&self) -> Result<()> {
        if !(5.0..=1000.0).contains(&self.distance) {
            return Err(Error("shadow distance is 5…1000 metres".into()));
        }
        if !(256..=8192).contains(&self.resolution) {
            return Err(Error("a shadow map has 256…8192 texels on a side".into()));
        }
        Ok(())
    }

    /// Far ends of the slices: between equal and equally growing ones.
    fn splits(&self) -> [f32; SHADOW_CASCADES] {
        let near = 0.5f32;
        std::array::from_fn(|index| {
            let part = (index + 1) as f32 / SHADOW_CASCADES as f32;
            let growing = near * (self.distance / near).powf(part);
            growing * 0.7 + self.distance * part * 0.3
        })
    }

    /// The maps for a camera, the sharpest first.
    pub fn cascades(
        &self,
        light: Lighting,
        camera: &Camera3d,
        aspect: f32,
    ) -> Result<[Cascade; SHADOW_CASCADES]> {
        self.validate()?;
        light.validate()?;
        camera.view_projection(aspect)?;
        let sun = Vec3::from_array(light.direction).normalize();
        let up = if sun.dot(Vec3::Y).abs() > 0.99 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        // Only a turn: places are measured from the centre of the world, in
        // whole texels.
        let turn = Mat4::look_at_rh(sun, Vec3::ZERO, up);
        let turn = Mat4::from_mat3(glam::Mat3::from_mat4(turn));
        let eye = Vec3::from_array(camera.eye);
        let forward = (Vec3::from_array(camera.target) - eye).normalize();
        let half = (camera.fov_degrees.to_radians() * 0.5).tan();
        let corner = half * half * (1.0 + aspect * aspect);
        let mut from = 0.0;
        Ok(self.splits().map(|to| {
            // The ball around a slice does not change when the camera turns.
            let (middle, radius) = match camera.orthographic {
                None => {
                    let middle = ((from + to) * 0.5 * (1.0 + corner)).min(to);
                    (middle, ((to - middle).powi(2) + to * to * corner).sqrt())
                }
                // As wide near as far.
                Some(half) => {
                    let side = half * half * (1.0 + aspect * aspect);
                    let deep = (to - from) * 0.5;
                    ((from + to) * 0.5, (deep * deep + side).sqrt())
                }
            };
            // Room for the filter and for moving in whole texels.
            let radius = radius * (1.0 + 8.0 / self.resolution as f32);
            let texel = 2.0 * radius / self.resolution as f32;
            let center = turn.transform_point3(eye + forward * middle);
            let x = (center.x / texel).floor() * texel;
            let y = (center.y / texel).floor() * texel;
            from = to;
            let depth = 2.0 * radius + CASTER_REACH;
            let projection = Mat4::orthographic_rh(
                x - radius,
                x + radius,
                y - radius,
                y + radius,
                -center.z - radius - CASTER_REACH,
                -center.z + radius,
            );
            Cascade {
                view_projection: projection * turn,
                texel,
                depth,
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: ShadowSettings = ShadowSettings {
        enabled: true,
        distance: DEFAULT_SHADOW_DISTANCE,
        resolution: SHADOW_RESOLUTION,
    };

    fn sun(direction: [f32; 3]) -> Lighting {
        Lighting {
            direction,
            ..Lighting::default()
        }
    }

    fn camera(eye: Vec3, forward: Vec3) -> Camera3d {
        Camera3d {
            eye: eye.to_array(),
            target: (eye + forward).to_array(),
            fov_degrees: 60.0,
            ..Default::default()
        }
    }

    #[test]
    fn slices_cover_the_view_anywhere_and_near_ones_are_sharper() {
        for direction in [[0.6, 1.0, 0.4], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]] {
            for eye in [Vec3::new(0.0, 2.0, 0.0), Vec3::new(5000.0, 40.0, -900.0)] {
                let forward = Vec3::new(0.7, -0.2, -0.6).normalize();
                let aspect = 16.0 / 9.0;
                let view = camera(eye, forward);
                let maps = ON.cascades(sun(direction), &view, aspect).unwrap();
                assert!(maps.windows(2).all(|pair| pair[0].texel < pair[1].texel));
                assert!(maps[0].texel < 0.012, "{}", maps[0].texel);
                // Everything seen up to the distance is in a map.
                let inverse = view.view_projection(aspect).unwrap().inverse();
                for step in 1..=40 {
                    let depth = ON.distance * step as f32 / 40.0 * 0.999;
                    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (0.0, 0.0), (1.0, 1.0)] {
                        let far = inverse.project_point3(Vec3::new(x, y, 0.99)) - eye;
                        let point = eye + far * (depth / far.dot(forward));
                        let clip = maps.map(|map| map.view_projection.project_point3(point));
                        assert!(
                            clip.iter()
                                .any(|p| p.abs().max_element() <= 1.0 && p.z >= 0.0),
                            "{direction:?} {eye} {depth}: {clip:?}"
                        );
                        // A roof far above it is in the same map, nearer to
                        // the sun.
                        let above = point + Vec3::from_array(direction).normalize() * 100.0;
                        for (map, p) in maps.iter().zip(clip) {
                            if p.abs().max_element() <= 1.0 && p.z >= 0.0 {
                                let roof = map.view_projection.project_point3(above);
                                assert!(roof.z < p.z && roof.z >= 0.0, "{roof} {p}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn maps_move_in_whole_texels_and_keep_their_size() {
        let light = sun([0.5, 1.0, 0.3]);
        let point = Vec3::new(12.0, 0.0, -30.0);
        let place = |eye: Vec3, forward: Vec3| {
            let maps = ON.cascades(light, &camera(eye, forward), 1.6).unwrap();
            maps.map(|map| {
                let clip = map.view_projection.project_point3(point);
                let texels = clip.truncate() * 0.5 * SHADOW_RESOLUTION as f32;
                (texels, map.texel)
            })
        };
        let start = place(Vec3::new(10.0, 1.7, -20.0), -Vec3::Z);
        for step in 1..50 {
            let shift = step as f32 * 0.037;
            let eye = Vec3::new(10.0 + shift, 1.7, -20.0 - shift * 0.5);
            let forward = Vec3::new(shift * 0.3, -0.1, -1.0).normalize();
            for (now, before) in place(eye, forward).iter().zip(&start) {
                let moved = now.0 - before.0;
                let off = (moved - moved.round()).abs().max_element();
                assert!(off < 0.02, "moved by {moved} texels");
                assert!((now.1 - before.1).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn invalid_distances_are_rejected() {
        assert!(!ShadowSettings::default().enabled);
        for distance in [0.0, 4.0, 1001.0, f32::NAN] {
            let settings = ShadowSettings { distance, ..ON };
            assert!(settings.validate().is_err());
        }
    }
}
