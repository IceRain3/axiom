//! Which lamps reach which part of the view. The view is cut into cells
//! across, down and by depth; a pixel asks only the lamps of its cell, so a
//! scene may have hundreds of them (clustered forward shading).
use super::LightUniform;
use crate::lighting::LocalLight;
use crate::scene3d::Camera3d;
use bytemuck::Zeroable;
use glam::{Mat4, Vec3};

/// Across, down and in depth.
const GRID: [u32; 3] = [16, 9, 24];
/// The first layer ends here, the last one at the reach of the farthest
/// lamp; the others grow by the same factor.
const FIRST: f32 = 1.0;
/// The nearest that is drawn (`Camera3d::view_projection`).
const NEAR: f32 = 0.1;
/// Pixels at the edge of a triangle may ask a little beside themselves.
const SLACK: f32 = 0.005;

/// The lamps of a view by cells: for each its first place among the lamps
/// named after all cells and how many they are.
pub(super) struct Cells {
    pub grid: [u32; 4],
    /// A layer is `log2(depth) * x + y`.
    pub layers: [f32; 4],
    pub words: Vec<u32>,
}

/// The least and the most of two.
fn span(a: f32, b: f32) -> (f32, f32) {
    (a.min(b), a.max(b))
}

impl Cells {
    pub fn new(lights: &[LocalLight], view_projection: Mat4, camera: &Camera3d) -> Self {
        Self::of(GRID, lights, view_projection, camera)
    }

    pub fn of(
        grid: [u32; 3],
        lights: &[LocalLight],
        view_projection: Mat4,
        camera: &Camera3d,
    ) -> Self {
        let (eye, ahead) = (Vec3::from_array(camera.eye), camera.forward());
        let flat = camera.orthographic.is_some();
        let [across, down, deep] = grid;
        let depth_of = |light: &LocalLight| ahead.dot(Vec3::from_array(light.position) - eye);
        let reach = |light: &LocalLight| light.range * 1.01;
        let far = lights
            .iter()
            .map(|light| depth_of(light) + reach(light))
            .fold(FIRST * 2.0, f32::max);
        // Layer 0 to FIRST, then the others up to `far`.
        let scale = (deep.max(2) - 1) as f32 / (far / FIRST).log2();
        let offset = 1.0 - FIRST.log2() * scale;
        let layer = |depth: f32| {
            let layer = (depth.max(NEAR).log2() * scale + offset).floor();
            layer.clamp(0.0, (deep - 1) as f32) as u32
        };
        let begins = |layer: u32| match layer {
            0 => NEAR,
            _ => ((layer as f32 - offset) / scale).exp2(),
        };
        // Which cells of which layers: (lamp, layer, from, to).
        let mut found: Vec<(u32, u32, [u32; 2], [u32; 2])> = Vec::new();
        for (at, light) in lights.iter().enumerate() {
            let (centre, depth, radius) = (
                Vec3::from_array(light.position),
                depth_of(light),
                reach(light),
            );
            if depth + radius < NEAR {
                continue;
            }
            for layer in layer(depth - radius)..=layer(depth + radius) {
                // Between these depths the lamp's ball is this wide. A layer
                // is a little thicker than it is, for the rounding.
                let near = begins(layer) * 0.999;
                let end = if layer + 1 == deep {
                    f32::MAX
                } else {
                    begins(layer + 1) * 1.001
                };
                let (from, to) = (near.max(depth - radius), end.min(depth + radius));
                if from > to {
                    continue;
                }
                let off = (from - depth).max(depth - to).max(0.0);
                let wide = (radius * radius - off * off).max(0.0).sqrt();
                let side = |row: usize, count: u32| {
                    let row = view_projection.row(row);
                    let lean = row.truncate().dot(ahead);
                    let aside = (row.truncate() - ahead * lean).length() * wide;
                    let middle = row.dot(centre.extend(1.0));
                    let (low, high) = span(lean * (from - depth), lean * (to - depth));
                    let (low, high) = (middle + low - aside, middle + high + aside);
                    let (low, high) = match flat {
                        // As large far as near.
                        true => (low - SLACK, high + SLACK),
                        false => (
                            (low / from).min(low / to) - SLACK,
                            (high / from).max(high / to) + SLACK,
                        ),
                    };
                    // Written so that a broken number hides nothing.
                    if low > 1.0 || high < -1.0 {
                        return None;
                    }
                    let cell = |place: f32| {
                        let cell = (place * 0.5 + 0.5) * count as f32;
                        cell.clamp(0.0, (count - 1) as f32) as u32
                    };
                    Some((cell(low), cell(high)))
                };
                if let (Some(x), Some(y)) = (side(0, across), side(1, down)) {
                    found.push((at as u32, layer, [x.0, y.0], [x.1, y.1]));
                }
            }
        }
        let cells = (across * down * deep) as usize;
        let each = |mut run: Box<dyn FnMut(usize, u32) + '_>| {
            for &(lamp, layer, from, to) in &found {
                for y in from[1]..=to[1] {
                    for x in from[0]..=to[0] {
                        run((((layer * down) + y) * across + x) as usize, lamp);
                    }
                }
            }
        };
        let mut words = vec![0u32; cells * 2];
        each(Box::new(|cell, _| words[cell * 2 + 1] += 1));
        let mut next = words.len() as u32;
        for cell in words.as_chunks_mut::<2>().0 {
            cell[0] = next;
            next += cell[1];
        }
        let mut places: Vec<u32> = words.iter().step_by(2).copied().collect();
        words.resize(next as usize, 0);
        each(Box::new(|cell, lamp| {
            words[places[cell] as usize] = lamp;
            places[cell] += 1;
        }));
        Self {
            grid: [across, down, deep, lights.len() as u32],
            layers: [scale, offset, 0.0, 0.0],
            words,
        }
    }
}

