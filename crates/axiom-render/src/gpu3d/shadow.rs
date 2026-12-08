//! Depth-only directional shadow pass with independent caster instances.
use super::{GpuMesh, Instance3d, MeshPool, DEPTH_FORMAT};
use crate::shadows::SHADOW_RESOLUTION;
use axiom_runtime::MAX_ENTITIES;
use glam::Mat4;

pub(super) struct ShadowMap {
    pub(super) view: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
    camera: wgpu::Buffer,
    group: wgpu::BindGroup,
    instances: Option<wgpu::Buffer>,
}

impl ShadowMap {
    pub(super) fn new(device: &wgpu::Device, layouts: &[wgpu::VertexBufferLayout<'_>]) -> Self {
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Axiom directional shadow map"),
                size: wgpu::Extent3d {
                    width: SHADOW_RESOLUTION,
                    height: SHADOW_RESOLUTION,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Axiom shadow comparison sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Axiom shadow shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shadow.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Axiom shadow depth pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: layouts,
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview: None,
            cache: None,
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom shadow camera"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom shadow camera group"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        Self {
            view,
            sampler,
            pipeline,
            camera,
            group,
            instances: None,
        }
    }

    /// Separate buffer preserves off-camera casters even when the main pass culls.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        matrix: Mat4,
        batches: &[(u32, &[Instance3d])],
    ) {
        let buffer = self.instances.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom shadow caster instances"),
                size: (MAX_ENTITIES * std::mem::size_of::<Instance3d>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&matrix.to_cols_array_2d()),
        );
        let mut offset = 0u64;
        for &(_, instances) in batches {
            if !instances.is_empty() {
                let bytes = bytemuck::cast_slice(instances);
                queue.write_buffer(buffer, offset, bytes);
                offset += bytes.len() as u64;
            }
        }
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &MeshPool<GpuMesh>,
        batches: &[(u32, &[Instance3d])],
    ) -> usize {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Axiom directional shadow pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_vertex_buffer(
            1,
            self.instances
                .as_ref()
                .expect("prepared shadow buffer")
                .slice(..),
        );
        let mut first = 0u32;
        let mut draws = 0;
        for &(id, instances) in batches {
            let end = first + instances.len() as u32;
            if end != first {
                let mesh = meshes.get(id).expect("validated mesh handle");
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, first..end);
                draws += 1;
            }
            first = end;
        }
        draws
    }
}
