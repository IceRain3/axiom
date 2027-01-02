//! What shiny things reflect and what light comes from all around: the sky
//! or the background of the scene, or a procedural studio. Convolved on the
//! processor.
use crate::effects::SkyDraw;
use axiom_core::{Error, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const SPECULAR_SIZE: u32 = 64;
pub const SPECULAR_LEVELS: u32 = 7;
pub const DIFFUSE_SIZE: u32 = 16;
pub const RADIANCE_SCALE: f32 = 8.0;
const SAMPLES: u32 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentSettings {
    pub enabled: bool,
    pub intensity: f32,
    /// Of the studio; a sky has its own.
    pub rotation_degrees: f32,
    /// How much what stands in the way of a reflection takes the sky out of
    /// it, 0 (nothing does) to 1.
    #[serde(default = "whole", skip_serializing_if = "is_whole")]
    pub occlusion: f32,
    #[serde(default, skip_serializing_if = "Reflections::is_usual")]
    pub reflections: Reflections,
    /// Scenes saved before there was a choice reflect the studio.
    #[serde(default = "studio_of_old")]
    pub source: EnvironmentSource,
}

/// How finely reflections of the picture itself are looked for, in shiny
/// places: floors, metal, lamps in them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reflections {
    /// Only the sky is reflected.
    Off,
    /// A quarter of the pixels, few steps.
    Low,
    /// A quarter of the pixels.
    #[default]
    Medium,
    /// Each pixel, more steps.
    High,
}

impl Reflections {
    /// From the least to the most.
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// The level of a number, 0 to 3.
    pub fn level(level: u32) -> Self {
        Self::ALL[(level as usize).min(3)]
    }

    /// 0 to 3.
    pub fn number(self) -> u32 {
        self as u32
    }

    /// Pixels of the picture, each way, for one that is looked at.
    #[cfg(feature = "gpu")]
    pub(crate) fn scale(self) -> u32 {
        match self {
            Self::High => 1,
            _ => 2,
        }
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn steps(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 8,
            Self::Medium => 14,
            Self::High => 24,
        }
    }

    fn is_usual(&self) -> bool {
        *self == Self::default()
    }
}

/// What is around a scene.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentSource {
    /// What the camera shows behind it: its sky or colour.
    #[default]
    Sky,
    /// A room with three lamps, for showing things.
    Studio,
}

fn studio_of_old() -> EnvironmentSource {
    EnvironmentSource::Studio
}

/// What the camera shows behind the scene, as the light it sends.
#[derive(Debug, Clone)]
pub enum Surroundings {
    Color([f32; 3]),
    Sky(SkyDraw, Option<Arc<Panorama>>),
}

impl PartialEq for Surroundings {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Color(a), Self::Color(b)) => a == b,
            (Self::Sky(a, one), Self::Sky(b, other)) => {
                let same = match (one, other) {
                    (Some(one), Some(other)) => Arc::ptr_eq(one, other),
                    (one, other) => one.is_none() && other.is_none(),
                };
                a == b && same
            }
            _ => false,
        }
    }
}

/// A small copy of a panorama of the sky, in amounts of light.
#[derive(Debug, Clone, PartialEq)]
pub struct Panorama {
    pixels: Vec<Vec3>,
}

impl Panorama {
    const WIDTH: usize = 128;
    const HEIGHT: usize = 64;