/// The buffers the mesh shader reads them from; they grow with the scene.
pub(super) struct LampBuffers {
    pub lamps: wgpu::Buffer,
    pub cells: wgpu::Buffer,
    #[cfg(test)]
    pub grid: [u32; 3],
}

impl LampBuffers {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            lamps: storage(device, "Axiom lamps", 16 * 64),
            cells: storage(device, "Axiom lamps by cells", 64 << 10),
            #[cfg(test)]
            grid: GRID,
        }
    }

    pub fn cells(&self, lights: &[LocalLight], view: Mat4, camera: &Camera3d) -> Cells {
        #[cfg(test)]
        return Cells::of(self.grid, lights, view, camera);
        #[cfg(not(test))]
        Cells::new(lights, view, camera)
    }

    /// Write the lamps of a frame. Whether the buffers are other ones now.
    pub fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lights: &[LocalLight],
        // Of each its first shadow map, counted from one.
        maps: &[u32],
        cells: &Cells,
    ) -> bool {
        let uniform = |(light, map): (&LocalLight, &u32)| {
            let mut uniform = LightUniform::from(*light);
            uniform.cone[2] = *map as f32;
            uniform
        };
        let lamps: Vec<LightUniform> = lights.iter().zip(maps).map(uniform).collect();
        let lamps: &[u8] = bytemuck::cast_slice(&lamps);
        let words: &[u8] = bytemuck::cast_slice(&cells.words);
        let mut grown = false;
        for (buffer, name, bytes) in [
            (&mut self.lamps, "Axiom lamps", lamps),
            (&mut self.cells, "Axiom lamps by cells", words),
        ] {
            if bytes.len() as u64 > buffer.size() {
                *buffer = storage(device, name, bytes.len().next_power_of_two() as u64);
                grown = true;
            }
            queue.write_buffer(buffer, 0, bytes);
        }
        grown
    }
}

fn storage(device: &wgpu::Device, name: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(name),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The first lamps, where custom shaders of before look for them.
pub(super) fn first<const N: usize>(lights: &[LocalLight]) -> [LightUniform; N] {
    let mut first = [LightUniform::zeroed(); N];
    for (target, &light) in first.iter_mut().zip(lights) {
        *target = light.into();
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32
    }

    /// The cell the shader finds for a point, `None` out of view.
    fn cell_of(cells: &Cells, view: Mat4, point: Vec3) -> Option<usize> {
        let clip = view * point.extend(1.0);
        let place = clip.truncate() / clip.w;
        if clip.w < NEAR || place.x.abs() > 1.0 || place.y.abs() > 1.0 {
            return None;
        }
        let [across, down, deep, _] = cells.grid;
        let side = |place: f32, count: u32| {
            ((place * 0.5 + 0.5) * count as f32).clamp(0.0, (count - 1) as f32) as u32
        };
        let layer = clip.w.log2() * cells.layers[0] + cells.layers[1];
        let layer = layer.clamp(0.0, (deep - 1) as f32) as u32;
        Some(((layer * down + side(place.y, down)) * across + side(place.x, across)) as usize)
    }

    #[test]
    fn every_point_finds_the_lamps_that_reach_it() {
        let mut seed = 7;
        let (mut lit, mut asked) = (0, 0);
        for round in 0..20 {
            let camera = Camera3d {
                eye: [round as f32, 3.0, 0.0],
                target: [round as f32 + random(&mut seed) - 0.5, 2.5, -1.0],
                fov_degrees: 40.0 + 5.0 * round as f32,
                ..Default::default()
            };
            let view = camera.view_projection(1.7).unwrap();
            let lights: Vec<LocalLight> = (0..300)
                .map(|_| LocalLight {
                    shadows: false,
                    position: std::array::from_fn(|axis| {
                        (random(&mut seed) - 0.5) * [90.0, 20.0, 120.0][axis]
                    }),
                    color: [1.0; 3],
                    intensity: 1.0,
                    range: 0.5 + random(&mut seed) * 12.0,
                    cone: None,
                })
                .collect();
            let cells = Cells::new(&lights, view, &camera);
            for (at, light) in lights.iter().enumerate() {
                for _ in 0..40 {
                    let way = Vec3::from_array(std::array::from_fn(|_| random(&mut seed) - 0.5));
                    let point = Vec3::from(light.position)
                        + way.normalize_or_zero() * light.range * random(&mut seed);
                    let Some(cell) = cell_of(&cells, view, point) else {
                        continue;
                    };
                    let (from, count) = (cells.words[cell * 2], cells.words[cell * 2 + 1]);
                    let named = &cells.words[from as usize..(from + count) as usize];
                    assert!(
                        named.contains(&(at as u32)),
                        "{round}: {light:?} at {point}"
                    );
                    assert!(named.is_sorted());
                    lit += 1;
                    asked += named.len();
                }
            }
        }
        assert!(lit > 10_000, "{lit}");
        // And few that do not: of 300 lamps a pixel asks some.
        assert!(asked / lit < 60, "{}", asked / lit);
    }

    #[test]
    fn a_view_without_lamps_asks_none() {
        let camera = Camera3d::default();
        let view = camera.view_projection(1.0).unwrap();
        let cells = Cells::new(&[], view, &camera);
        assert!(cells
            .words
            .iter()
            .skip(1)
            .step_by(2)
            .all(|count| *count == 0));
        assert_eq!(cells.grid[3], 0);
    }
}
