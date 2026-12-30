//! What a view showed last, for reflections in its next picture.
use super::building::{Building, Module, Recipe};
use super::post::HDR_FORMAT;
use glam::Mat4;
use std::sync::atomic::{AtomicU64, Ordering};

/// Pictures, each half as large as the one before.
const LEVELS: u32 = 6;

/// The pictures of one view.
pub(super) struct History {
    /// No other has this one.
    pub(super) id: u64,
    size: [u32; 2],
    pub(super) view: wgpu::TextureView,
    levels: Vec<wgpu::TextureView>,
    /// A copy of a window's picture, which shaders cannot read.
    copy: Option<wgpu::Texture>,
    /// Where the camera was; None: there is no picture yet.
    pub(super) camera: Option<Mat4>,
}

impl History {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let half = size.map(|side| side.div_ceil(2).max(1));
        let count = LEVELS.min(half[0].min(half[1]).ilog2() + 1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let level = |at| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: at,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            size,
            view: texture.create_view(&Default::default()),
            levels: (0..count).map(level).collect(),
            copy: None,
            camera: None,
        }
    }

    /// The pictures of a view of this size.
    pub(super) fn of<'a>(
        own: &'a mut Option<Self>,
        device: &wgpu::Device,
        size: [u32; 2],
    ) -> &'a mut Self {
        if own.as_ref().is_some_and(|own| own.size != size) {
            *own = None;
        }
        own.get_or_insert_with(|| Self::new(device, size))
    }

    pub(super) fn count(&self) -> usize {
        self.levels.len()
    }
}

/// Where a picture is taken from.
pub(super) struct Source<'a> {
    pub view: &'a wgpu::TextureView,
    /// Of a picture on its way to a screen, which has a tone curve.
    pub shown: Option<&'a wgpu::Texture>,
    pub from: [u32; 2],
    pub depth: &'a wgpu::TextureView,
}

/// Takes pictures.
pub(super) struct Taker {
    pub(super) take: Building,
    pub(super) shrink: Building,
    layouts: [wgpu::BindGroupLayout; 2],
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    /// Seen while there is no picture.
    pub(super) empty: wgpu::TextureView,
}

impl Taker {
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
            wgpu::TextureViewDimension::D2Array,
        );
        let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = |entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Axiom last picture"),
                entries,
            })
        };
        let layouts = [
            layout(&[source, fragment(2, uniform), fragment(3, depth)]),
            layout(&[source, fragment(1, filtering)]),
        ];
        let module = Module::new(
            device,
            "Axiom last picture shader",
            include_str!("../history.wgsl"),
        );
        let pipeline = |layout: &wgpu::BindGroupLayout, entry| {
            Building::new(Recipe {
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
            take: pipeline(&layouts[0], "fs_take"),
            shrink: pipeline(&layouts[1], "fs_shrink"),
            layouts,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Axiom last picture"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom last picture"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            empty: History::new(device, [2, 2]).view,
        }
    }

    /// Keep the picture of a view that was just drawn from `camera`.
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
        let taking = [source.from[0] as f32, source.from[1] as f32, curve, 0.0];
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&taking));
        let read = |view| wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        };
        for (at, level) in history.levels.iter().enumerate() {
            let first = [
                read(view),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(source.depth),
                },
            ];
            let next = [
                read(&history.levels[at.saturating_sub(1)]),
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
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: level,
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
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        history.camera = Some(camera);
    }
}