    pub fn new(picture: &axiom_assets::Texture) -> Self {
        let light: Vec<f32> = (0..=255)
            .map(|value| {
                let part = value as f32 / 255.0;
                match part <= 0.04045 {
                    true => part / 12.92,
                    false => ((part + 0.055) / 1.055).powf(2.4),
                }
            })
            .collect();
        let (width, height) = (picture.width as usize, picture.height as usize);
        // Four by four places of each cell.
        const PLACES: usize = 4;
        let pixels = (0..Self::WIDTH * Self::HEIGHT).map(|cell| {
            let (x, y) = (cell % Self::WIDTH, cell / Self::WIDTH);
            let mut sum = Vec3::ZERO;
            for place in 0..PLACES * PLACES {
                let along = |cell: usize, place: usize, cells: usize, size: usize| {
                    (cell * PLACES + place) * size / (cells * PLACES)
                };
                let column = along(x, place % PLACES, Self::WIDTH, width);
                let row = along(y, place / PLACES, Self::HEIGHT, height);
                let at = (row * width + column) * 4;
                if let Some([r, g, b]) = picture.rgba.get(at..at + 3).and_then(|p| p.first_chunk())
                {
                    sum += Vec3::from_array([r, g, b].map(|part| light[usize::from(*part)]));
                }
            }
            sum / (PLACES * PLACES) as f32
        });
        Self {
            pixels: pixels.collect(),
        }
    }

    /// As the sky's shader takes it.
    fn at(&self, ray: Vec3) -> Vec3 {
        let u = ray.x.atan2(-ray.z) / std::f32::consts::TAU + 0.5;
        let v = ray.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        let x = u * Self::WIDTH as f32 - 0.5;
        let y = (v * Self::HEIGHT as f32 - 0.5).clamp(0.0, Self::HEIGHT as f32 - 1.0);
        let (left, top) = (x.floor(), y.floor());
        let get = |dx: i32, dy: usize| {
            let column = (left as i32 + dx).rem_euclid(Self::WIDTH as i32) as usize;
            let row = (top as usize + dy).min(Self::HEIGHT - 1);
            self.pixels[row * Self::WIDTH + column]
        };
        let upper = get(0, 0).lerp(get(1, 0), x - left);
        upper.lerp(get(0, 1).lerp(get(1, 1), x - left), y - top)
    }
}

impl Surroundings {
    /// The light that comes from there.
    fn radiance(&self, ray: Vec3) -> Vec3 {
        match self {
            Self::Color(color) => Vec3::from_array(*color),
            Self::Sky(sky, panorama) => {
                let [top, horizon, bottom] = [sky.top, sky.horizon, sky.bottom].map(Vec3::from);
                let light = match panorama {
                    Some(panorama) => {
                        let (s, c) = sky.rotation.sin_cos();
                        let ray = Vec3::new(c * ray.x - s * ray.z, ray.y, s * ray.x + c * ray.z);
                        panorama.at(ray)
                    }
                    None if ray.y >= 0.0 => horizon.lerp(top, ray.y.powf(0.6)),
                    None => horizon.lerp(bottom, (-ray.y).powf(0.4)),
                };
                light * Vec3::from(sky.tint) * sky.exposure
            }
        }
    }

    /// The levels a renderer takes, specular ones and the diffuse one, in
    /// halves: the dark of a night has steps that are not seen.
    pub fn bake(&self) -> Vec<Vec<u8>> {
        in_parallel(|size, roughness| {
            let mut pixels = Vec::with_capacity((size * size * 48) as usize);
            for (face, u, v) in places(size) {
                let color = match self {
                    Self::Color(color) => Vec3::from_array(*color),
                    Self::Sky(..) => {
                        convolve(direction(face, u, v), roughness, |ray| self.radiance(ray))
                    }
                };
                for part in (color / RADIANCE_SCALE).extend(1.0).to_array() {
                    pixels.extend_from_slice(&half(part.clamp(0.0, 1.0)).to_le_bytes());
                }
            }
            pixels
        })
    }
}

/// A number from 0 to 1 in sixteen bits.
fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let exponent = (bits >> 23) as i32 - 127 + 15;
    if exponent <= 0 {
        // Less than any that is not seen as black.
        return 0;
    }
    ((exponent as u32) << 10 | (bits >> 13 & 0x3ff)) as u16
}

/// Side of [`reflection_table`].
pub const TABLE_SIZE: u32 = 32;

