//! Shadows of point and spot lights: which lamps have them, and the views
//! from each lamp their maps are drawn with. A spot light has one map, a
//! point light one for each side of a cube around it.
use crate::lighting::LocalLight;
use crate::scene3d::Camera3d;
use glam::{Mat4, Vec3};

/// Texels on a side of a map.
pub const LAMP_SHADOW_RESOLUTION: u32 = 1024;
/// Maps at once, 4 MiB each: five point lights and two spot lights, or 32
/// spot lights.
pub const MAX_LAMP_MAPS: usize = 32;
/// The sides of a cube, as the shader finds them.
const SIDES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
];
/// Texels a side of a cube shows beyond itself, for soft edges there.
const RIM: f32 = 4.0;

/// What to say when some lamps have to do without.
pub fn told(lamps: usize) -> String {
    format!("{MAX_LAMP_MAPS} shadow maps of lamps are drawn at once, one for a spot light and six for a point light: {lamps} lamps have no shadows now, turn them off where they do not matter")
}

/// The maps of the lamps of a frame.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LampMaps {
    /// Of each lamp its first map counted from one; 0: it has none.
    pub first: Vec<u32>,
    /// World to clip space for each map (depth 0..1, 0 at the lamp).
    pub views: Vec<Mat4>,
    /// Where the lamp of a map is and how far it reaches.
    pub reach: Vec<(Vec3, f32)>,
    /// Lamps that want shadows and got none: there are too many.
    pub left_out: usize,
}

fn views(light: &LocalLight) -> Vec<Mat4> {
    let eye = Vec3::from_array(light.position);
    let far = light.range.max(0.1);
    let near = (far * 0.002).clamp(0.01, 0.1);
    let look = |angle: f32, ahead: Vec3, up: Vec3| {
        Mat4::perspective_rh(angle, 1.0, near, far) * Mat4::look_to_rh(eye, ahead, up)
    };
    match light.cone {
        Some(cone) => {
            let ahead = Vec3::from_array(cone.direction).normalize_or(Vec3::NEG_Y);
            let up = match ahead.y.abs() > 0.9 {
                true => Vec3::X,
                false => Vec3::Y,
            };
            // A little wider than the light, for soft edges at its rim.
            let angle = (cone.outer_degrees * 2.0 + 2.0).min(179.0);
            vec![look(angle.to_radians(), ahead, up)]
        }
        None => {
            let wide = 1.0 + 2.0 * RIM / LAMP_SHADOW_RESOLUTION as f32;
            let angle = 2.0 * wide.atan();
            SIDES.map(|(ahead, up)| look(angle, ahead, up)).to_vec()
        }
    }
}

impl LampMaps {
    /// Give maps to the lamps that count most for a camera: those whose light
    /// reaches into its view, the brightest from where it is first.
    pub fn of(lights: &[LocalLight], camera: &Camera3d, view_projection: Mat4) -> Self {
        let mut maps = Self {
            first: vec![0; lights.len()],
            ..Self::default()
        };
        let eye = Vec3::from_array(camera.eye);
        let planes: Vec<glam::Vec4> = {
            let [x, y, z, w] = [0, 1, 2, 3].map(|row| view_projection.row(row));
            vec![w + x, w - x, w + y, w - y, z]
        };
        let seen = |light: &LocalLight| {
            let place = Vec3::from_array(light.position).extend(1.0);
            let apart =
                |plane: &glam::Vec4| plane.dot(place) < -light.range * plane.truncate().length();
            !planes.iter().any(apart)
        };
        let wants = |light: &LocalLight| light.shadows && light.intensity > 0.0 && seen(light);
        let mut wanted: Vec<(f32, usize)> = lights
            .iter()
            .enumerate()
            .filter(|(_, light)| wants(light))
            .map(|(at, light)| {
                let away = Vec3::from_array(light.position)
                    .distance_squared(eye)
                    .max(0.25);
                let bright = light.intensity * light.color.into_iter().fold(0.0, f32::max);
                (bright / away, at)
            })
            .collect();
        // Those that are alike stay in their order.
        wanted.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, at) in wanted {
            let light = &lights[at];
            let count = if light.cone.is_some() { 1 } else { SIDES.len() };
            if maps.views.len() + count > MAX_LAMP_MAPS {
                maps.left_out += 1;
                continue;
            }
            maps.first[at] = maps.views.len() as u32 + 1;
            maps.views.extend(views(light));
            let reach = (Vec3::from_array(light.position), light.range);
            maps.reach.resize(maps.views.len(), reach);
        }
        maps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lighting::SpotCone;

    fn lamp(position: [f32; 3], spot: bool) -> LocalLight {
        LocalLight {
            position,
            color: [1.0; 3],
            intensity: 5.0,
            range: 10.0,
            cone: spot.then_some(SpotCone {
                direction: [0.0, -1.0, 0.0],
                inner_degrees: 20.0,
                outer_degrees: 30.0,
            }),
            shadows: true,
        }
    }

    fn of(lights: &[LocalLight]) -> LampMaps {
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        LampMaps::of(lights, &camera, camera.view_projection(1.0).unwrap())
    }

    #[test]
    fn the_nearest_lamps_get_maps() {
        let far = |at: u32| [0.0, 0.0, -3.0 * at as f32];
        let mut lights: Vec<_> = (1..=7).rev().map(|at| lamp(far(at), false)).collect();
        lights.push(lamp([0.0, 0.0, -40.0], true));
        lights[6].shadows = false;
        let maps = of(&lights);
        // Five of the six that want some; what is left goes to a small one.
        assert_eq!(maps.views.len(), 31);
        assert_eq!((maps.first[6], maps.first[5], maps.first[4]), (0, 1, 7));
        assert_eq!((maps.first[0], maps.first[7]), (0, 31));
        assert_eq!(maps.left_out, 1);
        // Behind the camera, out of its reach.
        let maps = of(&[lamp([0.0, 0.0, 50.0], true)]);
        assert_eq!((maps.first[0], maps.left_out), (0, 0));
    }

    #[test]
    fn the_sides_of_a_cube_see_everything_around() {
        let maps = of(&[lamp([1.0, 2.0, -3.0], false)]);
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        for _ in 0..500 {
            let way = Vec3::new(random(), random(), random()).normalize_or(Vec3::X) * 4.0;
            // The side the shader takes.
            let long = way.abs();
            let side = if long.x >= long.y && long.x >= long.z {
                usize::from(way.x < 0.0)
            } else if long.y >= long.z {
                2 + usize::from(way.y < 0.0)
            } else {
                4 + usize::from(way.z < 0.0)
            };
            let clip = maps.views[side] * (Vec3::new(1.0, 2.0, -3.0) + way).extend(1.0);
            let place = clip.truncate() / clip.w;
            assert!(
                clip.w > 0.0 && place.x.abs() < 1.0 && place.y.abs() < 1.0,
                "{way}"
            );
            assert!((0.0..1.0).contains(&place.z));
        }
    }
}
