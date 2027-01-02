//! What is behind something else. The depth of a picture comes back small,
//! two numbers for some pixels: how far the farthest and the nearest is. In the
//! pictures after it a box that would lie behind all of that is not drawn.
//!
//! The numbers are a few pictures old, so more is looked at the farther the
//! camera went since, and the more the nearer what hides the box is: a corner
//! one brushes past shows a lot with each step. What comes out from behind it
//! is there in time. Something that opens or goes shows what was behind it some pictures
//! later. Nothing has to be prepared for it in the scene.
use super::building::{Building, Module, Recipe};
use crate::visibility::Bounds;
use glam::{Mat4, Vec3, Vec4};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Pixels on a side that become one number, and as many for a large view.
const TILE: u32 = 8;
const LARGE_TILE: u32 = 16;
/// Numbers on their way at once: a card is a few pictures behind.
const ON_THE_WAY: usize = 4;
/// Boxes are at least so much larger (m).
const ROOM: f32 = 0.05;
/// Farther than this (m) the camera did not walk.
const LEAP: f32 = 3.0;

const SHADER: &str = "
@group(0) @binding(0) var depth: texture_depth_2d;
struct Part { first: vec2<u32>, size: vec2<u32>, tile: u32 }
@group(0) @binding(1) var<uniform> part: Part;

@vertex
fn vs_all(@builtin(vertex_index) at: u32) -> @builtin(position) vec4<f32> {
    let place = vec2<f32>(f32((at << 1u) & 2u), f32(at & 2u));
    return vec4<f32>(place * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_farthest(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let corner = vec2<u32>(at.xy) * part.tile;
    var farthest = 1.0;
    var nearest = 0.0;
    for (var y = corner.y; y < min(corner.y + part.tile, part.size.y); y += 1u) {
        for (var x = corner.x; x < min(corner.x + part.tile, part.size.x); x += 1u) {
            let own = textureLoad(depth, part.first + vec2<u32>(x, y), 0);
            // What is drawn over the world hides nothing of it: it goes with
            // the camera.
            let world = select(own, 0.0, own >= 0.99);
            farthest = min(farthest, world);
            nearest = max(nearest, world);
        }
    }
    return vec4<f32>(farthest, nearest, 0.0, 0.0);
}
";

/// Makes the small depths of all views.
pub(super) struct Farthest {
    pipeline: Building,
    layout: wgpu::BindGroupLayout,
}

/// Numbers on their way to the processor.
struct Coming {
    buffer: wgpu::Buffer,
    /// 0: written by the card, 1: here, 2: lost.
    state: Arc<AtomicU8>,
    size: [u32; 2],
    eye: Eye,
}

/// From where a picture was seen.
#[derive(Clone, Copy)]
struct Eye {
    world: Mat4,
    place: Vec3,
}

/// The depth of a picture, each level half as large as the one before.
struct Seen {
    eye: Eye,
    /// The farthest and the nearest; the nearer the greater.
    levels: Vec<([usize; 2], Vec<[f32; 2]>)>,
    /// What a depth is made of: `shape[0] + shape[1] / distance`.
    shape: [f32; 2],
    /// How large a metre is a metre away, in halves of the picture.
    metre: [f32; 2],
}

/// What is known of one view.
#[derive(Default)]
pub(super) struct Depths {
    target: Option<(wgpu::Texture, wgpu::Buffer, [u32; 4])>,
    coming: Vec<Coming>,
    spare: Vec<wgpu::Buffer>,
    seen: Option<Seen>,
}

/// Tells of boxes whether they are behind what was seen last.
pub(super) struct Behind<'a> {
    seen: &'a Seen,
    /// How much larger the boxes are.
    room: f32,
    /// How far the camera went, and some more.
    went: f32,
}

fn row(width: u32) -> u32 {
    (width * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

impl Farthest {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom farthest"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let pipeline = Building::new(Recipe {
            targets: 1,
            beside: None,
            samples: 1,
            label: "Axiom farthest",
            module: Module::new(device, "Axiom farthest", SHADER),
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Axiom farthest"),
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            }),
            vertex: "vs_all",
            buffers: Vec::new(),
            cull: None,
            depth: None,
            fragment: Some(("fs_farthest", Some(FORMAT.into()))),
        });
        Self { pipeline, layout }
    }

    pub(super) fn pipeline(&self) -> &Building {
        &self.pipeline
    }

    /// Send the depth of a picture that was just drawn on its way: `view` is
    /// where it is in the depth, `world` and `place` from where it was seen.
    pub(super) fn take(
        &self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        encoder: &mut wgpu::CommandEncoder,
        depths: &mut Depths,
        (depth, view): (&wgpu::TextureView, [u32; 4]),
        (world, place): (Mat4, Vec3),
    ) {
        if !self.pipeline.ready() {
            self.pipeline.begin();
            return;
        }
        if depths.coming.len() >= ON_THE_WAY {
            return;
        }
        let [x, y, width, height] = view;
        let tile = if width > 2560 { LARGE_TILE } else { TILE };
        let size = [width, height].map(|side| side.div_ceil(tile).max(1));
        if depths.target.as_ref().is_none_or(|own| own.2 != view) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Axiom farthest"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let part = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom farthest"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let numbers = [x, y, width, height, tile, 0, 0, 0];
            queue.write_buffer(&part, 0, bytemuck::cast_slice(&numbers));
            depths.target = Some((texture, part, view));
            depths.spare.clear();
        }
        let Some((texture, part, _)) = &depths.target else {
            return;
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom farthest"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: part.as_entire_binding(),
                },
            ],
        });
        let to = texture.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom farthest"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &to,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let buffer = depths.spare.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom farthest"),
                size: u64::from(row(size[0]) * size[1]),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row(size[0])),
                    rows_per_image: Some(size[1]),
                },
            },
            texture.size(),
        );
        depths.coming.push(Coming {
            buffer,
            state: Arc::new(AtomicU8::new(u8::MAX)),
            size,
            eye: Eye { world, place },
        });
    }
}

