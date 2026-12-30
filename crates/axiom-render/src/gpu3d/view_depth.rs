//! How far away what a view shows is, drawn before the view itself: shiny
//! surfaces look there for what stands between them and the sky.
use super::building::{BufferLayout, Building, Module, Recipe};
use super::{GpuMesh, MeshPool, DEPTH_FORMAT};
use axiom_assets::Blend;
use glam::Mat4;

/// The world, then what is drawn over it.
const LAYERS: u32 = 2;

struct Depths {
    size: [u32; 2],
    all: wgpu::TextureView,
    layers: [wgpu::TextureView; LAYERS as usize],
}

pub(super) struct ViewDepth {
    pub(super) pipeline: Building,
    /// For materials with holes.
    pub(super) cutout: Building,
    cameras: [(wgpu::Buffer, wgpu::BindGroup); LAYERS as usize],
    /// Those of the last frames: a host may draw views of several sizes in
    /// turn. The first is that of the frame.
    known: Vec<Depths>,
}

fn depths(device: &wgpu::Device, size: [u32; 2]) -> Depths {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Axiom view depth"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: LAYERS,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = |dimension, layer, count| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(dimension),
            base_array_layer: layer,
            array_layer_count: Some(count),
            ..Default::default()
        })
    };
    Depths {
        size,
        all: view(wgpu::TextureViewDimension::D2Array, 0, LAYERS),
        layers: std::array::from_fn(|at| view(wgpu::TextureViewDimension::D2, at as u32, 1)),
    }
}

impl ViewDepth {
    pub(super) fn new(
        device: &wgpu::Device,
        buffers: Vec<BufferLayout>,
        materials: &wgpu::BindGroupLayout,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom view depth layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let source = include_str!("../view_depth.wgsl");
        let module = Module::new(device, "Axiom view depth shader", source);
        let recipe = |cutout: bool| Recipe {
            targets: 1,
            samples: 1,
            label: "Axiom view depth pipeline",
            module: module.clone(),
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Axiom view depth layout"),
                bind_group_layouts: &[&layout, materials][..1 + usize::from(cutout)],
                push_constant_ranges: &[],
            }),
            vertex: if cutout { "vs_cutout" } else { "vs_seen" },
            buffers: buffers.clone(),
            cull: None,
            depth: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            fragment: cutout.then_some(("fs_cutout", None)),
        };
        let cameras = std::array::from_fn(|_| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom view depth camera"),
                size: 80,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Axiom view depth camera group"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            (buffer, group)
        });
        Self {
            pipeline: Building::new(recipe(false)),
            cutout: Building::new(recipe(true)),
            cameras,
            known: vec![depths(device, [1, 1])],
        }
    }

    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.known[0].all
    }

    /// Depths of a view of this size. True: `view` is another one.
    pub(super) fn fit(&mut self, device: &wgpu::Device, size: [u32; 2]) -> bool {
        const MOST: usize = 3;
        if self.known[0].size == size {
            return false;
        }
        let own = match self.known.iter().position(|own| own.size == size) {
            Some(at) => self.known.remove(at),
            None => depths(device, size),
        };
        self.known.truncate(MOST - 1);
        self.known.insert(0, own);
        true
    }

    /// Draw what the opaque pass will, from the same buffer: `draws` are
    /// (mesh, first instance, end, mirrored).
    pub(super) fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &MeshPool<GpuMesh>,
        instances: &wgpu::Buffer,
        draws: &[(u32, u32, u32, bool)],
        (world, front): (Mat4, Option<Mat4>),
    ) {
        let views = [Some(world), front];
        for (at, matrix) in views.into_iter().enumerate() {
            let (buffer, group) = &self.cameras[at];
            if let Some(matrix) = matrix {
                let mut own = [0.0f32; 20];
                own[..16].copy_from_slice(&matrix.to_cols_array());
                own[16] = at as f32;
                queue.write_buffer(buffer, 0, bytemuck::cast_slice(&own));
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom view depth pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.known[0].layers[at],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if matrix.is_none() || draws.is_empty() {
                continue;
            }
            pass.set_bind_group(0, group, &[]);
            pass.set_vertex_buffer(1, instances.slice(..));
            for &(id, first, end, _) in draws {
                let mesh = meshes.get(id).expect("validated mesh handle");
                if mesh.settings.blend == Blend::Cutout {
                    pass.set_pipeline(&self.cutout);
                    pass.set_bind_group(1, &mesh.material_group, &[]);
                } else {
                    pass.set_pipeline(&self.pipeline);
                }
                pass.set_vertex_buffer(0, mesh.vertices.slice(mesh.first_byte..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(mesh.range(), 0, first..end);
            }
        }
    }
}