/// How much of what is around a surface sends to the eye: the parts to take
/// times the reflection it has face to face, and by itself. Across the root
/// of the cosine to the eye, as most happens at flat angles; down the
/// roughness; the outermost texels are of 0 and of 1. Four half floats a
/// texel.
pub fn reflection_table() -> &'static [u8] {
    // Worked out beforehand: at every start it would take a tenth of a
    // second. A test makes it (AXIOM_WRITE_TABLE=1) and compares it.
    include_bytes!("reflections.bin")
}

/// Faces and places on them, in the order of their pixels.
fn places(size: u32) -> impl Iterator<Item = (usize, f32, f32)> {
    let at = move |index: u32| (index as f32 + 0.5) * 2.0 / size as f32 - 1.0;
    let rows = (0..6).flat_map(move |face| (0..size).map(move |y| (face, y)));
    rows.flat_map(move |(face, y)| (0..size).map(move |x| (face, at(x), at(y))))
}

/// All levels side by side.
fn in_parallel(level: impl Fn(u32, Option<f32>) -> Vec<u8> + Sync) -> Vec<Vec<u8>> {
    let sharp = (0..SPECULAR_LEVELS).map(|level| {
        let roughness = level as f32 / (SPECULAR_LEVELS - 1) as f32;
        ((SPECULAR_SIZE >> level).max(1), Some(roughness))
    });
    let levels: Vec<_> = sharp.chain([(DIFFUSE_SIZE, None)]).collect();
    let level = &level;
    std::thread::scope(|scope| {
        let baking: Vec<_> = (levels.into_iter())
            .map(|(size, roughness)| scope.spawn(move || level(size, roughness)))
            .collect();
        (baking.into_iter())
            .map(|baked| match baked.join() {
                Ok(pixels) => pixels,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    })
}

fn whole() -> f32 {
    1.0
}

fn is_whole(value: &f32) -> bool {
    *value == whole()
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            intensity: 1.0,
            rotation_degrees: 0.0,
            occlusion: whole(),
            reflections: Reflections::default(),
            source: EnvironmentSource::Sky,
        }
    }
}

impl EnvironmentSettings {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=4.0).contains(&self.intensity)
            || !(-360.0..=360.0).contains(&self.rotation_degrees)
            || !(0.0..=1.0).contains(&self.occlusion)
        {
            return Err(Error("invalid environment settings".into()));
        }
        Ok(())
    }
}

/// Directions match the GPU cube face order +X, -X, +Y, -Y, +Z, -Z.
fn direction(face: usize, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    }
    .normalize()
}

fn panel(ray: Vec3, axis: Vec3, horizontal: f32, vertical: f32) -> f32 {
    let n = axis.normalize();
    let t = Vec3::Y.cross(n).normalize();
    let b = n.cross(t);
    if ray.dot(n) <= 0.0 {
        return 0.0;
    }
    let x = ray.dot(t) / horizontal;
    let y = ray.dot(b) / vertical;
    (-(x.powi(8) + y.powi(8))).exp()
}

/// Scene-linear studio radiance: cool overhead fill, neutral floor, and three
/// soft-edged rectangular light panels. No scene geometry is reflected.
fn studio(ray: Vec3) -> Vec3 {
    let sky = (ray.y * 0.5 + 0.5).clamp(0.0, 1.0);
    Vec3::new(0.055, 0.045, 0.04).lerp(Vec3::new(0.28, 0.36, 0.48), sky)
        + Vec3::new(5.2, 5.0, 4.7) * panel(ray, Vec3::new(-0.7, 0.8, 1.0), 0.22, 0.48)
        + Vec3::new(2.0, 3.2, 5.0) * panel(ray, Vec3::new(1.0, 0.35, 0.4), 0.15, 0.52)
        + Vec3::new(3.0, 2.4, 1.8) * panel(ray, Vec3::new(0.1, 0.9, -1.0), 0.55, 0.18)
}

