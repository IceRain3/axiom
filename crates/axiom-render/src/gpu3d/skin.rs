//! Meshes with bones, deformed by the graphics card: the host gives the
//! matrices of the bones, and a compute pass before the frame writes the
//! vertices everything else draws.
use super::{Renderer3d, Vertex};
use crate::visibility::Bounds;
use axiom_core::{Error, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use wgpu::util::DeviceExt;

/// Bones of a mesh and how its vertices hang on them.
pub struct SkinBinding<'a> {
    /// Up to four bones of each vertex, in the order of the mesh, with
    /// weights that make one together.
    pub influences: &'a [([u16; 4], [f32; 4])],
    pub joints: usize,
    /// A box around what hangs on each bone, in the unposed mesh; None:
    /// nothing does.
    pub boxes: Vec<Option<(Vec3, Vec3)>>,
    /// Another number for each such mesh: those of one number are the same,
    /// and the card has it once ([`Renderer3d::bind_known_skin`]).
    pub id: u64,
}

/// The unposed mesh on the card, for all that show it.
struct Unposed {
    bound: wgpu::Buffer,
    /// All of its vertices, as whatever draws them wants them.
    whole: wgpu::Buffer,
    joints: usize,
    vertices: u32,
    boxes: Vec<Option<(Vec3, Vec3)>>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Bound {
    position: [f32; 3],
    joints_low: [u16; 2],
    normal: [f32; 3],
    joints_high: [u16; 2],
    weights: [f32; 4],
}

/// What a mesh with bones has on the card.
pub(super) struct GpuSkin {
    bones: wgpu::Buffer,
    group: wgpu::BindGroup,
    unposed: Arc<Unposed>,
    /// The bones were moved since the vertices were worked out.
    pending: bool,
}

#[derive(Default)]
pub(super) struct Skinner {
    pipeline: Option<wgpu::ComputePipeline>,
    /// Some mesh waits for its vertices.
    waiting: bool,
    known: HashMap<u64, Weak<Unposed>>,
    /// Vertex buffers that begin as the unposed mesh.
    fresh: Vec<(Arc<Unposed>, wgpu::Buffer)>,
}

impl Skinner {
    fn pipeline(&mut self, device: &wgpu::Device) -> &wgpu::ComputePipeline {
        self.pipeline.get_or_insert_with(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Axiom bones"),
                source: wgpu::ShaderSource::Wgsl(include_str!("../skin.wgsl").into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Axiom bones"),
                layout: None,
                module: &module,
                entry_point: Some("cs_skin"),
                compilation_options: Default::default(),
                cache: None,
            })
        })
    }
}

impl Renderer3d {
    /// Whether the graphics card can deform meshes with bones. If not, the
    /// host does it ([`Renderer3d::update_mesh_vertices`]).
    pub fn can_skin(&self) -> bool {
        self.gpu.context.can_compute()
    }

