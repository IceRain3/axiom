//! Depth-only passes of the sun's shadow maps, one for each slice of the
//! view (see [`crate::shadows`]), with caster instances of their own.
use super::building::{BufferLayout, Building, Module, Recipe};
use super::{sort_instances, GpuMesh, Instance3d, MeshPool, DEPTH_FORMAT};
use crate::lamp_shadows::{LampMaps, LAMP_SHADOW_RESOLUTION};
use crate::scene3d::{in_front, opacity, NO_SHADOWS, NO_SHADOW_CAST, UNLIT};
use crate::shadows::{Cascade, SHADOW_CASCADES, SHADOW_RESOLUTION};
use crate::visibility::Frustum;
use axiom_assets::Blend;
use glam::Mat4;
use std::cell::Cell;

struct Slice {
    view: wgpu::TextureView,
    camera: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// (mesh, first instance, end)
    draws: Vec<(u32, u32, u32)>,
    /// Nothing is in it: it need not be emptied again.
    empty: Cell<bool>,
}

pub(super) struct ShadowMap {
    pub(super) view: wgpu::TextureView,
    resolution: u32,
    pub(super) sampler: wgpu::Sampler,
    pub(super) pipeline: Building,
    /// For materials with holes.
    pub(super) cutout: Building,
    camera_layout: wgpu::BindGroupLayout,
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
    let layers = SHADOW_CASCADES as u32;
    maps_of(device, "Axiom sun shadow maps", resolution, layers)
}

fn maps_of(device: &wgpu::Device, label: &str, resolution: u32, layers: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: resolution,
            height: resolution,
            depth_or_array_layers: layers,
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

/// The casters of all slices onto the card; how many bytes.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    casters: &[Instance3d],
    instances: &mut Option<(wgpu::Buffer, usize)>,
) -> usize {
    let needed = casters.len();
    if needed == 0 {
        return 0;
    }
    if instances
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
        *instances = Some((buffer, capacity));
    }
    let (buffer, _) = instances.as_ref().expect("shadow casters");
    let bytes: &[u8] = bytemuck::cast_slice(casters);
    queue.write_buffer(buffer, 0, bytes);
    bytes.len()
}

/// A view maps are drawn from.
fn slice(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, view: wgpu::TextureView) -> Slice {
    let camera = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Axiom shadow camera"),
        size: 64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Axiom shadow camera group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera.as_entire_binding(),
        }],
    });
    Slice {
        view,
        camera,
        group,
        draws: Vec::new(),
        empty: Cell::new(false),
    }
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
                targets: 1,
                beside: None,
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
            .map(|layer| slice(device, &camera_layout, one_map(&texture, layer)))
            .collect();
        Self {
            view,
            resolution: SHADOW_RESOLUTION,
            sampler,
            pipeline,
            cutout,
            camera_layout,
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
        upload(device, queue, &self.casters, &mut self.instances)
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &MeshPool<GpuMesh>,
    ) -> usize {
        self.draw(encoder, meshes, &self.slices, self.instances.as_ref())
    }

    /// The maps of slices with their casters.
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        meshes: &MeshPool<GpuMesh>,
        slices: &[Slice],
        instances: Option<&(wgpu::Buffer, usize)>,
    ) -> usize {
        let mut draws = 0;
        for slice in slices {
            let empty = slice.draws.is_empty();
            if slice.empty.replace(empty) && empty {
                continue;
            }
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
            let Some((buffer, _)) = instances.filter(|_| !slice.draws.is_empty()) else {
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

/// The maps of lamps ([`crate::lamp_shadows`]): as many as a frame wanted
/// most, made when the first lamp asks for one.
pub(super) struct LampShadows {
    pub(super) view: wgpu::TextureView,
    /// The views of all maps, for the shader.
    pub(super) matrices: wgpu::Buffer,
    texture: wgpu::Texture,
    slices: Vec<Slice>,
    casters: Vec<Instance3d>,
    kinds: Vec<u32>,
    instances: Option<(wgpu::Buffer, usize)>,
}

impl LampShadows {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        // A small one until there are any.
        let texture = maps_of(device, "Axiom lamp shadow maps", 1, 1);
        Self {
            view: all_maps(&texture),
            matrices: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom lamp shadow views"),
                size: (crate::lamp_shadows::MAX_LAMP_MAPS * std::mem::size_of::<Mat4>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            texture,
            slices: Vec::new(),
            casters: Vec::new(),
            kinds: Vec::new(),
            instances: None,
        }
    }

    /// Room for the maps of a frame. True: `view` is a new one.
    pub(super) fn fit(&mut self, device: &wgpu::Device, map: &ShadowMap, count: usize) -> bool {
        let size = self.texture.size();
        let there = match size.width == LAMP_SHADOW_RESOLUTION {
            true => size.depth_or_array_layers as usize,
            false => 0,
        };
        if count <= there {
            return false;
        }
        // Not anew for each lamp more.
        let layers = (count.next_multiple_of(4)).min(crate::lamp_shadows::MAX_LAMP_MAPS) as u32;
        let label = "Axiom lamp shadow maps";
        self.texture = maps_of(device, label, LAMP_SHADOW_RESOLUTION, layers);
        self.view = all_maps(&self.texture);
        self.slices = (0..layers)
            .map(|layer| slice(device, &map.camera_layout, one_map(&self.texture, layer)))
            .collect();
        true
    }

    /// What throws shadows into which map.
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        maps: &LampMaps,
        meshes: &MeshPool<GpuMesh>,
        batches: &[(u32, &[Instance3d])],
    ) -> usize {
        let views: Vec<[[f32; 4]; 4]> = maps.views.iter().map(Mat4::to_cols_array_2d).collect();
        queue.write_buffer(&self.matrices, 0, bytemuck::cast_slice(&views));
        let volumes: Vec<Frustum> = maps.views.iter().map(|view| Frustum::new(*view)).collect();
        // A bit for each map.
        sort_instances(&mut self.kinds, meshes, batches, |mesh, instance| {
            if mesh.settings.blend == Blend::Alpha || !casts(instance) {
                return 0;
            }
            let model = Mat4::from_cols_array_2d(&instance.model);
            let middle = model.transform_point3(mesh.bounds.center);
            let half = mesh.bounds.half_extent;
            let wide = (model.x_axis.truncate() * half.x).length()
                + (model.y_axis.truncate() * half.y).length()
                + (model.z_axis.truncate() * half.z).length();
            let mut all = 0u32;
            for (at, (volume, (place, range))) in volumes.iter().zip(&maps.reach).enumerate() {
                // Most things are near no lamp, which is quick to see.
                let near = middle.distance_squared(*place) <= (range + wide) * (range + wide);
                if near && volume.visible(model, mesh.bounds) {
                    all |= 1 << at;
                }
            }
            all
        });
        self.casters.clear();
        for (at, slice) in self.slices.iter_mut().enumerate() {
            slice.draws.clear();
            let Some(view) = views.get(at) else {
                continue;
            };
            queue.write_buffer(&slice.camera, 0, bytemuck::bytes_of(view));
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
        upload(device, queue, &self.casters, &mut self.instances)
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        map: &ShadowMap,
        meshes: &MeshPool<GpuMesh>,
        count: usize,
    ) -> usize {
        map.draw(
            encoder,
            meshes,
            &self.slices[..count],
            self.instances.as_ref(),
        )
    }
}
