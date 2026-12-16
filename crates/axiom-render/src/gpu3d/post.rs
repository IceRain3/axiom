//! Lazy scene-linear HDR target, quarter-resolution bloom and final composition.
use crate::postprocess::PostSettings;

pub(super) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

struct Targets {
    size: [u32; 2],
    scene: wgpu::TextureView,
    bright: wgpu::TextureView,
    scratch: wgpu::TextureView,
    extract_group: wgpu::BindGroup,
    blur_x_group: wgpu::BindGroup,
    blur_y_group: wgpu::BindGroup,
    composite_group: wgpu::BindGroup,
    plain_group: wgpu::BindGroup,
}

pub(super) struct PostProcess {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    extract: wgpu::RenderPipeline,
    blur_x: wgpu::RenderPipeline,
    blur_y: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    targets: Option<Targets>,
    surface_srgb: bool,
}

impl PostProcess {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom post layout"),
            entries: &[
                texture(0),
                texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Axiom post pipeline layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Axiom post shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../post.wgsl").into()),
        });
        let pipeline = |entry_point, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Axiom fullscreen pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_screen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview: None,
                cache: None,
            })
        };
        let extract = pipeline("fs_bright", HDR_FORMAT);
        let blur_x = pipeline("fs_blur_x", HDR_FORMAT);
        let blur_y = pipeline("fs_blur_y", HDR_FORMAT);
        let composite = pipeline("fs_composite", format);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Axiom post linear sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom post settings"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            sampler,
            uniform,
            extract,
            blur_x,
            blur_y,
            composite,
            targets: None,
            surface_srgb: format.is_srgb(),
        }
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: [u32; 2],
        settings: PostSettings,
    ) {
        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.size != size)
        {
            let texture = |label: &str, [width, height]: [u32; 2]| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: HDR_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&Default::default())
            };
            let scene = texture("Axiom HDR scene", size);
            let reduced = size.map(|side| side.div_ceil(4).max(1));
            let bright = texture("Axiom bloom bright", reduced);
            let scratch = texture("Axiom bloom scratch", reduced);
            let group = |source: &wgpu::TextureView, glow: &wgpu::TextureView| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Axiom post textures"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(source),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(glow),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: self.uniform.as_entire_binding(),
                        },
                    ],
                })
            };
            let extract_group = group(&scene, &scene);
            let blur_x_group = group(&bright, &bright);
            let blur_y_group = group(&scratch, &scratch);
            let composite_group = group(&scene, &bright);
            let plain_group = group(&scene, &scene);
            self.targets = Some(Targets {
                size,
                scene,
                bright,
                scratch,
                extract_group,
                blur_x_group,
                blur_y_group,
                composite_group,
                plain_group,
            });
        }
        let params = [
            settings.exposure(),
            settings.threshold,
            if settings.bloom_active() {
                settings.strength
            } else {
                0.0
            },
            if self.surface_srgb { 0.0 } else { 1.0 },
            settings.color_filter[0],
            settings.color_filter[1],
            settings.color_filter[2],
            settings.saturation,
            settings.contrast,
            settings.vignette,
            0.0,
            0.0,
        ];
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
    }

    pub(super) fn scene_view(&self) -> &wgpu::TextureView {
        &self.targets.as_ref().expect("prepared HDR target").scene
    }

    pub(super) fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        kind: crate::graph::FramePass,
        bloom: bool,
    ) {
        use crate::graph::FramePass;
        let targets = self.targets.as_ref().expect("prepared HDR targets");
        match kind {
            FramePass::BloomExtract => draw(
                encoder,
                &targets.bright,
                &self.extract,
                &targets.extract_group,
            ),
            FramePass::BloomHorizontal => draw(
                encoder,
                &targets.scratch,
                &self.blur_x,
                &targets.blur_x_group,
            ),
            FramePass::BloomVertical => draw(
                encoder,
                &targets.bright,
                &self.blur_y,
                &targets.blur_y_group,
            ),
            FramePass::Composite => {
                let group = if bloom {
                    &targets.composite_group
                } else {
                    &targets.plain_group
                };
                draw(encoder, output, &self.composite, group);
            }
            _ => unreachable!("not a post-processing pass"),
        }
    }
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Axiom post pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