fn basis(n: Vec3) -> (Vec3, Vec3) {
    let up = if n.y.abs() < 0.99 { Vec3::Y } else { Vec3::X };
    let t = up.cross(n).normalize();
    (t, n.cross(t))
}

fn convolve(n: Vec3, roughness: Option<f32>, radiance: impl Fn(Vec3) -> Vec3) -> Vec3 {
    if roughness == Some(0.0) {
        return radiance(n);
    }
    let (t, b) = basis(n);
    let mut sum = Vec3::ZERO;
    let mut weight = 0.0;
    for i in 0..SAMPLES {
        let u = (i as f32 + 0.5) / SAMPLES as f32;
        let v = i.reverse_bits() as f32 * (1.0 / 4294967296.0);
        let phi = std::f32::consts::TAU * v;
        let (sin, cos) = phi.sin_cos();
        if let Some(roughness) = roughness {
            // Importance sample GGX half vectors with V=N for the prefiltered map.
            let alpha2 = roughness.powi(4);
            let z = ((1.0 - u) / (1.0 + (alpha2 - 1.0) * u)).sqrt();
            let r = (1.0 - z * z).max(0.0).sqrt();
            let h = t * (r * cos) + b * (r * sin) + n * z;
            let l = 2.0 * n.dot(h) * h - n;
            let w = n.dot(l).max(0.0);
            sum += radiance(l) * w;
            weight += w;
        } else {
            // Cosine-weighted hemisphere average gives diffuse irradiance / pi.
            let r = u.sqrt();
            let l = t * (r * cos) + b * (r * sin) + n * (1.0 - u).sqrt();
            sum += radiance(l);
            weight += 1.0;
        }
    }
    sum / weight.max(1e-6)
}

fn encode(color: Vec3) -> [u8; 4] {
    let [r, g, b] = (color / RADIANCE_SCALE)
        .clamp(Vec3::ZERO, Vec3::ONE)
        .to_array();
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
        255,
    ]
}

/// Six tightly packed RGBA8 linear faces, in GPU layer order. Values represent
/// radiance in 0..RADIANCE_SCALE; this bounded encoding avoids an extra dependency.
pub fn bake_level(size: u32, roughness: Option<f32>) -> Result<Vec<u8>> {
    if !(1..=SPECULAR_SIZE).contains(&size) || roughness.is_some_and(|r| !(0.0..=1.0).contains(&r))
    {
        return Err(Error("invalid environment bake parameters".into()));
    }
    let mut pixels = Vec::with_capacity((size * size * 24) as usize);
    for (face, u, v) in places(size) {
        pixels.extend_from_slice(&encode(convolve(direction(face, u, v), roughness, studio)));
    }
    Ok(pixels)
}

