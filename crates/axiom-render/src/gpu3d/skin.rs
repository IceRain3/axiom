//! Meshes with bones, deformed by the graphics card: the host gives the
//! matrices of the bones, and a compute pass before the frame writes the
//! vertices everything else draws.
//!
//! A crowd is many small meshes, and what costs then is not the work but
//! asking for it. So the bones of all meshes go to the card in one write,
//! copies of one mesh have their vertices side by side in one buffer
//! ([`Page`]), and one call works them all out.
use super::{Renderer3d, Uploader, Vertex};
use crate::visibility::Bounds;
use axiom_core::{Error, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec3A};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};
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
    /// Its shapes: for each how all of its vertices go and their normals
    /// change. None: it has none.
    pub shapes: Vec<Vec<([f32; 3], [f32; 3])>>,
    /// Another number for each such mesh: those of one number are the same,
    /// and the card has it once ([`Renderer3d::bind_known_skin`]).
    pub id: u64,
}

/// The unposed mesh on the card, for all that show it.
struct Unposed {
    bound: wgpu::Buffer,
    /// All of its vertices, as whatever draws them wants them.
    whole: wgpu::Buffer,
    /// See [`SkinBinding::shapes`].
    deltas: wgpu::Buffer,
    /// How far each shape takes a vertex at most.
    reach: Vec<f32>,
    joints: usize,
    vertices: u32,
    /// Bones something hangs on: which, and the middle and the half size of
    /// the box around that.
    boxes: Vec<(usize, Vec3A, Vec3A)>,
    pages: Mutex<Vec<Arc<Page>>>,
}

/// Vertices of several copies of one mesh, one after another.
struct Page {
    /// Another number for each there ever was.
    id: u64,
    vertices: wgpu::Buffer,
    free: Mutex<Vec<u32>>,
}

/// The place of one copy in its page, free again when it is gone.
struct Place {
    page: Arc<Page>,
    at: u32,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut free = self
            .page
            .free
            .lock()
            .unwrap_or_else(|held| held.into_inner());
        free.push(self.at);
    }
}

/// Bytes of a page at most, unless one mesh is larger.
const PAGE_BYTES: u64 = 32 << 20;
/// Matrices that wait for a frame at most (32 MB): poses nobody draws are
/// not gathered for ever.
const MOST_BONES: usize = 1 << 19;

/// Which copy is to be worked out, and where its bones begin.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Job {
    place: u32,
    bones: u32,
    mixes: u32,
    shapes: u32,
}

/// How much of a shape there is.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Mix {
    shape: u32,
    weight: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Delta {
    position: [f32; 4],
    normal: [f32; 4],
}

/// The offset of storage that every card takes, in jobs.
const JOBS_STEP: usize = 256 / std::mem::size_of::<Job>();
/// Copies in a page at most: what one call works out.
const JOBS_MOST: usize = 256;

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
    unposed: Arc<Unposed>,
    place: Place,
    /// Where its bones begin among those of the frame, when they were moved
    /// since the vertices were worked out.
    pending: Option<u32>,
    /// The shapes it has now.
    mixes: Vec<Mix>,
}

/// Matrices handed over for the next frame ([`Renderer3d::share_bones`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedBones {
    frame: u64,
    first: u32,
    count: u32,
}

#[derive(Default)]
pub(super) struct Skinner {
    pipeline: SkinPipeline,
    /// Some mesh waits for its vertices.
    waiting: bool,
    known: HashMap<u64, Weak<Unposed>>,
    /// Vertex buffers that begin as the unposed mesh, and where in them.
    fresh: Vec<(Arc<Unposed>, wgpu::Buffer, u64)>,
    /// The bones of all meshes for the next frame.
    bones: Vec<[f32; 16]>,
    /// How many frames took theirs.
    frame: u64,
    pages: u64,
    bones_buffer: Option<wgpu::Buffer>,
    jobs_buffer: Option<wgpu::Buffer>,
    mixes_buffer: Option<wgpu::Buffer>,
    /// By page; of the buffers as they are now.
    groups: HashMap<u64, wgpu::BindGroup>,
}

/// Bones a thread gave the card ([`Uploader::skin`]).
pub struct HeldSkin {
    id: u64,
    unposed: Arc<Unposed>,
}