impl Depths {
    /// The work was given to the card: ask for the numbers.
    pub(super) fn ask(&mut self) {
        for coming in &self.coming {
            let begun =
                coming
                    .state
                    .compare_exchange(u8::MAX, 0, Ordering::Relaxed, Ordering::Relaxed);
            if begun.is_err() {
                continue;
            }
            let state = coming.state.clone();
            let all = coming.buffer.slice(..);
            all.map_async(wgpu::MapMode::Read, move |done| {
                state.store(if done.is_ok() { 1 } else { 2 }, Ordering::Release);
            });
        }
    }

    /// Take in what has come, the last of it.
    pub(super) fn look(&mut self) {
        let here = |coming: &Coming| coming.state.load(Ordering::Acquire);
        let Some(last) = self.coming.iter().rposition(|coming| here(coming) == 1) else {
            self.coming.retain(|coming| here(coming) != 2);
            return;
        };
        for (at, coming) in self.coming.drain(..=last).enumerate() {
            if at == last {
                let bytes = coming.buffer.slice(..).get_mapped_range();
                let wide = coming.size[0] as usize * 8;
                let rows = bytes.chunks_exact(row(coming.size[0]) as usize);
                let numbers: Vec<[f32; 2]> = rows
                    .flat_map(|row| row[..wide].as_chunks::<8>().0)
                    .map(|[a, b, c, d, rest @ ..]| {
                        [[*a, *b, *c, *d], *rest].map(f32::from_le_bytes)
                    })
                    .collect();
                drop(bytes);
                let size = coming.size.map(|side| side as usize);
                self.seen = Some(Seen::new(coming.eye, size, numbers));
            }
            if here(&coming) == 1 {
                coming.buffer.unmap();
                let fits = self
                    .target
                    .as_ref()
                    .is_some_and(|(own, ..)| [own.width(), own.height()] == coming.size);
                if fits {
                    self.spare.push(coming.buffer);
                }
            }
        }
    }

    /// For a camera at `place` now; None when nothing is known from near
    /// there.
    pub(super) fn behind(&self, place: Vec3) -> Option<Behind<'_>> {
        let seen = self.seen.as_ref()?;
        // It may go on as it did while the picture is made.
        let went = seen.eye.place.distance(place);
        (went < LEAP).then_some(Behind {
            seen,
            room: went * 1.5 + ROOM,
            went: went * 1.5,
        })
    }
}

