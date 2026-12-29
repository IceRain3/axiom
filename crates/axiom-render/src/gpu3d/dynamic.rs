//! Meshes that change while the program runs. The numbers of a mesh are in
//! one pair of buffers (a geometry) with room to grow; parts of it are
//! drawn as meshes of their own, each with the material of an uploaded one.
//! Thousands of them thus share the textures of a few materials.
use super::{Bounds, Error, GpuMesh, Renderer3d, Result, Vertex};
use glam::Vec3;
use std::collections::BTreeMap;
use std::ops::Range;

/// Most geometries and most parts at once.
const MAX_GEOMETRIES: usize = 16_384;
const MAX_PARTS: usize = 65_536;

struct Geometry {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    vertex_count: usize,
    index_count: usize,
    bounds: Bounds,
}

#[derive(Default)]
pub(super) struct Geometries {
    entries: BTreeMap<u32, Geometry>,
    last: u32,
}

fn buffer(device: &wgpu::Device, bytes: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Axiom runtime mesh"),
        size: bytes.max(64) as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Another buffer when the content does not fit, or is far too small for
/// the one there is; a little larger, as a mesh that grew grows on.
fn fit(
    device: &wgpu::Device,
    old: &mut wgpu::Buffer,
    bytes: usize,
    usage: wgpu::BufferUsages,
) -> bool {
    let room = old.size() as usize;
    let fits = bytes <= room && room <= (bytes * 4).max(64 * 1024);
    if !fits {
        *old = buffer(device, (bytes + bytes / 4).next_multiple_of(4), usage);
    }
    !fits
}

fn check(vertices: &[Vertex], indices: &[u32]) -> Result<Bounds> {
    if vertices.len() > axiom_assets::MAX_VERTICES
        || indices.len() > axiom_assets::MAX_INDICES
        || indices.iter().any(|&i| i as usize >= vertices.len())
    {
        return Err(Error("invalid runtime mesh".into()));
    }
    if vertices.is_empty() {
        return Ok(Bounds::CUBE);
    }
    Bounds::from_positions(vertices.iter().map(|vertex| vertex.position))
        .ok_or_else(|| Error("invalid runtime mesh bounds".into()))
}

fn unknown() -> Error {
    Error("unknown runtime mesh".into())
}

impl Renderer3d {
    pub fn create_geometry(&mut self, vertices: &[Vertex], indices: &[u32]) -> Result<u32> {
        if self.geometries.entries.len() >= MAX_GEOMETRIES {
            return Err(Error("too many runtime meshes".into()));
        }
        let bounds = check(vertices, indices)?;
        let device = &self.gpu.device;
        let geometry = Geometry {
            vertices: buffer(
                device,
                std::mem::size_of_val(vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                device,
                std::mem::size_of_val(indices),
                wgpu::BufferUsages::INDEX,
            ),
            vertex_count: vertices.len(),
            index_count: indices.len(),
            bounds,
        };
        let queue = &self.gpu.queue;
        queue.write_buffer(&geometry.vertices, 0, bytemuck::cast_slice(vertices));
        queue.write_buffer(&geometry.indices, 0, bytemuck::cast_slice(indices));
        self.geometries.last += 1;
        let id = self.geometries.last;
        self.geometries.entries.insert(id, geometry);
        Ok(id)
    }

    /// Other vertices and triangles, any number of them. Its parts have to
    /// be set again ([`Renderer3d::set_mesh_part`]).
    pub fn replace_geometry(
        &mut self,
        id: u32,
        vertices: &[Vertex],
        indices: &[u32],
    ) -> Result<()> {
        let bounds = check(vertices, indices)?;
        let geometry = self.geometries.entries.get_mut(&id).ok_or_else(unknown)?;
        let device = &self.gpu.device;
        let bytes = std::mem::size_of_val(vertices);
        fit(
            device,
            &mut geometry.vertices,
            bytes,
            wgpu::BufferUsages::VERTEX,
        );
        let bytes = std::mem::size_of_val(indices);
        fit(
            device,
            &mut geometry.indices,
            bytes,
            wgpu::BufferUsages::INDEX,
        );
        let queue = &self.gpu.queue;
        queue.write_buffer(&geometry.vertices, 0, bytemuck::cast_slice(vertices));
        queue.write_buffer(&geometry.indices, 0, bytemuck::cast_slice(indices));
        geometry.vertex_count = vertices.len();
        geometry.index_count = indices.len();
        geometry.bounds = bounds;
        Ok(())
    }

    /// Write some vertices over others; `min` and `max` are the box around
    /// all of them afterwards.
    pub fn update_geometry_vertices(
        &mut self,
        id: u32,
        first: usize,
        vertices: &[Vertex],
        [min, max]: [glam::Vec3; 2],
    ) -> Result<()> {
        let geometry = self.geometries.entries.get_mut(&id).ok_or_else(unknown)?;
        let end = first.checked_add(vertices.len());
        if end.is_none_or(|end| end > geometry.vertex_count)
            || !(min.is_finite() && max.is_finite())
        {
            return Err(Error("invalid runtime mesh change".into()));
        }
        geometry.bounds = Bounds {
            center: min * 0.5 + max * 0.5,
            half_extent: max * 0.5 - min * 0.5,
        };
        self.gpu.queue.write_buffer(
            &geometry.vertices,
            (first * std::mem::size_of::<Vertex>()) as u64,
            bytemuck::cast_slice(vertices),
        );
        Ok(())
    }

    /// Write some indices over others.
    pub fn update_geometry_indices(
        &mut self,
        id: u32,
        first: usize,
        indices: &[u32],
    ) -> Result<()> {
        let geometry = self.geometries.entries.get(&id).ok_or_else(unknown)?;
        let end = first.checked_add(indices.len());
        if end.is_none_or(|end| end > geometry.index_count)
            || indices.iter().any(|&i| i as usize >= geometry.vertex_count)
        {
            return Err(Error("invalid runtime mesh change".into()));
        }
        self.gpu.queue.write_buffer(
            &geometry.indices,
            (first * 4) as u64,
            bytemuck::cast_slice(indices),
        );
        Ok(())
    }

    /// Forget a geometry; its parts must have gone before.
    pub fn remove_geometry(&mut self, id: u32) -> Result<()> {
        self.geometries.entries.remove(&id).ok_or_else(unknown)?;
        Ok(())
    }

    /// A mesh to draw: a range of a geometry's indices with the material
    /// (and shader) of the uploaded mesh `like`.
    pub fn create_mesh_part(
        &mut self,
        geometry: u32,
        range: Range<usize>,
        around: [Vec3; 2],
        like: u32,
    ) -> Result<u32> {
        if self.meshes.parts >= MAX_PARTS {
            return Err(Error("too many parts of runtime meshes".into()));
        }
        let source = self
            .meshes
            .get(like)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        let from = self.geometries.entries.get(&geometry).ok_or_else(unknown)?;
        let mut part = GpuMesh {
            base: source.base.clone(),
            maps: source.maps.clone(),
            map_flags: source.map_flags,
            vertices: from.vertices.clone(),
            first_byte: 0,
            indices: from.indices.clone(),
            material_group: source.material_group.clone(),
            material_buffer: source.material_buffer.clone(),
            settings: source.settings,
            has_normal: source.has_normal,
            first_index: 0,
            index_count: 0,
            vertex_count: 0,
            like: Some(source.like.unwrap_or(like)),
            skin: None,
            payload_bytes: 0,
            bounds: from.bounds,
        };
        place(&mut part, from, range, around)?;
        let id = self.meshes.insert_with(|| Ok(part))?;
        self.meshes.parts += 1;
        Ok(id)
    }

    /// An uploaded mesh with the material of another: they share the
    /// vertices, also those written later. Goes with
    /// [`Renderer3d::remove_mesh_part`].
    pub fn create_dressed_mesh(&mut self, mesh: u32, like: u32) -> Result<u32> {
        if self.meshes.parts >= MAX_PARTS {
            return Err(Error("too many parts of runtime meshes".into()));
        }
        let unknown = || Error("unknown GPU mesh handle".into());
        let from = self.meshes.get(mesh).ok_or_else(unknown)?;
        let source = self.meshes.get(like).ok_or_else(unknown)?;
        let dressed = GpuMesh {
            base: source.base.clone(),
            maps: source.maps.clone(),
            map_flags: source.map_flags,
            vertices: from.vertices.clone(),
            first_byte: from.first_byte,
            indices: from.indices.clone(),
            material_group: source.material_group.clone(),
            material_buffer: source.material_buffer.clone(),
            settings: source.settings,
            has_normal: source.has_normal,
            first_index: from.first_index,
            index_count: from.index_count,
            vertex_count: from.vertex_count,
            like: Some(source.like.unwrap_or(like)),
            skin: None,
            payload_bytes: 0,
            bounds: from.bounds,
        };
        let id = self.meshes.insert_with(|| Ok(dressed))?;
        self.meshes.parts += 1;
        Ok(id)
    }

    /// A dressed mesh is as large as the mesh it shows is now.
    pub fn follow_mesh(&mut self, dressed: u32, mesh: u32) {
        let bounds = self.meshes.get(mesh).map(|mesh| mesh.bounds);
        if let (Some(dressed), Some(bounds)) = (self.meshes.get_mut(dressed), bounds) {
            dressed.bounds = bounds;
        }
    }

    /// Point a part at a geometry as it is now.
    pub fn set_mesh_part(
        &mut self,
        part: u32,
        geometry: u32,
        range: Range<usize>,
        around: [Vec3; 2],
    ) -> Result<()> {
        let from = self.geometries.entries.get(&geometry).ok_or_else(unknown)?;
        let mesh = self
            .meshes
            .get_mut(part)
            .filter(|mesh| mesh.like.is_some())
            .ok_or_else(|| Error("unknown part of a runtime mesh".into()))?;
        place(mesh, from, range, around)
    }

    pub fn remove_mesh_part(&mut self, part: u32) -> Result<()> {
        if self.meshes.get(part).is_none_or(|mesh| mesh.like.is_none()) {
            return Err(Error("unknown part of a runtime mesh".into()));
        }
        self.meshes.remove(part)?;
        self.meshes.parts -= 1;
        Ok(())
    }

    /// Let go of a mesh, whether it shares what it has or not.
    pub fn remove_copy(&mut self, handle: u32) -> Result<()> {
        let shares = self
            .meshes
            .get(handle)
            .is_some_and(|mesh| mesh.like.is_some());
        if shares {
            self.remove_mesh_part(handle)
        } else {
            self.unload_asset(handle)
        }
    }

    /// Runtime meshes, their parts and the bytes of their buffers.
    pub fn geometry_usage(&self) -> (usize, usize, u64) {
        let entries = &self.geometries.entries;
        let bytes = entries
            .values()
            .map(|geometry| geometry.vertices.size() + geometry.indices.size())
            .sum();
        (entries.len(), self.meshes.parts, bytes)
    }
}

/// `around` is the box of the triangles of the part: each part is culled, and
/// sorted when it is transparent, by its own.
fn place(
    part: &mut GpuMesh,
    from: &Geometry,
    range: Range<usize>,
    [min, max]: [Vec3; 2],
) -> Result<()> {
    if range.start > range.end || range.end > from.index_count {
        return Err(Error("a part is outside its runtime mesh".into()));
    }
    part.vertices = from.vertices.clone();
    part.first_byte = 0;
    part.indices = from.indices.clone();
    part.first_index = range.start as u32;
    part.index_count = range.len() as u32;
    part.vertex_count = from.vertex_count;
    part.bounds = Bounds {
        center: (min + max) * 0.5,
        half_extent: (max - min) * 0.5,
    };
    Ok(())
}