impl Uploader {
    /// What [`Renderer3d::bind_skin`] gives the card.
    pub fn skin(
        &self,
        vertices: &[axiom_assets::Vertex],
        binding: &SkinBinding<'_>,
    ) -> Result<HeldSkin> {
        // The scene cannot do without.
        self.skins.get(&self.context.device);
        Ok(HeldSkin {
            id: binding.id,
            unposed: Arc::new(Unposed::new(&self.context.device, vertices, binding)?),
        })
    }
}

impl Unposed {
    fn new(
        device: &wgpu::Device,
        vertices: &[axiom_assets::Vertex],
        binding: &SkinBinding<'_>,
    ) -> Result<Self> {
        let count = vertices.len();
        let fits = |joint: u16, weight: f32| weight == 0.0 || usize::from(joint) < binding.joints;
        let mut influences = binding.influences.iter();
        if binding.influences.len() != count
            || binding.boxes.len() != binding.joints
            || binding.shapes.iter().any(|shape| shape.len() != count)
            || !influences.all(|(joints, weights)| {
                joints
                    .iter()
                    .zip(weights)
                    .all(|(j, w)| w.is_finite() && fits(*j, *w))
            })
        {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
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
        let wide = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
        let deltas = binding.shapes.iter().flatten();
        let mut deltas: Vec<Delta> = deltas
            .map(|(position, normal)| Delta {
                position: wide(*position),
                normal: wide(*normal),
            })
            .collect();
        let bytes = std::mem::size_of_val(deltas.as_slice()) as u64;
        let most = u64::from(device.limits().max_storage_buffer_binding_size);
        if bytes > most {
            return Err(Error(format!(
                "the {} shapes of the mesh take {} MiB on the graphics card of at most {}: use fewer of them or a simpler mesh",
                binding.shapes.len(),
                bytes >> 20,
                most >> 20
            )));
        }
        let far = |shape: &Vec<([f32; 3], [f32; 3])>| {
            let ways = shape.iter().map(|(by, _)| Vec3::from_array(*by).length());
            ways.fold(0.0, f32::max)
        };
        let reach = binding.shapes.iter().map(far).collect();
        // The card wants something to look at even when there are none.
        deltas.resize(deltas.len().max(1), Delta::zeroed());
        let deltas = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Axiom shapes"),
            contents: bytemuck::cast_slice(&deltas),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let own: Vec<Vertex> = vertices.iter().map(Vertex::from).collect();
        let whole = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Axiom unposed mesh"),
            contents: bytemuck::cast_slice(&own),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        Ok(Self {
            bound,
            whole,
            deltas,
            reach,
            joints: binding.joints,
            vertices: count as u32,
            boxes: binding
                .boxes
                .iter()
                .enumerate()
                .filter_map(|(bone, around)| {
                    let (min, max) = (*around)?;
                    let (middle, half) = ((min + max) * 0.5, (max - min) * 0.5);
                    Some((bone, middle.into(), half.into()))
                })
                .collect(),
            pages: Mutex::default(),
        })
    }
}

/// What works the vertices out: compiled once, by whoever needs it first.
#[derive(Clone, Default)]
pub(super) struct SkinPipeline(Arc<OnceLock<(wgpu::ComputePipeline, wgpu::BindGroupLayout)>>);

impl SkinPipeline {
    /// Compiled now, or waited for.
    pub fn get(&self, device: &wgpu::Device) -> &(wgpu::ComputePipeline, wgpu::BindGroupLayout) {
        self.0.get_or_init(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Axiom bones"),
                source: wgpu::ShaderSource::Wgsl(include_str!("../skin.wgsl").into()),
            });
            let entry = |binding, read_only| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only },
                    has_dynamic_offset: binding == 3,
                    min_binding_size: None,
                },
                count: None,
            };
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Axiom bones"),
                entries: &[
                    entry(0, true),
                    entry(1, true),
                    entry(2, false),
                    entry(3, true),
                    entry(4, true),
                    entry(5, true),
                ],
            });
            let layouts = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Axiom bones"),
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Axiom bones"),
                layout: Some(&layouts),
                module: &module,
                entry_point: Some("cs_skin"),
                compilation_options: Default::default(),
                cache: None,
            });
            (pipeline, layout)
        })
    }

    /// Compile it now.
    pub fn wait(&self, device: &wgpu::Device) {
        self.get(device);
    }

    /// Have a thread compile it, that no frame waits for it.
    pub fn begin(&self, device: &wgpu::Device) {
        if self.0.get().is_some() {
            return;
        }
        let (own, device) = (self.clone(), device.clone());
        let thread = std::thread::Builder::new().name("axiom-shaders".into());
        // Without a thread the first frame with bones compiles it.
        let _ = thread.spawn(move || {
            own.get(&device);
        });
    }
}