impl Seen {
    fn new(eye: Eye, size: [usize; 2], numbers: Vec<[f32; 2]>) -> Self {
        let mut levels = vec![(size, numbers)];
        while let Some((size, before)) = levels.last().filter(|(size, _)| size[0].max(size[1]) > 1)
        {
            let half = size.map(|side| side.div_ceil(2));
            let mut next = vec![[1.0f32, 0.0]; half[0] * half[1]];
            for (at, row) in before.chunks_exact(size[0]).enumerate() {
                let into = &mut next[at / 2 * half[0]..][..half[0]];
                for (at, number) in row.iter().enumerate() {
                    into[at / 2] = both(into[at / 2], *number);
                }
            }
            levels.push((half, next));
        }
        let (depth, away) = (eye.world.row(2), eye.world.row(3));
        let ahead = away.truncate();
        let far = depth.truncate().dot(ahead) / ahead.length_squared();
        Self {
            levels,
            shape: [far, depth.w - far * away.w],
            metre: [0, 1].map(|axis| eye.world.row(axis).truncate().length()),
            eye,
        }
    }

    /// The farthest and the nearest of what was seen in a part of the picture,
    /// 0…1 from its upper left corner.
    fn part(&self, from: [f32; 2], to: [f32; 2]) -> [f32; 2] {
        let size = self.levels[0].0;
        let place = |part: f32, side: usize| ((part * side as f32) as usize).min(side - 1);
        let [x0, y0] = [0, 1].map(|axis| place(from[axis], size[axis]));
        let [x1, y1] = [0, 1].map(|axis| place(to[axis], size[axis]));
        // So few numbers that looking at them costs little.
        let mut level = 0;
        while level + 1 < self.levels.len()
            && ((x1 >> level) - (x0 >> level)).max((y1 >> level) - (y0 >> level)) > 3
        {
            level += 1;
        }
        let (size, numbers) = &self.levels[level];
        let mut found = [1.0f32, 0.0];
        for y in y0 >> level..=y1 >> level {
            let row = &numbers[y * size[0]..][(x0 >> level)..=(x1 >> level)];
            found = row.iter().copied().fold(found, both);
        }
        found
    }
}

/// The farther of two and the nearer.
fn both(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0].min(b[0]), a[1].max(b[1])]
}

