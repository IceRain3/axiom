//! Screen-space UI (UI Documents, video overlays) drawn after
//! post-processing, before any host overlay.
use super::effects::EffectRenderer;
use crate::effects::{ScreenBatch, ScreenVertex};

pub(super) struct ScreenRenderer {
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    vertices: Option<(wgpu::Buffer, usize)>,
}

impl ScreenRenderer {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom screen layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom screen uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom screen group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            uniform,
            group,
            layout,
            pipelines: Vec::new(),
            vertices: None,
        }
    }

    fn pipeline(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        textures: &wgpu::BindGroupLayout,
    ) -> &wgpu::RenderPipeline {
        if let Some(index) = self.pipelines.iter().position(|(f, _)| *f == format) {
            return &self.pipelines[index].1;
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Axiom screen shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../screen.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Axiom screen pipeline layout"),
            bind_group_layouts: &[&self.layout, textures],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Axiom screen pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_screen"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ScreenVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                }],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_screen"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        self.pipelines.push((format, pipeline));
        &self.pipelines.last().expect("screen pipeline").1
    }

    /// Draw the batches into `target` within `viewport`; returns the draw
    /// calls.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        viewport: [u32; 4],
        batches: &[ScreenBatch],
        textures: &EffectRenderer,
    ) -> usize {
        let vertices: Vec<ScreenVertex> = batches
            .iter()
            .flat_map(|batch| batch.vertices.iter().copied())
            .collect();
        if vertices.is_empty() {
            return 0;
        }
        let [x, y, width, height] = viewport;
        let params = [
            width.max(1) as f32,
            height.max(1) as f32,
            if format.is_srgb() { 1.0 } else { 0.0 },
            0.0,
        ];
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&params));
        let bytes: &[u8] = bytemuck::cast_slice(&vertices);
        if self
            .vertices
            .as_ref()
            .is_none_or(|(_, capacity)| *capacity < bytes.len())
        {
            let capacity = bytes.len().next_power_of_two().max(4096);
            self.vertices = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom screen vertices"),
                    size: capacity as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                capacity,
            ));
        }
        let (buffer, _) = self.vertices.as_ref().expect("screen vertex buffer");
        queue.write_buffer(buffer, 0, bytes);
        let buffer = buffer.clone();
        let group = self.group.clone();
        let pipeline = self
            .pipeline(device, format, textures.texture_layout())
            .clone();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom screen UI"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        let mut first = 0u32;
        let mut draws = 0;
        for batch in batches {
            let count = batch.vertices.len() as u32;
            if count == 0 {
                continue;
            }
            let clip = batch.clip.unwrap_or([0, 0, width, height]);
            let left = clip[0].min(width);
            let top = clip[1].min(height);
            let right = clip[0].saturating_add(clip[2]).min(width);
            let bottom = clip[1].saturating_add(clip[3]).min(height);
            if right > left && bottom > top {
                pass.set_scissor_rect(x + left, y + top, right - left, bottom - top);
                pass.set_bind_group(1, textures.texture_bind(batch.texture), &[]);
                pass.draw(first..first + count, 0..1);
                draws += 1;
            }
            first += count;
        }
        draws
    }
}