impl Skinner {
    pub fn pipeline(&self) -> SkinPipeline {
        self.pipeline.clone()
    }

    /// A place for one more copy of a mesh.
    fn place(&mut self, device: &wgpu::Device, unposed: &Unposed) -> Place {
        let mut pages = unposed
            .pages
            .lock()
            .unwrap_or_else(|held| held.into_inner());
        for page in pages.iter() {
            let mut free = page.free.lock().unwrap_or_else(|held| held.into_inner());
            if let Some(at) = free.pop() {
                let page = page.clone();
                return Place { page, at };
            }
        }
        // Twice as many as there are.
        let size = unposed.whole.size().max(1);
        let there: u64 = pages.iter().map(|page| page.vertices.size() / size).sum();
        let most = (PAGE_BYTES / size).clamp(1, JOBS_MOST as u64);
        let count = there.clamp(1, most);
        self.pages += 1;
        let page = Arc::new(Page {
            id: self.pages,
            vertices: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Axiom posed vertices"),
                size: size * count,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            free: Mutex::new((1..count as u32).rev().collect()),
        });
        pages.push(page.clone());
        Place { page, at: 0 }
    }
}

/// `buffer` with room for `bytes`; whether it is another one.
fn room(device: &wgpu::Device, buffer: &mut Option<wgpu::Buffer>, bytes: usize) -> bool {
    let bytes = bytes as u64;
    if buffer.as_ref().is_some_and(|buffer| buffer.size() >= bytes) {
        return false;
    }
    *buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Axiom bones of a frame"),
        size: bytes.next_power_of_two().max(4096),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }));
    true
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
        let unposed = Arc::new(Unposed::new(&self.gpu.device, vertices, binding)?);
        let known = &mut self.skinner.known;
        known.retain(|_, unposed| unposed.strong_count() > 0);
        known.insert(binding.id, Arc::downgrade(&unposed));
        self.hang(handle, unposed)
    }

    /// [`Self::bind_known_skin`] finds it as long as it is held.
    pub fn adopt_skin(&mut self, held: &HeldSkin) {
        let unposed = Arc::downgrade(&held.unposed);
        self.skinner.known.insert(held.id, unposed);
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
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        if mesh.vertex_count != unposed.vertices as usize {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        let place = self.skinner.place(&self.gpu.device, &unposed);
        mesh.vertices = place.page.vertices.clone();
        mesh.first_byte = u64::from(place.at) * unposed.whole.size();
        mesh.shows = None;
        let fresh = (unposed.clone(), mesh.vertices.clone(), mesh.first_byte);
        self.skinner.fresh.push(fresh);
        self.skinner.waiting = true;
        mesh.skin = Some(GpuSkin {
            unposed,
            place,
            pending: None,
            mixes: Vec::new(),
        });
        // Those that were dressed before the bones came show them too.
        self.meshes.follow(handle);
        Ok(())
    }

    /// Give a mesh with bones some of its shapes: which, and how much. It is
    /// shown with its next pose.
    pub fn mix_shapes(&mut self, handle: u32, mixes: &[(u32, f32)]) -> Result<()> {
        let mesh = self.meshes.get_mut(handle);
        let Some(skin) = mesh.and_then(|mesh| mesh.skin.as_mut()) else {
            return Err(Error("the mesh has no bones".into()));
        };
        let shapes = skin.unposed.reach.len();
        let fits = |(shape, weight): &(u32, f32)| (*shape as usize) < shapes && weight.is_finite();
        if !mixes.iter().all(fits) {
            return Err(Error("the shapes do not belong to the mesh".into()));
        }
        let mixes = mixes.iter().filter(|(_, weight)| *weight != 0.0);
        let mixes = mixes.map(|&(shape, weight)| Mix { shape, weight });
        skin.mixes = mixes.collect();
        Ok(())
    }

    /// Hand over bones that several meshes may take
    /// ([`Renderer3d::pose_with`]), like the parts of one character. They are
    /// there until the next frame is drawn.
    pub fn share_bones(&mut self, bones: &[Mat4]) -> Result<SharedBones> {
        if bones.iter().any(|bone| !bone.is_finite()) {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        if self.skinner.bones.len() + bones.len() > MOST_BONES && !self.skinner.bones.is_empty() {
            let skins = self.encode_skins();
            self.gpu.queue.submit(skins);
        }
        let first = self.skinner.bones.len() as u32;
        let bones_now = bones.iter().map(Mat4::to_cols_array);
        self.skinner.bones.extend(bones_now);
        Ok(SharedBones {
            frame: self.skinner.frame,
            first,
            count: bones.len() as u32,
        })
    }

    /// Put the bones of a mesh somewhere: `bones` are the matrices from the
    /// unposed mesh to the posed one. The next frame shows it.
    pub fn pose_mesh(&mut self, handle: u32, bones: &[Mat4]) -> Result<()> {
        let mesh = self.meshes.get(handle);
        let Some(skin) = mesh.and_then(|mesh| mesh.skin.as_ref()) else {
            return Err(Error("the mesh has no bones".into()));
        };
        if bones.len() != skin.unposed.joints {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        let shared = self.share_bones(bones)?;
        self.pose_with(handle, shared).map(|_| ())
    }

    /// [`Renderer3d::pose_mesh`] with bones that are on the card already;
    /// false when they are no more, as a frame was drawn since.
    pub fn pose_with(&mut self, handle: u32, shared: SharedBones) -> Result<bool> {
        let mesh = self.meshes.get_mut(handle);
        let Some((skin, bounds)) =
            mesh.and_then(|mesh| Some((mesh.skin.as_mut()?, &mut mesh.bounds)))
        else {
            return Err(Error("the mesh has no bones".into()));
        };
        if shared.count as usize != skin.unposed.joints {
            return Err(Error("the bones do not belong to the mesh".into()));
        }
        if shared.frame != self.skinner.frame {
            return Ok(false);
        }
        let first = shared.first as usize;
        let bones = &self.skinner.bones[first..first + shared.count as usize];
        // Each vertex is between where its bones put it.
        let (mut low, mut high) = (Vec3A::INFINITY, Vec3A::NEG_INFINITY);
        for &(bone, middle, half) in &skin.unposed.boxes {
            let bone = Mat4::from_cols_array(&bones[bone]);
            let middle = bone.transform_point3a(middle);
            let axis = |axis: glam::Vec4| Vec3A::from_vec4(axis).abs();
            let half = axis(bone.x_axis) * half.x
                + axis(bone.y_axis) * half.y
                + axis(bone.z_axis) * half.z;
            low = low.min(middle - half);
            high = high.max(middle + half);
        }
        // Shapes take the vertices farther than their bones do.
        let mixes = skin.mixes.iter();
        let far = mixes.map(|mix| skin.unposed.reach[mix.shape as usize] * mix.weight.abs());
        let far: f32 = far.sum();
        if far > 0.0 {
            let long = |bone: &[f32; 16]| {
                let bone = Mat4::from_cols_array(bone);
                let axis = |axis: glam::Vec4| axis.truncate().length();
                axis(bone.x_axis)
                    .max(axis(bone.y_axis))
                    .max(axis(bone.z_axis))
            };
            let far = Vec3A::splat(far * bones.iter().map(long).fold(0.0, f32::max));
            (low, high) = (low - far, high + far);
        }
        if let Some(around) = Bounds::from_positions([low.to_array(), high.to_array()]) {
            *bounds = around;
        }
        skin.pending = Some(shared.first);
        self.skinner.waiting = true;
        self.meshes.follow(handle);
        Ok(true)
    }

    /// Work out the vertices of the meshes whose bones were moved.
    /// To be submitted before what draws them.
    pub(super) fn encode_skins(&mut self) -> Option<wgpu::CommandBuffer> {
        self.skinner.frame += 1;
        if !std::mem::take(&mut self.skinner.waiting) {
            self.skinner.bones.clear();
            let mut known = self.skinner.known.values();
            if known.all(|unposed| unposed.strong_count() == 0) {
                self.skinner.groups.clear();
            }
            return None;
        }
        let device = &self.gpu.device;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Axiom bones"),
        });
        for (unposed, vertices, first) in self.skinner.fresh.drain(..) {
            let size = unposed.whole.size();
            encoder.copy_buffer_to_buffer(&unposed.whole, 0, &vertices, first, size);
        }
        // The copies of each page one after another.
        let mut wanted: Vec<(u64, u32, Job)> = Vec::new();
        let mut mixes: Vec<Mix> = Vec::new();
        for (handle, mesh) in &mut self.meshes.entries {
            let Some(skin) = &mut mesh.skin else {
                continue;
            };
            if let Some(bones) = skin.pending.take() {
                let place = skin.place.at;
                let job = Job {
                    place,
                    bones,
                    mixes: mixes.len() as u32,
                    shapes: skin.mixes.len() as u32,
                };
                mixes.extend_from_slice(&skin.mixes);
                wanted.push((skin.place.page.id, *handle, job));
            }
        }
        if wanted.is_empty() {
            self.skinner.bones.clear();
            return Some(encoder.finish());
        }
        wanted.sort_unstable_by_key(|(page, _, job)| (*page, job.place));
        let mut jobs: Vec<Job> = Vec::with_capacity(wanted.len());
        let mut calls: Vec<(u64, u32, usize, u32)> = Vec::new();
        for of_page in wanted.chunk_by(|a, b| a.0 == b.0) {
            jobs.resize(jobs.len().next_multiple_of(JOBS_STEP), Job::zeroed());
            let (page, handle, _) = of_page[0];
            calls.push((page, handle, jobs.len(), of_page.len() as u32));
            jobs.extend(of_page.iter().map(|(.., job)| *job));
        }
        // A call looks at as many as there may be.
        let last = calls.last().map_or(0, |call| call.2);
        jobs.resize(last + JOBS_MOST, Job::zeroed());
        mixes.resize(mixes.len().max(1), Mix::zeroed());
        let Skinner {
            pipeline,
            bones,
            bones_buffer,
            jobs_buffer,
            mixes_buffer,
            groups,
            ..
        } = &mut self.skinner;
        let (pipeline, layout) = pipeline.get(device);
        let others = room(
            device,
            bones_buffer,
            bones.len() * std::mem::size_of::<Mat4>(),
        ) | room(device, jobs_buffer, jobs.len() * std::mem::size_of::<Job>())
            | room(
                device,
                mixes_buffer,
                mixes.len() * std::mem::size_of::<Mix>(),
            );
        if others {
            groups.clear();
        } else if groups.len() > calls.len() {
            let drawn = |page: &u64| calls.binary_search_by_key(page, |call| call.0).is_ok();
            groups.retain(|page, _| drawn(page));
        }
        let bones_buffer = bones_buffer.as_ref().expect("made above");
        let jobs_buffer = jobs_buffer.as_ref().expect("made above");
        let mixes_buffer = mixes_buffer.as_ref().expect("made above");
        let queue = &self.gpu.queue;
        queue.write_buffer(mixes_buffer, 0, bytemuck::cast_slice(&mixes));
        queue.write_buffer(bones_buffer, 0, bytemuck::cast_slice(bones));
        queue.write_buffer(jobs_buffer, 0, bytemuck::cast_slice(&jobs));
        bones.clear();
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Axiom bones"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        let window = (JOBS_MOST * std::mem::size_of::<Job>()) as u64;
        for (page, handle, first, count) in calls {
            let mesh = self.meshes.entries.get(&handle);
            let skin = mesh
                .and_then(|mesh| mesh.skin.as_ref())
                .expect("found above");
            let group = groups.entry(page).or_insert_with(|| {
                let jobs = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: jobs_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(window),
                });
                let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Axiom bones"),
                    layout,
                    entries: &[
                        entry(0, skin.unposed.bound.as_entire_binding()),
                        entry(1, bones_buffer.as_entire_binding()),
                        entry(2, skin.place.page.vertices.as_entire_binding()),
                        entry(3, jobs),
                        entry(4, skin.unposed.deltas.as_entire_binding()),
                        entry(5, mixes_buffer.as_entire_binding()),
                    ],
                })
            });
            let first = (first * std::mem::size_of::<Job>()) as u32;
            pass.set_bind_group(0, &*group, &[first]);
            pass.dispatch_workgroups(skin.unposed.vertices.div_ceil(64), count, 1);
        }
        drop(pass);
        Some(encoder.finish())
    }
}