impl Behind<'_> {
    /// Whether nothing of a box could be seen.
    pub(super) fn hides(&self, model: &Mat4, bounds: Bounds) -> bool {
        let middle = model.transform_point3(bounds.center);
        let half = bounds.half_extent;
        let reach = model.x_axis.truncate().abs() * half.x
            + model.y_axis.truncate().abs() * half.y
            + model.z_axis.truncate().abs() * half.z
            + self.room;
        let world = &self.seen.eye.world;
        let middle = *world * middle.extend(1.0);
        let axes = [
            world.x_axis * reach.x,
            world.y_axis * reach.y,
            world.z_axis * reach.z,
        ];
        let (mut low, mut high) = (Vec4::INFINITY, Vec4::NEG_INFINITY);
        for corner in 0..8 {
            let side = |axis: usize| if corner >> axis & 1 == 0 { -1.0 } else { 1.0 };
            let place = middle + axes[0] * side(0) + axes[1] * side(1) + axes[2] * side(2);
            // Around the camera, or not a number.
            if place.w.is_nan() || place.w <= 1e-4 {
                return false;
            }
            let place = place / place.w;
            low = low.min(place);
            high = high.max(place);
        }
        let seen = self.seen;
        let mut more = [0.0; 2];
        // What hides it has moved aside by so much since, and there may be
        // something nearer yet.
        for look in 0..3 {
            let [x, y] = more;
            let (left, right) = (low.x - x, high.x + x);
            let (under, over) = (low.y - y, high.y + y);
            // Partly where nothing was seen.
            if !(left >= -1.0 && under >= -1.0 && right <= 1.0 && over <= 1.0) {
                return false;
            }
            let from = [left * 0.5 + 0.5, 0.5 - over * 0.5];
            let [farthest, nearest] = seen.part(from, [right * 0.5 + 0.5, 0.5 - under * 0.5]);
            // The nearer the greater.
            if high.z >= farthest {
                return false;
            }
            if look == 2 || self.went < 1e-3 {
                break;
            }
            let near = (nearest - seen.shape[0]) / seen.shape[1];
            more = seen.metre.map(|metre| self.went * metre * near);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_behind_what_was_seen_are_hidden() {
        let world = Mat4::perspective_infinite_reverse_rh(1.0, 2.0, 0.1)
            * Mat4::look_at_rh(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let depth = |far: f32| (world * Vec4::new(0.0, 0.0, -far, 1.0)).z / far;
        // A wall ten metres away over the left half, the sky on the right.
        let size = [64, 32];
        let all = (0..64 * 32).map(|at| {
            if at % 64 < 32 {
                [depth(10.0); 2]
            } else {
                [0.0; 2]
            }
        });
        let eye = Eye {
            world,
            place: Vec3::ZERO,
        };
        let depths = Depths {
            seen: Some(Seen::new(eye, size, all.collect())),
            ..Default::default()
        };
        let hidden = |eye: Vec3, place: [f32; 3], size: f32| {
            let model = Mat4::from_scale_rotation_translation(
                Vec3::splat(size),
                glam::Quat::from_rotation_y(0.4),
                place.into(),
            );
            let behind = depths.behind(eye);
            behind.is_some_and(|behind| behind.hides(&model, Bounds::CUBE))
        };
        let still = |place, size| hidden(Vec3::ZERO, place, size);
        assert!(still([-5.0, 0.0, -20.0], 1.0), "behind the wall");
        assert!(still([-8.0, 1.0, -40.0], 6.0));
        assert!(!still([-5.0, 0.0, -9.0], 1.0), "before it");
        assert!(!still([-3.0, 0.0, -10.2], 1.0), "in it");
        assert!(!still([5.0, 0.0, -20.0], 1.0), "under the sky");
        assert!(!still([0.0, 0.0, -20.0], 1.0), "looking out from behind it");
        assert!(
            !still([-25.0, 0.0, -20.0], 1.0),
            "past the edge of the picture"
        );
        assert!(!still([0.0, 0.0, 0.0], 1.0), "around the camera");
        assert!(!still([-5.0, 0.0, 20.0], 1.0), "behind the camera");
        assert!(!still([-5.0, f32::NAN, -20.0], 1.0), "nowhere");
        // What is near the edge is drawn once the camera moves.
        let edge = [-1.0, 0.0, -20.0];
        assert!(still(edge, 1.0));
        assert!(!hidden(Vec3::X * 0.6, edge, 1.0));
        assert!(
            !hidden(Vec3::X * 50.0, [-5.0, 0.0, -20.0], 1.0),
            "elsewhere"
        );
        // A wall one brushes past shows far more with the same step.
        let near = |far: f32| {
            let all = (0..64 * 32).map(|at| match at % 64 < 32 {
                true => [depth(far); 2],
                false => [0.0; 2],
            });
            let depths = Depths {
                seen: Some(Seen::new(eye, size, all.collect())),
                ..Default::default()
            };
            let model = Mat4::from_translation(Vec3::new(-4.0, 0.0, -20.0));
            let behind = depths.behind(Vec3::X * 0.15).unwrap();
            behind.hides(&model, Bounds::CUBE)
        };
        assert!(near(10.0));
        assert!(!near(0.5));
    }

    #[test]
    fn the_farthest_of_any_part_is_found() {
        let size = [37, 21];
        let numbers: Vec<[f32; 2]> = (0..37 * 21)
            .map(|at| [(at * 31 % 97) as f32 / 97.0; 2])
            .collect();
        let eye = Eye {
            world: Mat4::IDENTITY,
            place: Vec3::ZERO,
        };
        let seen = Seen::new(eye, size, numbers.clone());
        for (x0, x1, y0, y1) in [(0, 36, 0, 20), (3, 3, 4, 4), (5, 20, 7, 9), (30, 36, 0, 20)] {
            let part = |at: usize, side: usize| (at as f32 + 0.5) / side as f32;
            let found = seen.part([part(x0, 37), part(y0, 21)], [part(x1, 37), part(y1, 21)]);
            let own = (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| y * 37 + x));
            let own = own.map(|at| numbers[at]).fold([1.0, 0.0], both);
            // Never nearer than it is: a level above may see more around it.
            assert!(
                found[0] <= own[0] && found[1] >= own[1],
                "{found:?} {own:?}"
            );
        }
        assert_eq!(seen.levels.last().unwrap().0, [1, 1]);
    }
}
