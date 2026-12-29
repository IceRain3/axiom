//! Depth-only passes of the sun's shadow maps, one for each slice of the
//! view (see [`crate::shadows`]), with caster instances of their own.
use super::building::{BufferLayout, Building, Module, Recipe};
use super::{sort_instances, GpuMesh, Instance3d, MeshPool, DEPTH_FORMAT};
use crate::scene3d::{in_front, opacity, NO_SHADOWS, NO_SHADOW_CAST, UNLIT};
use crate::shadows::{Cascade, SHADOW_CASCADES, SHADOW_RESOLUTION};
use crate::visibility::Frustum;
use axiom_assets::Blend;
use glam::Mat4;

struct Slice {
    view: wgpu::TextureView,
    camera: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// (mesh, first instance, end)
    draws: Vec<(u32, u32, u32)>,
}

pub(super) struct ShadowMap {
    pub(super) view: wgpu::TextureView,
    resolution: u32,
    pub(super) sampler: wgpu::Sampler,
    pub(super) pipeline: Building,
    /// For materials with holes.
    pub(super) cutout: Building,
    slices: Vec<Slice>,
    /// Casters of all slices, one slice after the other.
    casters: Vec<Instance3d>,
    kinds: Vec<u8>,
    instances: Option<(wgpu::Buffer, usize)>,
}

fn casts(instance: &Instance3d) -> bool {
    let (alpha, _) = in_front(instance.color[3]);
    let flag = alpha.round();
    // What is more air than thing throws no shadow.
    opacity(alpha) >= 0.5 && flag != UNLIT && flag != NO_SHADOW_CAST && flag != NO_SHADOWS
}

fn maps(device: &wgpu::Device, resolution: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Axiom sun shadow maps"),
        size: wgpu::Extent3d {
            width: resolution,
            height: resolution,
            depth_or_array_layers: SHADOW_CASCADES as u32,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn all_maps(maps: &wgpu::Texture) -> wgpu::TextureView {
    maps.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn one_map(maps: &wgpu::Texture, layer: u32) -> wgpu::TextureView {
    maps.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        ..Default::default()
    })
}

impl ShadowMap {
    /// Maps of another size. True: `view` is a new one.
    pub(super) fn resize(&mut self, device: &wgpu::Device, resolution: u32) -> bool {
        if self.resolution == resolution {
            return false;
        }
        let texture = maps(device, resolution);
        self.view = all_maps(&texture);
        for (layer, slice) in self.slices.iter_mut().enumerate() {
            slice.view = one_map(&texture, layer as u32);
        }
        self.resolution = resolution;
        true
    }

    pub(super) fn new(
        device: &wgpu::Device,
        buffers: Vec<BufferLayout>,
        materials: &wgpu::BindGroupLayout,
    ) -> Self {
        let texture = maps(device, SHADOW_RESOLUTION);
        let view = all_maps(&texture);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Axiom shadow comparison sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom shadow camera layout"),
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
        let module = Module::new(
            device,
            "Axiom shadow shader",
            include_str!("../shadow.wgsl"),
        );
        let recipe = |cutout: bool| {
            let layouts = [&camera_layout, materials];
            Recipe {
                samples: 1,
                label: "Axiom shadow depth pipeline",
                module: module.clone(),
                layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Axiom shadow layout"),
                    bind_group_layouts: &layouts[..1 + usize::from(cutout)],
                    push_constant_ranges: &[],
                }),
                vertex: if cutout { "vs_cutout" } else { "vs_shadow" },
                buffers: buffers.clone(),
                cull: None,
                depth: Some(wgpu::DepthStencilState {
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
                fragment: cutout.then_some(("fs_cutout", None)),
            }
        };
        let pipeline = Building::begun(recipe(false));
        let cutout = Building::new(recipe(true));
        let slices = (0..SHADOW_CASCADES as u32)
            .map(|layer| {
                let camera = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom shadow camera"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Axiom shadow camera group"),
                    layout: &camera_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: camera.as_entire_binding(),
                    }],
                });
                Slice {
                    view: one_map(&texture, layer),
                    camera,
                    group,
                    draws: Vec::new(),
                }
            })
            .collect();
        Self {
            view,
            resolution: SHADOW_RESOLUTION,
            sampler,
            pipeline,
            cutout,
            slices,
            casters: Vec::new(),
            kinds: Vec::new(),
            instances: None,
        }
    }

    /// Choose what throws shadows into each slice: also things the camera
    /// does not see. Returns the uploaded bytes.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cascades: &[Cascade],
        meshes: &MeshPool<GpuMesh>,
        batches: &[(u32, &[Instance3d])],
    ) -> usize {
        self.casters.clear();
        let volumes: Vec<Frustum> = (cascades.iter())
            .map(|cascade| Frustum::new(cascade.view_projection))
            .collect();
        // A bit for each cascade an instance throws its shadow in.
        sort_instances(&mut self.kinds, meshes, batches, |mesh, instance| {
            if mesh.settings.blend == Blend::Alpha || !casts(instance) {
                return 0;
            }
            let model = Mat4::from_cols_array_2d(&instance.model);
            let inside = volumes.iter().enumerate();
            let inside = inside.filter(|(_, volume)| volume.visible(model, mesh.bounds));
            inside.fold(0, |all, (at, _)| all | 1 << at)
        });
        for (at, (slice, cascade)) in self.slices.iter_mut().zip(cascades).enumerate() {
            let matrix = cascade.view_projection;
            queue.write_buffer(
                &slice.camera,
                0,
                bytemuck::bytes_of(&matrix.to_cols_array_2d()),
            );
            slice.draws.clear();
            let mut begin = 0;
            for &(id, instances) in batches {
                let kinds = &self.kinds[begin..begin + instances.len()];
                begin += instances.len();
                let first = self.casters.len() as u32;
                let inside = instances.iter().zip(kinds);
                let inside = inside.filter(|(_, kind)| **kind & (1 << at) != 0);
                self.casters.extend(inside.map(|(instance, _)| *instance));
                let end = self.casters.len() as u32;
                if end != first {
                    slice.draws.push((id, first, end));
                }
            }
        }
        let needed = self.casters.len();
        if needed == 0 {
            return 0;
        }
        if self
            .instances
            .as_ref()
            .is_none_or(|(_, capacity)| *capacity < needed)
        {
            let capacity = needed.next_power_of_two().max(1024);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom shadow caster instances"),
                size: (capacity * std::mem::size_of::<Instance3d>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instances = Some((buffer, capacity));
        }
        let (buffer, _) = self.instances.as_ref().expect("shadow casters");
        let bytes: &[u8] = bytemuck::cast_slice(&self.casters);
        queue.write_buffer(buffer, 0, bytes);
        bytes.len()
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &MeshPool<GpuMesh>,
    ) -> usize {
        let mut draws = 0;
        for slice in &self.slices {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom sun shadow pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &slice.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let Some((buffer, _)) = self.instances.as_ref().filter(|_| !slice.draws.is_empty())
            else {
                continue;
            };
            pass.set_bind_group(0, &slice.group, &[]);
            pass.set_vertex_buffer(1, buffer.slice(..));
            for &(id, first, end) in &slice.draws {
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
                draws += 1;
            }
        }
        draws
    }
}