    /// Give an uploaded mesh bones; its vertices are the unposed ones until
    /// [`Renderer3d::pose_mesh`].
    pub fn bind_skin(
        &mut self,
        handle: u32,
        vertices: &[axiom_assets::Vertex],
        binding: &SkinBinding<'_>,
    ) -> Result<()> {
        let count = vertices.len();
        let fits = |joint: u16, weight: f32| weight == 0.0 || usize::from(joint) < binding.joints;
        let mut influences = binding.influences.iter();
        if binding.influences.len() != count
            || binding.boxes.len() != binding.joints
            || !influences.all(|(joints, weights)| {
                joints
                    .iter()
                    .zip(weights)
                    .all(|(j, w)| w.is_finite() && fits(*j, *w))
            })
        {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        let device = &self.gpu.device;
        let bound: Vec<Bound> = vertices
            .iter()
            .zip(binding.influences)
            .map(|(vertex, (joints, weights))| Bound {
                position: vertex.position,
                joints_low: [joints[0], joints[1]],
                normal: vertex.normal,
                joints_high: [joints[2], joints[3]],
                weights: *weights,
            })
            .collect();
        let bound = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Axiom unposed vertices"),
            contents: bytemuck::cast_slice(&bound),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let own: Vec<Vertex> = vertices.iter().map(Vertex::from).collect();
        let whole = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Axiom unposed mesh"),
            contents: bytemuck::cast_slice(&own),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        let unposed = Arc::new(Unposed {
            bound,
            whole,
            joints: binding.joints,
            vertices: count as u32,
            boxes: binding.boxes.clone(),
        });
        let known = &mut self.skinner.known;
        known.retain(|_, unposed| unposed.strong_count() > 0);
        known.insert(binding.id, Arc::downgrade(&unposed));
        self.hang(handle, unposed)
    }

    /// [`Renderer3d::bind_skin`] with what another mesh was given under the
    /// same number; false when the card has it no more.
    pub fn bind_known_skin(&mut self, handle: u32, id: u64) -> Result<bool> {
        let known = self.skinner.known.get(&id).and_then(Weak::upgrade);
        known.map_or(Ok(false), |unposed| {
            self.hang(handle, unposed).map(|()| true)
        })
    }

    fn hang(&mut self, handle: u32, unposed: Arc<Unposed>) -> Result<()> {
        let device = &self.gpu.device;
        let layout = self.skinner.pipeline(device).get_bind_group_layout(0);
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        if mesh.vertex_count != unposed.vertices as usize {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        let bones = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom bones"),
            size: (unposed.joints.max(1) * std::mem::size_of::<Mat4>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        mesh.vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom posed vertices"),
            size: unposed.whole.size(),
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fresh = (unposed.clone(), mesh.vertices.clone());
        self.skinner.fresh.push(fresh);
        self.skinner.waiting = true;
        let entries = [(0, &unposed.bound), (1, &bones), (2, &mesh.vertices)];
        let entries = entries.map(
            |(binding, buffer): (u32, &wgpu::Buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            },
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom bones"),
            layout: &layout,
            entries: &entries,
        });
        mesh.skin = Some(GpuSkin {
            bones,
            group,
            unposed,
            pending: false,
        });
        Ok(())
    }

    /// Put the bones of a mesh somewhere: `bones` are the matrices from the
    /// unposed mesh to the posed one. The next frame shows it.
    pub fn pose_mesh(&mut self, handle: u32, bones: &[Mat4]) -> Result<()> {
        let mesh = self.meshes.get_mut(handle);
        let Some((skin, bounds)) =
            mesh.and_then(|mesh| Some((mesh.skin.as_mut()?, &mut mesh.bounds)))
        else {
            return Err(Error("the mesh has no bones".into()));
        };
        if bones.len() != skin.unposed.joints || bones.iter().any(|bone| !bone.is_finite()) {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        // Each vertex is between where its bones put it.
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (bone, around) in bones.iter().zip(&skin.unposed.boxes) {
            let Some((min, max)) = around else {
                continue;
            };
            let (centre, half) = ((*min + *max) * 0.5, (*max - *min) * 0.5);
            let centre = bone.transform_point3(centre);
            let half = bone.x_axis.truncate().abs() * half.x
                + bone.y_axis.truncate().abs() * half.y
                + bone.z_axis.truncate().abs() * half.z;
            low = low.min(centre - half);
            high = high.max(centre + half);
        }
        if let Some(around) = Bounds::from_positions([low.to_array(), high.to_array()]) {
            *bounds = around;
        }
        let bones: Vec<[f32; 16]> = bones.iter().map(Mat4::to_cols_array).collect();
        let bytes = bytemuck::cast_slice(&bones);
        self.gpu.queue.write_buffer(&skin.bones, 0, bytes);
        skin.pending = true;
        self.skinner.waiting = true;
        Ok(())
    }

    /// Work out the vertices of the meshes whose bones were moved.
    /// To be submitted before what draws them.
    pub(super) fn encode_skins(&mut self) -> Option<wgpu::CommandBuffer> {
        if !std::mem::take(&mut self.skinner.waiting) {
            return None;
        }
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Axiom bones"),
            });
        for (unposed, vertices) in self.skinner.fresh.drain(..) {
            encoder.copy_buffer_to_buffer(&unposed.whole, 0, &vertices, 0, vertices.size());
        }
        let pipeline = self.skinner.pipeline(&self.gpu.device);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Axiom bones"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        for mesh in self.meshes.entries.values_mut() {
            let Some(skin) = mesh.skin.as_mut().filter(|skin| skin.pending) else {
                continue;
            };
            skin.pending = false;
            pass.set_bind_group(0, &skin.group, &[]);
            pass.dispatch_workgroups(skin.unposed.vertices.div_ceil(64), 1, 1);
        }
        drop(pass);
        Some(encoder.finish())
    }
}
