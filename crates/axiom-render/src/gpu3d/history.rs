//! What a view showed last, for reflections in its next picture.
use super::building::{Building, Module, Recipe};
use super::post::HDR_FORMAT;
use super::samples::SURFACE_FORMAT;
use crate::environment::Reflections;
use glam::{Mat4, Vec3};
use std::sync::atomic::{AtomicU64, Ordering};

/// Pictures, each half as large as the one before.
const LEVELS: u32 = 8;

/// The pictures of one view.
pub(super) struct History {
    /// No other has this one.
    pub(super) id: u64,
    /// Of the view, and of what it is drawn into.
    size: [[u32; 2]; 2],
    quality: Reflections,
    /// What the surfaces are like, drawn beside the colour.
    pub(super) surface: wgpu::TextureView,
    /// What was found in them, in turns: the light, and where that was.
    found: [[wgpu::TextureView; 2]; 2],
    /// How many pictures there were.
    pictures: u32,
    /// The light, and what very bright places have above that
    /// (history.wgsl).
    pub(super) views: [wgpu::TextureView; 2],
    /// Each level of both.
    levels: Vec<[wgpu::TextureView; 2]>,
    /// A copy of a window's picture, which shaders cannot read.
    copy: Option<wgpu::Texture>,
    /// Where the camera was; None: there is no picture yet.
    pub(super) camera: Option<Mat4>,
}

impl History {
    fn new(device: &wgpu::Device, size: [[u32; 2]; 2], quality: Reflections) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let picture = |label, [width, height]: [u32; 2], format| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        let part = quality.scale();
        let looked = size[0].map(|side| side.div_ceil(part).max(1));
        let found = || [(); 2].map(|()| picture("Axiom reflections", looked, HDR_FORMAT));
        let half = size[0].map(|side| side.div_ceil(2).max(1));
        let count = LEVELS.min(half[0].min(half[1]).ilog2() + 1);
        let both = [(); 2].map(|()| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Axiom last picture"),
                size: wgpu::Extent3d {
                    width: half[0],
                    height: half[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        });
        let level = |at| {
            both.each_ref().map(|own| {
                own.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: at,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
        };
        let views = both
            .each_ref()
            .map(|own| own.create_view(&Default::default()));
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            size,
            quality,
            surface: picture("Axiom surfaces", size[1], SURFACE_FORMAT),
            found: [found(), found()],
            pictures: 0,
            views,
            levels: (0..count).map(level).collect(),
            copy: None,
            camera: None,
        }
    }

    /// The pictures of a view of this size.
    pub(super) fn of<'a>(
        own: &'a mut Option<Self>,
        device: &wgpu::Device,
        size: [[u32; 2]; 2],
        quality: Reflections,
    ) -> &'a mut Self {
        let other = |own: &Self| own.size != size || own.quality != quality;
        if own.as_ref().is_some_and(other) {
            *own = None;
        }
        own.get_or_insert_with(|| Self::new(device, size, quality))
    }

    /// What was found last, and a number nothing else has.
    pub(super) fn found(&self) -> (&[wgpu::TextureView; 2], u64) {
        let at = self.pictures % 2;
        (&self.found[at as usize], self.id * 2 + u64::from(at))
    }
}

/// Where a picture is taken from.
pub(super) struct Source<'a> {
    pub view: &'a wgpu::TextureView,
    /// Of a picture on its way to a screen, which has a tone curve.
    pub shown: Option<&'a wgpu::Texture>,
    pub from: [u32; 2],
    pub depth: &'a wgpu::TextureView,
    pub eye: Eye,
}

/// From where a picture was drawn.
pub(super) struct Eye {
    /// To the picture, as the depth has it: of the world, and of what is
    /// drawn over it.
    pub world: Mat4,
    pub front: Mat4,
    pub place: Vec3,
    pub ahead: Vec3,
    pub orthographic: bool,
}

