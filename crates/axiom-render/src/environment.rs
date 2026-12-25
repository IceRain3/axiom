//! Procedural studio environment and deterministic offline-style CPU convolution.
use axiom_core::{Error, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};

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
    pub rotation_degrees: f32,
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            intensity: 1.0,
            rotation_degrees: 0.0,
        }
    }
}

impl EnvironmentSettings {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=4.0).contains(&self.intensity)
            || !(-360.0..=360.0).contains(&self.rotation_degrees)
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
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let u = (x as f32 + 0.5) * 2.0 / size as f32 - 1.0;
                let v = (y as f32 + 0.5) * 2.0 / size as f32 - 1.0;
                pixels.extend_from_slice(&encode(convolve(
                    direction(face, u, v),
                    roughness,
                    studio,
                )));
            }
        }
    }
    Ok(pixels)
}

/// All levels a renderer uploads: the specular ones and the diffuse one.
/// Worked out once in a program, side by side, by whoever needs them first;
/// a host may do so while it waits for the graphics card.
pub fn baked() -> &'static [Vec<u8>] {
    static BAKED: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    BAKED.get_or_init(|| {
        let levels = (0..SPECULAR_LEVELS).map(|level| {
            let roughness = level as f32 / (SPECULAR_LEVELS - 1) as f32;
            ((SPECULAR_SIZE >> level).max(1), Some(roughness))
        });
        let levels: Vec<_> = levels.chain([(DIFFUSE_SIZE, None)]).collect();
        std::thread::scope(|scope| {
            let baking: Vec<_> = levels
                .into_iter()
                .map(|(size, roughness)| scope.spawn(move || bake_level(size, roughness)))
                .collect();
            baking
                .into_iter()
                .map(|level| match level.join() {
                    Ok(Ok(pixels)) => pixels,
                    _ => unreachable!("the levels are within their bounds"),
                })
                .collect()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