/// All levels a renderer uploads: the specular ones and the diffuse one.
/// Worked out once in a program, side by side, by whoever needs them first;
/// a host may do so while it waits for the graphics card.
pub fn baked() -> &'static [Vec<u8>] {
    static BAKED: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    BAKED.get_or_init(|| {
        in_parallel(|size, roughness| match bake_level(size, roughness) {
            Ok(pixels) => pixels,
            Err(_) => unreachable!("the levels are within their bounds"),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The integral of the GGX reflection over the hemisphere, seen at the
    /// cosine `nv`: (times the reflection face to face, plus).
    fn reflected(nv: f32, roughness: f32, samples: u32) -> [f32; 2] {
        let nv = nv.max(1e-4);
        let view = Vec3::new((1.0 - nv * nv).sqrt(), 0.0, nv);
        let alpha2 = roughness.powi(4);
        let k = roughness * roughness / 2.0;
        let shade = |cos: f32| cos / (cos * (1.0 - k) + k);
        let (mut scale, mut more) = (0.0, 0.0);
        for i in 0..samples {
            let u = (i as f32 + 0.5) / samples as f32;
            let v = i.reverse_bits() as f32 * (1.0 / 4_294_967_296.0);
            let z = ((1.0 - u) / (1.0 + (alpha2 - 1.0) * u)).sqrt();
            let r = (1.0 - z * z).max(0.0).sqrt();
            let (sin, cos) = (std::f32::consts::PI * v).sin_cos();
            // The other half circle is the same.
            let h = Vec3::new(r * cos, r * sin, z);
            let vh = view.dot(h);
            let nl = 2.0 * vh * h.z - view.z;
            if nl <= 0.0 || vh <= 0.0 {
                continue;
            }
            let seen = shade(nv) * shade(nl) * vh / (h.z * nv);
            let flat = (1.0 - vh).powi(5);
            scale += (1.0 - flat) * seen;
            more += flat * seen;
        }
        [scale / samples as f32, more / samples as f32]
    }

    #[test]
    fn the_table_is_what_it_was_made_of() {
        let place = |at: u32| at as f32 / (TABLE_SIZE - 1) as f32;
        let mut wanted = Vec::new();
        for at in 0..TABLE_SIZE * TABLE_SIZE {
            let across = place(at % TABLE_SIZE);
            let [scale, more] = reflected(across * across, place(at / TABLE_SIZE), 2048);
            wanted.extend([scale, more, 0.0, 1.0].map(|part| half(part.clamp(0.0, 1.0))));
        }
        if std::env::var_os("AXIOM_WRITE_TABLE").is_some() {
            let bytes: Vec<u8> = wanted.iter().flat_map(|part| part.to_le_bytes()).collect();
            std::fs::write("src/reflections.bin", bytes).unwrap();
            return;
        }
        let there = reflection_table().as_chunks::<2>().0;
        assert_eq!(there.len(), wanted.len());
        for (own, wanted) in there.iter().zip(wanted) {
            let own = half_back(u16::from_le_bytes(*own));
            assert!((own - half_back(wanted)).abs() < 0.001);
        }
    }

    /// The table is near the integral, which is worked out another way here:
    /// step by step over the directions the light comes from.
    #[test]
    fn the_table_is_near_the_integral() {
        fn whole(nv: f32, roughness: f32, f0: f32) -> f32 {
            let (nv, alpha2) = (f64::from(nv), f64::from(roughness).powi(4));
            let k = f64::from(roughness * roughness) / 2.0;
            let shade = |cos: f64| cos / (cos * (1.0 - k) + k);
            let view = [(1.0 - nv * nv).sqrt(), 0.0, nv];
            let mut sum = 0.0;
            const UP: usize = 1500;
            const AROUND: usize = 720;
            for a in 0..UP {
                let nl = (a as f64 + 0.5) / UP as f64;
                let side = (1.0 - nl * nl).sqrt();
                for b in 0..AROUND {
                    let turn = (b as f64 + 0.5) / AROUND as f64 * std::f64::consts::PI;
                    let light = [side * turn.cos(), side * turn.sin(), nl];
                    let half = [view[0] + light[0], view[1] + light[1], view[2] + light[2]];
                    let long = half.iter().map(|part| part * part).sum::<f64>().sqrt();
                    let (nh, vh) = (half[2] / long, (nv * nl + view[0] * light[0] + 1.0) / long);
                    let d = nh * nh * (alpha2 - 1.0) + 1.0;
                    let d = alpha2 / (std::f64::consts::PI * d * d);
                    let f0 = f64::from(f0);
                    let f = f0 + (1.0 - f0) * (1.0 - vh).powi(5);
                    sum += d * f * shade(nv) * shade(nl) / (4.0 * nv);
                }
            }
            // The other half circle is the same.
            (sum * 2.0 * std::f64::consts::PI / (UP * AROUND) as f64) as f32
        }
        // Between texels, as the card looks at them.
        let table = reflection_table();
        let side = TABLE_SIZE as usize;
        let texel = |x: usize, y: usize, part: usize| {
            let at = (y.min(side - 1) * side + x.min(side - 1)) * 8 + part * 2;
            half_back(u16::from_le_bytes([table[at], table[at + 1]]))
        };
        let look = |nv: f32, roughness: f32, part: usize| {
            let place = |own: f32| own * (side - 1) as f32;
            let (x, y) = (place(nv.sqrt()), place(roughness));
            let (a, b) = (x.floor() as usize, y.floor() as usize);
            let across =
                |b| texel(a, b, part) + (texel(a + 1, b, part) - texel(a, b, part)) * x.fract();
            across(b) + (across(b + 1) - across(b)) * y.fract()
        };
        for roughness in [0.2, 0.3, 0.5, 0.7, 1.0] {
            for nv in [0.05, 0.1, 0.2, 0.4, 0.7, 1.0] {
                for f0 in [0.04, 0.5, 1.0] {
                    let own = look(nv, roughness, 0) * f0 + look(nv, roughness, 1);
                    let wanted = whole(nv, roughness, f0);
                    // Almost along a shiny surface it changes within a texel.
                    let near = if nv < 0.1 { 0.02 } else { 0.012 };
                    assert!(
                        (own - wanted).abs() < near,
                        "{roughness} {nv} {f0}: {own} {wanted}"
                    );
                }
            }
        }
        // Plastic at a flat angle, the numbers of Unity and Unreal.
        for (roughness, wanted) in [(0.5, 0.12), (0.3, 0.25)] {
            let own = look(0.1, roughness, 0) * 0.04 + look(0.1, roughness, 1);
            assert!((own - wanted).abs() < 0.01, "{own} {wanted}");
        }
    }

    fn half_back(bits: u16) -> f32 {
        let (exponent, part) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023) / 1024.0);
        match exponent {
            0 => part * 2f32.powi(-14),
            _ => (1.0 + part) * 2f32.powi(exponent - 15),
        }
    }

    #[test]
    fn settings_and_bake_are_bounded() {
        let settings = EnvironmentSettings::default();
        assert!(!settings.enabled);
        assert!(settings.validate().is_ok());
        assert!(EnvironmentSettings {
            intensity: f32::NAN,
            ..settings
        }
        .validate()
        .is_err());
        assert!(EnvironmentSettings {
            rotation_degrees: 361.0,
            ..settings
        }
        .validate()
        .is_err());
        assert!(bake_level(0, None).is_err());
        assert!(bake_level(65, None).is_err());
        assert!(bake_level(4, Some(-1.0)).is_err());
    }

    #[test]
    fn convolution_preserves_constant_radiance() {
        let color = Vec3::new(0.2, 1.0, 3.0);
        for n in [Vec3::X, Vec3::Y, -Vec3::Z] {
            for roughness in [None, Some(0.0), Some(0.4), Some(1.0)] {
                assert!(
                    (convolve(n, roughness, |_| color) - color)
                        .abs()
                        .max_element()
                        < 1e-5
                );
            }
        }
    }

    #[test]
    fn cube_order_and_bake_are_deterministic() {
        for (face, expected) in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]
            .into_iter()
            .enumerate()
        {
            assert_eq!(direction(face, 0.0, 0.0), expected);
        }
        let baked = super::baked();
        assert_eq!(baked.len(), SPECULAR_LEVELS as usize + 1);
        assert_eq!(baked[4], bake_level(4, Some(4.0 / 6.0)).unwrap());
        assert_eq!(baked[7], bake_level(DIFFUSE_SIZE, None).unwrap());
        let sharp = bake_level(8, Some(0.0)).unwrap();
        let rough = bake_level(8, Some(0.85)).unwrap();
        assert_eq!(sharp.len(), 8 * 8 * 6 * 4);
        assert_ne!(sharp, rough);
        assert_eq!(rough, bake_level(8, Some(0.85)).unwrap());
        assert!(sharp.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
    }

    fn sky() -> SkyDraw {
        SkyDraw {
            top: [0.1, 0.2, 0.9],
            horizon: [0.6, 0.6, 0.6],
            bottom: [0.05, 0.03, 0.01],
            tint: [1.0; 3],
            exposure: 1.0,
            rotation: 0.0,
            texture: None,
        }
    }

    /// The pixel in the middle of a face.
    fn middle(level: &[u8], size: usize, face: usize) -> [f32; 3] {
        let at = (face * size * size + (size / 2) * size + size / 2) * 8;
        std::array::from_fn(|part| {
            let bits = u16::from_le_bytes([level[at + part * 2], level[at + part * 2 + 1]]);
            let power = f32::powi(2.0, i32::from(bits >> 10) - 25);
            f32::from(1024 + (bits & 0x3ff)) * power * RADIANCE_SCALE
        })
    }

    #[test]
    fn the_sky_of_a_scene_is_around_it() {
        let sharp = Surroundings::Sky(sky(), None).bake();
        assert_eq!(sharp.len(), baked().len());
        let (up, down) = (middle(&sharp[0], 64, 2), middle(&sharp[0], 64, 3));
        assert!(up[2] > 0.8 && up[0] < 0.15, "{up:?}");
        assert!(down[2] < 0.2, "{down:?}");
        // The light from above is blue, and a colour is that colour.
        let light = middle(&sharp[7], 16, 2);
        assert!(light[2] > light[0] * 1.5, "{light:?}");
        let dark = Surroundings::Color([0.002, 0.5, 4.0]).bake();
        for level in [0, 7] {
            let size = [64, 16][level / 7];
            let seen = middle(&dark[level], size, 4);
            for (seen, meant) in seen.into_iter().zip([0.002, 0.5, 4.0]) {
                assert!((seen / meant - 1.0).abs() < 0.01, "{seen} {meant}");
            }
        }
    }

    #[test]
    fn a_panorama_is_where_the_sky_shows_it() {
        // Red ahead, which is -Z and the middle of the picture; green behind.
        let (width, height) = (300_u32, 150_u32);
        let rgba = (0..width * height).flat_map(|at| {
            let ahead = (width / 4..width * 3 / 4).contains(&(at % width));
            [
                if ahead { 255 } else { 0 },
                if ahead { 0 } else { 255 },
                0,
                255,
            ]
        });
        let picture = axiom_assets::Texture {
            width,
            height,
            rgba: rgba.collect(),
        };
        let panorama = Arc::new(Panorama::new(&picture));
        let around = Surroundings::Sky(sky(), Some(panorama.clone()));
        assert_eq!(around, Surroundings::Sky(sky(), Some(panorama.clone())));
        assert_ne!(around, Surroundings::Sky(sky(), None));
        assert!(around.radiance(-Vec3::Z).x > 0.99);
        assert!(around.radiance(Vec3::Z).y > 0.99);
        let turned = SkyDraw {
            rotation: std::f32::consts::PI,
            ..sky()
        };
        let around = Surroundings::Sky(turned, Some(panorama));
        assert!(around.radiance(Vec3::Z).x > 0.99);
        // A broken picture is dark, no more.
        let broken = axiom_assets::Texture {
            width: 9,
            height: 9,
            rgba: vec![255; 8],
        };
        let around = Surroundings::Sky(sky(), Some(Arc::new(Panorama::new(&broken))));
        assert_eq!(around.radiance(-Vec3::Y), Vec3::ZERO);
    }

    #[test]
    fn scenes_that_say_nothing_reflect_the_studio() {
        let old = r#"{"enabled":true,"intensity":1.0,"rotation_degrees":0.0}"#;
        let old: EnvironmentSettings = serde_json::from_str(old).unwrap();
        assert_eq!(old.source, EnvironmentSource::Studio);
        assert_eq!(
            EnvironmentSettings::default().source,
            EnvironmentSource::Sky
        );
    }
}