impl Eye {
    /// How the depth goes with the way ahead: a + b / way, of an orthographic
    /// camera a + b * way.
    fn depth_shape(&self) -> [f32; 2] {
        let at = |way: f32| self.world.project_point3(self.place + self.ahead * way).z;
        let (one, two) = (at(1.0), at(2.0));
        match self.orthographic {
            true => [2.0 * one - two, two - one],
            false => [2.0 * two - one, 2.0 * (one - two)],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Looking {
    matrices: [[[f32; 4]; 4]; 5],
    eye: [f32; 4],
    ahead: [f32; 4],
    shape: [f32; 4],
    view: [f32; 4],
    look: [f32; 4],
}

/// Takes pictures.
pub(super) struct Taker {
    pub(super) take: Building,
    pub(super) shrink: Building,
    pub(super) reflect: Building,
    layouts: [wgpu::BindGroupLayout; 3],
    looking: wgpu::Buffer,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    /// Seen while there is no picture.
    pub(super) empty: [wgpu::TextureView; 2],
}

impl Taker {
    /// Whether nothing has to be waited for.
    pub(super) fn ready(&self) -> bool {
        [&self.take, &self.shrink, &self.reflect]
            .into_iter()
            .all(Building::ready)
    }

    pub(super) fn new(device: &wgpu::Device) -> Self {
        let fragment = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let texture = |sample_type, view_dimension| wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        };
        let float = wgpu::TextureSampleType::Float { filterable: true };
        let source = fragment(0, texture(float, wgpu::TextureViewDimension::D2));
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let depth = texture(
            wgpu::TextureSampleType::Depth,
            wgpu::TextureViewDimension::D2,
        );
        let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Axiom last picture"),
                entries,
            })
        };
        let plain = |at| fragment(at, texture(float, wgpu::TextureViewDimension::D2));
        let layouts = [
            layout(&[
                source,
                fragment(2, uniform),
                fragment(3, depth),
                fragment(5, texture(float, wgpu::TextureViewDimension::D2)),
            ]),
            layout(&[source, fragment(1, filtering), plain(4)]),
            layout(&[
                fragment(0, uniform),
                fragment(1, depth),
                plain(2),
                plain(3),
                plain(4),
                plain(5),
                fragment(6, filtering),
                plain(7),
                plain(8),
            ]),
        ];
        let module = Module::new(
            device,
            "Axiom last picture shader",
            include_str!("../history.wgsl"),
        );
        let reflecting = Module::new(
            device,
            "Axiom reflections shader",
            include_str!("../reflect.wgsl"),
        );
        let pipeline = |module: &Module, layout: &wgpu::BindGroupLayout, entry| {
            Building::new(Recipe {
                targets: 2,
                beside: None,
                samples: 1,
                label: "Axiom last picture",
                module: module.clone(),
                layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Axiom last picture"),
                    bind_group_layouts: &[layout],
                    push_constant_ranges: &[],
                }),
                vertex: "vs_all",
                buffers: Vec::new(),
                cull: None,
                depth: None,
                fragment: Some((
                    entry,
                    Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                )),
            })
        };
        Self {
            take: pipeline(&module, &layouts[0], "fs_take"),
            shrink: pipeline(&module, &layouts[1], "fs_shrink"),
            reflect: pipeline(&reflecting, &layouts[2], "fs_reflect"),
            layouts,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Axiom last picture"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom last picture"),
                size: 48,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            looking: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom reflections"),
                size: std::mem::size_of::<Looking>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            empty: History::new(device, [[2, 2]; 2], Reflections::Low).views,
        }
    }

    /// Keep the picture of a view that was just drawn, and look for what its
    /// shiny places reflect of it; `camera` is where the next one finds that.
    pub(super) fn take(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        history: &mut History,
        source: Source<'_>,
        camera: Mat4,
    ) {
        let copied;
        let mut view = source.view;
        if let Some(shown) = source.shown {
            let usage = shown.usage();
            if !usage.contains(wgpu::TextureUsages::TEXTURE_BINDING) {
                if !usage.contains(wgpu::TextureUsages::COPY_SRC) {
                    history.camera = None;
                    return;
                }
                let fits = |own: &wgpu::Texture| {
                    own.size() == shown.size() && own.format() == shown.format()
                };
                let copy = history.copy.take().filter(fits).unwrap_or_else(|| {
                    device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("Axiom copy of a window"),
                        size: shown.size(),
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: shown.format(),
                        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                });
                encoder.copy_texture_to_texture(
                    shown.as_image_copy(),
                    copy.as_image_copy(),
                    shown.size(),
                );
                copied = copy.create_view(&Default::default());
                view = &copied;
                history.copy = Some(copy);
            }
        }
        let curve = f32::from(u8::from(source.shown.is_some()));
        let [x, y] = source.from.map(|side| side as f32);
        let [a, b] = source.eye.depth_shape();
        let flat = f32::from(u8::from(source.eye.orthographic));
        let [width, height] = history.size[0].map(|side| side as f32);
        let taking = [x, y, curve, 0.0, width, height, 0.0, 0.0, a, b, flat, 0.0];
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&taking));
        let read = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        // A picture of one level has none to compare with.
        let before = match history.levels.as_slice() {
            [_, .., last] => &last[0],
            _ => &self.empty[0],
        };
        for (at, level) in history.levels.iter().enumerate() {
            let first = [
                read(0, view),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(source.depth),
                },
                read(5, before),
            ];
            let [light, glare] = &history.levels[at.saturating_sub(1)];
            let next = [
                read(0, light),
                read(4, glare),
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ];
            let (pipeline, layout, entries): (_, _, &[_]) = match at {
                0 => (&self.take, &self.layouts[0], &first),
                _ => (&self.shrink, &self.layouts[1], &next),
            };
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Axiom last picture"),
                layout,
                entries,
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom last picture"),
                color_attachments: &level.each_ref().map(|view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                }),
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        let eye = &source.eye;
        let (world, front) = (eye.world, eye.front);
        let all = [
            world,
            front,
            world.inverse(),
            front.inverse(),
            history.camera.unwrap_or(camera),
        ];
        // How large a metre is a metre away, up and down the light's picture.
        let up = camera.row(1).truncate().length() * height / 4.0;
        let there = f32::from(u8::from(history.camera.is_some()));
        let looking = Looking {
            matrices: all.map(|own| own.to_cols_array_2d()),
            eye: eye
                .place
                .extend(history.pictures as f32 % 4096.0)
                .to_array(),
            ahead: eye.ahead.extend(flat).to_array(),
            shape: [a, b, curve, there],
            view: [x, y, width, height],
            look: [
                history.quality.steps() as f32,
                history.quality.scale() as f32,
                up,
                history.levels.len() as f32 - 1.0,
            ],
        };
        queue.write_buffer(&self.looking, 0, bytemuck::bytes_of(&looking));
        let now = (history.pictures + 1) as usize % 2;
        let [light, place] = &history.found[1 - now];
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom reflections"),
            layout: &self.layouts[2],
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.looking.as_entire_binding(),
                },
                read(1, source.depth),
                read(2, &history.surface),
                read(3, view),
                read(4, &history.views[0]),
                read(5, &history.views[1]),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                read(7, light),
                read(8, place),
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom reflections"),
            color_attachments: &history.found[now].each_ref().map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            }),
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.reflect);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        history.pictures = history.pictures.wrapping_add(1);
        history.camera = Some(camera);
    }
}
