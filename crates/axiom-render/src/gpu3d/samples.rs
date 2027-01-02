//! Smooth edges (MSAA): the scene is drawn into a picture with several
//! samples for each pixel, which becomes the usual one when it is done.
use super::building::{Building, Module, Recipe};
use super::DEPTH_FORMAT;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Samples of a pixel there may be.
pub const SAMPLES: [u32; 4] = [1, 2, 4, 8];

/// Which way a surface looks and how rough it is, beside its colour.
pub(super) const SURFACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb10a2Unorm;

/// What the pipelines are made for now, how many samples and whether they
/// write the surface for reflections; all of a renderer look at one.
#[derive(Clone)]
pub(super) struct Samples(Arc<(AtomicU32, AtomicBool)>);

impl Default for Samples {
    fn default() -> Self {
        Self(Arc::new((AtomicU32::new(1), AtomicBool::new(false))))
    }
}

impl Samples {
    pub fn get(&self) -> u32 {
        self.0 .0.load(Ordering::Relaxed)
    }

    pub fn set(&self, count: u32) {
        self.0 .0.store(count, Ordering::Relaxed);
    }

    pub fn surface(&self) -> bool {
        self.0 .1.load(Ordering::Relaxed)
    }

    pub fn set_surface(&self, wanted: bool) {
        self.0 .1.store(wanted, Ordering::Relaxed);
    }

    /// Where the pipelines for it are among others.
    pub fn index(&self) -> usize {
        self.get().trailing_zeros() as usize
    }
}

/// The pictures a scene is drawn into.
pub(super) struct Target {
    key: (u32, [u32; 2], wgpu::TextureFormat),
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    /// See [`SURFACE_FORMAT`]; when it is wanted.
    pub surface: Option<wgpu::TextureView>,
    /// What the shader that takes its depth over reads.
    group: Option<wgpu::BindGroup>,
}

/// Those of the last frames: a host may draw views of several sizes in turn.
#[derive(Default)]
pub(super) struct Targets {
    known: Vec<Target>,
    /// Takes the nearest depth of each pixel over for what reads it.
    depth: Option<(Building, wgpu::BindGroupLayout)>,
}

const DEPTH: &str = "
@group(0) @binding(0) var samples: texture_multisampled_2d<f32>;
@vertex
fn vs_all(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
}
@fragment
fn fs_depth(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
    var nearest = textureLoad(samples, vec2<i32>(at.xy), 0).x;
    for (var i = 1; i < i32(textureNumSamples(samples)); i += 1) {
        nearest = max(nearest, textureLoad(samples, vec2<i32>(at.xy), i).x);
    }
    return nearest;
}
";

impl Targets {
    /// Let go of the pictures, as when there are other numbers of samples.
    pub fn clear(&mut self) {
        self.known.clear();
    }

    pub fn of(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
        size: [u32; 2],
        format: wgpu::TextureFormat,
        surface: bool,
    ) -> &Target {
        const MOST: usize = 3;
        let key = (samples, size, format);
        let known = self
            .known
            .iter()
            .position(|own| own.key == key && own.surface.is_some() == surface);
        let target = match known {
            Some(at) => self.known.remove(at),
            None => {
                let picture = |label, format, usage| {
                    let texture = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size[0],
                            height: size[1],
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: samples,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: usage | wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    });
                    texture.create_view(&Default::default())
                };
                Target {
                    key,
                    color: picture("Axiom samples", format, wgpu::TextureUsages::empty()),
                    depth: picture(
                        "Axiom depth of samples",
                        DEPTH_FORMAT,
                        wgpu::TextureUsages::TEXTURE_BINDING,
                    ),
                    surface: surface.then(|| {
                        let none = wgpu::TextureUsages::empty();
                        picture("Axiom surfaces of samples", SURFACE_FORMAT, none)
                    }),
                    group: None,
                }
            }
        };
        self.known.truncate(MOST - 1);
        self.known.insert(0, target);
        &self.known[0]
    }

    /// The depth of the picture asked for last, into one with a sample.
    pub fn take_depth(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        into: &wgpu::TextureView,
    ) {
        let (pipeline, layout) = self.depth.get_or_insert_with(|| {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Axiom depth of samples"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: true,
                    },
                    count: None,
                }],
            });
            let pipeline = Building::new(Recipe {
                targets: 1,
                beside: None,
                label: "Axiom depth of samples",
                module: Module::new(device, "Axiom depth of samples", DEPTH),
                layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: None,
                    bind_group_layouts: &[&layout],
                    push_constant_ranges: &[],
                }),
                vertex: "vs_all",
                buffers: Vec::new(),
                cull: None,
                depth: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Always,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                fragment: Some(("fs_depth", None)),
                samples: 1,
            });
            (pipeline, layout)
        });
        let Some(target) = self.known.first_mut() else {
            return;
        };
        let group = target.group.get_or_insert_with(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Axiom depth of samples"),
                layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&target.depth),
                }],
            })
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom depth of samples"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: into,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &*group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The picture asked for last, done: one colour for each pixel.
    pub fn finish(&self, encoder: &mut wgpu::CommandEncoder, into: &wgpu::TextureView) {
        let Some(target) = self.known.first() else {
            return;
        };
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom samples to pixels"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color,
                resolve_target: Some(into),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
    }
}

/// Samples the card can draw, resolve and keep a depth for.
pub(super) fn able(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    formats: &[wgpu::TextureFormat],
) -> Vec<u32> {
    // Without that only what every card can.
    let special = device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let fits = |count: &u32| {
        *count == 1
            || (special || *count == 4)
                && formats.iter().chain([&DEPTH_FORMAT]).all(|format| {
                    let flags = adapter.get_texture_format_features(*format).flags;
                    let resolves = *format == DEPTH_FORMAT
                        || flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
                    resolves && flags.sample_count_supported(*count)
                })
    };
    SAMPLES.into_iter().filter(fits).collect()
}
