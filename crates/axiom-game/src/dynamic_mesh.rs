//! Meshes made while the game runs (`ctx.create_mesh`): vertices, triangles
//! and parts with materials of their own. The game holds the numbers and
//! checks them; hosts draw them ([`crate::mesh_painter`]) and colliders are
//! built from them ([`crate::mesh_collider`]).
use crate::buffers::{Memory, Room};
use axiom_core::{Error, Result};
use glam::Vec3;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

pub const MAX_VERTICES: usize = 250_000;
pub const MAX_INDICES: usize = 750_000;
pub const MAX_PARTS: usize = 32;
/// Farthest a vertex may be from the mesh's own origin.
const MAX_REACH: f32 = 100_000.0;
/// Partial changes remembered for a host that is behind; with more it takes
/// the whole mesh.
const MAX_CHANGES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Multiplies the material's colour.
    pub color: [u8; 4],
}

/// A range of the indices drawn with one material.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeshPart {
    pub start: usize,
    pub count: usize,
    /// A material of the scene or a `.amat` file; empty: the object's own.
    pub material: String,
}

/// Colours of vertices: four numbers 0…1 or four bytes each.
#[derive(Clone, Copy, Debug)]
pub enum Colors<'a> {
    Floats(&'a [f32]),
    Bytes(&'a [u8]),
}

/// The numbers a mesh is made of, as whoever makes it has them.
#[derive(Clone, Debug, Default)]
pub struct MeshSource<'a> {
    /// Three numbers a vertex.
    pub vertices: &'a [f32],
    /// Three a vertex; without them they follow from the triangles.
    pub normals: Option<&'a [f32]>,
    /// Two a vertex.
    pub uvs: Option<&'a [f32]>,
    pub colors: Option<Colors<'a>>,
    /// Three a triangle, counter-clockwise seen from outside.
    pub indices: &'a [i32],
    /// Without parts all is one with the object's own material.
    pub parts: Vec<MeshPart>,
}

/// New numbers for some of the vertices.
#[derive(Clone, Copy, Debug, Default)]
pub struct VertexChange<'a> {
    pub vertices: Option<&'a [f32]>,
    pub normals: Option<&'a [f32]>,
    pub uvs: Option<&'a [f32]>,
    pub colors: Option<Colors<'a>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub parts: Vec<MeshPart>,
    /// The box around the vertices.
    pub min: Vec3,
    pub max: Vec3,
}

fn wrong<T>(text: String) -> Result<T> {
    Err(Error(text))
}

/// How many vertices a list of `each` numbers a vertex is for.
fn per_vertex(name: &str, count: usize, each: usize) -> Result<usize> {
    if !count.is_multiple_of(each) {
        return wrong(format!(
            "{name} has {each} numbers for each vertex: {count} numbers do not divide by {each}"
        ));
    }
    Ok(count / each)
}

fn as_many(name: &str, count: usize, each: usize, vertices: usize) -> Result<()> {
    if per_vertex(name, count, each)? != vertices {
        return wrong(format!(
            "{name} needs {} numbers for {vertices} vertices, not {count}",
            vertices * each
        ));
    }
    Ok(())
}

fn finite(name: &str, list: &[f32], each: usize) -> Result<()> {
    match list.iter().position(|value| !value.is_finite()) {
        Some(at) => wrong(format!(
            "{name}: a number of vertex {} is not a number",
            at / each
        )),
        None => Ok(()),
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Write the lists that are given over vertices; all checked before.
fn fill(vertices: &mut [MeshVertex], change: &VertexChange<'_>) {
    if let Some(list) = change.vertices {
        for (vertex, value) in vertices.iter_mut().zip(list.as_chunks::<3>().0) {
            vertex.position = *value;
        }
    }
    if let Some(list) = change.normals {
        for (vertex, value) in vertices.iter_mut().zip(list.as_chunks::<3>().0) {
            let normal = Vec3::from_array(*value);
            vertex.normal = normal.normalize_or(Vec3::Y).to_array();
        }
    }
    if let Some(list) = change.uvs {
        for (vertex, value) in vertices.iter_mut().zip(list.as_chunks::<2>().0) {
            vertex.uv = *value;
        }
    }
    match change.colors {
        Some(Colors::Floats(list)) => {
            for (vertex, value) in vertices.iter_mut().zip(list.as_chunks::<4>().0) {
                vertex.color = value.map(byte);
            }
        }
        Some(Colors::Bytes(list)) => {
            for (vertex, value) in vertices.iter_mut().zip(list.as_chunks::<4>().0) {
                vertex.color = *value;
            }
        }
        None => {}
    }
}

impl VertexChange<'_> {
    /// Check the lists against each other; gives how many vertices they
    /// are for.
    fn check(&self) -> Result<usize> {
        let colors = self.colors.map(|colors| match colors {
            Colors::Floats(list) => list.len(),
            Colors::Bytes(list) => list.len(),
        });
        let lists = [
            ("vertices", self.vertices.map(<[f32]>::len), 3),
            ("normals", self.normals.map(<[f32]>::len), 3),
            ("uvs", self.uvs.map(<[f32]>::len), 2),
            ("colors", colors, 4),
        ];
        let mut vertices = None;
        for (name, count, each) in lists {
            let Some(count) = count else { continue };
            match vertices {
                Some(vertices) => as_many(name, count, each, vertices)?,
                None => vertices = Some(per_vertex(name, count, each)?),
            }
        }
        let Some(vertices) = vertices else {
            return wrong("give vertices, normals, uvs or colors to change".into());
        };
        for (name, list, each) in [
            ("vertices", self.vertices, 3),
            ("normals", self.normals, 3),
            ("uvs", self.uvs, 2),
        ] {
            finite(name, list.unwrap_or_default(), each)?;
        }
        if let Some(Colors::Floats(list)) = self.colors {
            finite("colors", list, 4)?;
        }
        if let Some(at) = self
            .vertices
            .and_then(|list| list.iter().position(|value| value.abs() > MAX_REACH))
        {
            return wrong(format!(
                "vertex {} is farther than {MAX_REACH} from the object",
                at / 3
            ));
        }
        Ok(vertices)
    }
}

impl MeshData {
    pub fn new(source: &MeshSource<'_>) -> Result<Self> {
        let given = VertexChange {
            vertices: Some(source.vertices),
            normals: source.normals,
            uvs: source.uvs,
            colors: source.colors,
        };
        let count = given.check()?;
        if count > MAX_VERTICES {
            return wrong(format!(
                "a mesh has at most {MAX_VERTICES} vertices, not {count}: split it"
            ));
        }
        let plain = MeshVertex {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
            color: [255; 4],
        };
        let mut data = Self {
            vertices: vec![plain; count],
            ..Default::default()
        };
        fill(&mut data.vertices, &given);
        data.set_indices(source.indices)?;
        data.set_parts(source.parts.clone())?;
        if source.normals.is_none() {
            data.smooth();
        }
        data.measure();
        Ok(data)
    }

    fn set_indices(&mut self, indices: &[i32]) -> Result<()> {
        if !indices.len().is_multiple_of(3) {
            return wrong(format!(
                "indices come in threes, one for each corner of a triangle: {} do not divide by 3",
                indices.len()
            ));
        }
        if indices.len() > MAX_INDICES {
            return wrong(format!(
                "a mesh has at most {MAX_INDICES} indices, not {}: split it",
                indices.len()
            ));
        }
        self.check_indices(indices)?;
        self.indices.clear();
        self.indices
            .extend(indices.iter().map(|index| *index as u32));
        Ok(())
    }

    fn check_indices(&self, indices: &[i32]) -> Result<()> {
        let count = self.vertices.len();
        let outside = |index: &i32| usize::try_from(*index).map_or(true, |index| index >= count);
        match indices.iter().position(outside) {
            Some(at) => wrong(format!(
                "index {at} is {}, but the mesh has vertices 0 to {}",
                indices[at],
                count as i64 - 1
            )),
            None => Ok(()),
        }
    }

    fn set_parts(&mut self, parts: Vec<MeshPart>) -> Result<()> {
        if parts.len() > MAX_PARTS {
            return wrong(format!(
                "a mesh has at most {MAX_PARTS} parts, not {}",
                parts.len()
            ));
        }
        for (at, part) in parts.iter().enumerate() {
            let inside = part
                .start
                .checked_add(part.count)
                .is_some_and(|end| end <= self.indices.len());
            if !inside || !part.start.is_multiple_of(3) || !part.count.is_multiple_of(3) {
                return wrong(format!(
                    "part {at} (start {}, count {}) must be whole triangles inside {} indices",
                    part.start,
                    part.count,
                    self.indices.len()
                ));
            }
            if part.material.len() > 256 {
                return wrong(format!("part {at}: the material's name is too long"));
            }
        }
        self.parts = if parts.is_empty() {
            vec![MeshPart {
                count: self.indices.len(),
                ..Default::default()
            }]
        } else {
            parts
        };
        Ok(())
    }

    /// Normals from the triangles: smooth where they share vertices.
    fn smooth(&mut self) {
        let mut normals = vec![Vec3::ZERO; self.vertices.len()];
        for corners in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = corners.map(|index| index as usize);
            let at = |index: usize| Vec3::from_array(self.vertices[index].position);
            // As long as the triangle is large: big ones count for more.
            let normal = (at(b) - at(a)).cross(at(c) - at(a));
            for index in [a, b, c] {
                normals[index] += normal;
            }
        }
        for (vertex, normal) in self.vertices.iter_mut().zip(normals) {
            vertex.normal = normal.normalize_or(Vec3::Y).to_array();
        }
    }

    fn measure(&mut self) {
        let mut around = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for vertex in &self.vertices {
            let at = Vec3::from_array(vertex.position);
            around = (around.0.min(at), around.1.max(at));
        }
        (self.min, self.max) = if self.vertices.is_empty() {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            around
        };
    }

    /// The box around the triangles of a part.
    pub fn part_box(&self, part: &MeshPart) -> [Vec3; 2] {
        if self.parts.len() < 2 {
            return [self.min, self.max];
        }
        let corners = &self.indices[part.start..part.start + part.count];
        let at = |index: &u32| Vec3::from_array(self.vertices[*index as usize].position);
        let mut corners = corners.iter().map(at);
        let Some(first) = corners.next() else {
            return [Vec3::ZERO; 2];
        };
        let grow = |[min, max]: [Vec3; 2], point: Vec3| [min.min(point), max.max(point)];
        corners.fold([first; 2], grow)
    }

    pub fn bytes(&self) -> usize {
        self.vertices.len() * std::mem::size_of::<MeshVertex>() + self.indices.len() * 4
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// A change a host may copy instead of the whole mesh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Vertices(Range<usize>),
    Indices(Range<usize>),
}

#[derive(Debug)]
struct State {
    /// None: freed.
    data: Option<Arc<MeshData>>,
    room: Room,
    /// Goes up with every change.
    stamp: u64,
    /// The last change that is not in `changes`.
    whole: u64,
    changes: Vec<(u64, Change)>,
}

#[derive(Debug)]
struct Inner {
    id: u64,
    state: Mutex<State>,
}

/// A mesh of the running game. Copies are of the same mesh; it goes when
/// nothing holds it, or at once with [`MeshRef::free`].
#[derive(Clone, Debug)]
pub struct MeshRef(Arc<Inner>);

/// Tells that a mesh is gone without keeping it.
#[derive(Clone, Debug)]
pub struct MeshWatch(Weak<Inner>);

impl MeshWatch {
    pub fn gone(&self) -> bool {
        self.0
            .upgrade()
            .is_none_or(|mesh| MeshRef(mesh).data().is_none())
    }
}

/// What a host that has the mesh as of some stamp needs.
pub struct Update {
    pub data: Arc<MeshData>,
    pub stamp: u64,
    /// None: everything.
    pub changes: Option<Vec<Change>>,
}

fn freed<T>() -> Result<T> {
    wrong("the mesh was freed".into())
}

impl MeshRef {
    pub fn new(memory: &Memory, data: MeshData) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let room = memory.take(data.bytes())?;
        Ok(Self(Arc::new(Inner {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            state: Mutex::new(State {
                data: Some(Arc::new(data)),
                room,
                stamp: 1,
                whole: 1,
                changes: Vec::new(),
            }),
        })))
    }

    /// [`Self::new`]; without room for it an empty mesh, and the game is
    /// told. What a mesh is short of must not end the script.
    pub(crate) fn new_or_empty(memory: &Memory, data: MeshData) -> Result<Self> {
        let what = format!("a mesh of {} vertices", data.vertices.len());
        match memory.without(&what, Self::new(memory, data))? {
            Some(mesh) => Ok(mesh),
            None => Self::new(memory, MeshData::default()),
        }
    }

    /// [`Self::set`]; without room for it the mesh stays as it was and the
    /// game is told. Whether it changed.
    pub(crate) fn set_or_keep(&self, data: MeshData) -> Result<bool> {
        let memory = self.state().room.memory().clone();
        let what = format!("a change to a mesh of {} vertices", data.vertices.len());
        Ok(memory.without(&what, self.set(data))?.is_some())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn watch(&self) -> MeshWatch {
        MeshWatch(Arc::downgrade(&self.0))
    }

    /// Its numbers, None after [`MeshRef::free`].
    pub fn data(&self) -> Option<Arc<MeshData>> {
        self.state().data.clone()
    }

    pub fn stamp(&self) -> u64 {
        self.state().stamp
    }

    /// Replace everything; on an error the mesh stays as it was.
    pub fn set(&self, data: MeshData) -> Result<()> {
        let mut state = self.state();
        if state.data.is_none() {
            return freed();
        }
        state.room.resize(data.bytes())?;
        state.data = Some(Arc::new(data));
        state.stamp += 1;
        state.whole = state.stamp;
        state.changes.clear();
        Ok(())
    }

    /// Give vertices from `first` on other numbers; their count and the
    /// triangles stay.
    pub fn update(&self, first: usize, change: &VertexChange<'_>) -> Result<()> {
        let count = change.check()?;
        let mut state = self.state();
        let Some(data) = &mut state.data else {
            return freed();
        };
        let total = data.vertices.len();
        let Some(end) = first.checked_add(count).filter(|end| *end <= total) else {
            return wrong(format!(
                "{count} vertices from {first} are not inside a mesh of {total}: use set to change their number"
            ));
        };
        let data = Arc::make_mut(data);
        fill(&mut data.vertices[first..end], change);
        if change.vertices.is_some() {
            data.measure();
        }
        state.note(Change::Vertices(first..end));
        Ok(())
    }

    /// Other triangles in place of as many indices from `first` on.
    pub fn update_indices(&self, first: usize, indices: &[i32]) -> Result<()> {
        let mut state = self.state();
        let Some(data) = &mut state.data else {
            return freed();
        };
        let total = data.indices.len();
        let Some(end) = first.checked_add(indices.len()).filter(|end| *end <= total) else {
            return wrong(format!(
                "{} indices from {first} are not inside a mesh of {total}: use set to change their number",
                indices.len()
            ));
        };
        data.check_indices(indices)?;
        let data = Arc::make_mut(data);
        for (into, index) in data.indices[first..end].iter_mut().zip(indices) {
            *into = *index as u32;
        }
        state.note(Change::Indices(first..end));
        Ok(())
    }

    /// Give its memory back now, whoever still holds it.
    pub fn free(&self) {
        let mut state = self.state();
        state.data = None;
        state.stamp += 1;
        state.changes.clear();
        // Making room smaller cannot fail.
        let _ = state.room.resize(0);
    }

    /// What changed since a host's `stamp`; None when nothing did or the
    /// mesh is freed.
    pub fn since(&self, stamp: Option<u64>) -> Option<Update> {
        let state = self.state();
        let data = state.data.clone()?;
        let changes = match stamp {
            Some(stamp) if stamp == state.stamp => return None,
            Some(stamp) if stamp >= state.whole => Some(
                state
                    .changes
                    .iter()
                    .filter(|(at, _)| *at > stamp)
                    .map(|(_, change)| change.clone())
                    .collect(),
            ),
            _ => None,
        };
        Some(Update {
            data,
            stamp: state.stamp,
            changes,
        })
    }
}

impl State {
    fn note(&mut self, change: Change) {
        self.stamp += 1;
        if self.changes.len() == MAX_CHANGES {
            self.changes.clear();
            self.whole = self.stamp;
        } else {
            self.changes.push((self.stamp, change));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: [f32; 12] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0];
    const TWO: [i32; 6] = [0, 1, 2, 0, 2, 3];

    fn square() -> MeshSource<'static> {
        MeshSource {
            vertices: &SQUARE,
            indices: &TWO,
            ..Default::default()
        }
    }

    #[test]
    fn a_mesh_is_made_changed_in_part_and_freed() {
        let memory = Memory::default();
        let mesh = MeshRef::new(&memory, MeshData::new(&square()).unwrap()).unwrap();
        let data = mesh.data().unwrap();
        assert_eq!(data.vertices[2].normal, [0.0, 0.0, 1.0]);
        assert_eq!((data.min, data.max), (Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0)));
        assert_eq!(data.parts[0].count, 6);
        let first = mesh.since(None).unwrap();
        assert!(first.changes.is_none());
        assert!(mesh.since(Some(first.stamp)).is_none());
        let change = VertexChange {
            vertices: Some(&[5.0, 0.0, 0.0]),
            colors: Some(Colors::Floats(&[1.0, 0.5, 0.0, 1.0])),
            ..Default::default()
        };
        mesh.update(1, &change).unwrap();
        mesh.update_indices(3, &[2, 1, 0]).unwrap();
        let next = mesh.since(Some(first.stamp)).unwrap();
        assert_eq!(
            next.changes.unwrap(),
            [Change::Vertices(1..2), Change::Indices(3..6)]
        );
        assert_eq!(next.data.max.x, 5.0);
        assert_eq!(next.data.vertices[1].color, [255, 128, 0, 255]);
        assert_eq!(next.data.indices[3..], [2, 1, 0]);
        // What a host took earlier is not touched.
        assert_eq!(data.max.x, 1.0);
        let watch = mesh.watch();
        assert!(!watch.gone() && memory.used() > 0);
        mesh.free();
        assert!(watch.gone() && mesh.data().is_none());
        assert_eq!(memory.used(), 0);
        assert!(mesh.update(0, &change).unwrap_err().0.contains("freed"));
    }

    #[test]
    fn a_host_far_behind_takes_the_whole_mesh() {
        let memory = Memory::default();
        let mesh = MeshRef::new(&memory, MeshData::new(&square()).unwrap()).unwrap();
        let stamp = mesh.stamp();
        for _ in 0..=MAX_CHANGES {
            mesh.update_indices(0, &[0, 1, 2]).unwrap();
        }
        assert!(mesh.since(Some(stamp)).unwrap().changes.is_none());
        let stamp = mesh.stamp();
        mesh.set(MeshData::new(&square()).unwrap()).unwrap();
        assert!(mesh.since(Some(stamp)).unwrap().changes.is_none());
    }

    #[test]
    fn a_thousand_new_meshes_take_no_more_memory() {
        let memory = Memory::default();
        let make = || MeshRef::new(&memory, MeshData::new(&square()).unwrap()).unwrap();
        let mut mesh = make();
        let one = memory.used();
        for _ in 0..1000 {
            mesh = make();
            mesh.set(MeshData::new(&square()).unwrap()).unwrap();
        }
        assert_eq!(memory.used(), one);
        drop(mesh);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn wrong_numbers_are_told_and_change_nothing() {
        let told = |source: MeshSource<'_>| MeshData::new(&source).unwrap_err().0;
        let base = square();
        let cases = [
            (
                MeshSource {
                    vertices: &SQUARE[..10],
                    ..base.clone()
                },
                "10 numbers do not divide by 3",
            ),
            (
                MeshSource {
                    indices: &[0, 1, 4],
                    ..base.clone()
                },
                "index 2 is 4, but the mesh has vertices 0 to 3",
            ),
            (
                MeshSource {
                    indices: &[0, -1, 2],
                    ..base.clone()
                },
                "index 1 is -1",
            ),
            (
                MeshSource {
                    indices: &[0, 1],
                    ..base.clone()
                },
                "come in threes",
            ),
            (
                MeshSource {
                    normals: Some(&[0.0; 9]),
                    ..base.clone()
                },
                "normals needs 12 numbers for 4 vertices, not 9",
            ),
            (
                MeshSource {
                    uvs: Some(&[0.0, f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
                    ..base.clone()
                },
                "uvs: a number of vertex 0 is not a number",
            ),
            (
                MeshSource {
                    vertices: &[1e9; 12],
                    ..base.clone()
                },
                "farther than",
            ),
            (
                MeshSource {
                    parts: vec![MeshPart {
                        start: 3,
                        count: 6,
                        material: String::new(),
                    }],
                    ..base.clone()
                },
                "part 0 (start 3, count 6)",
            ),
        ];
        for (source, part) in cases {
            let error = told(source);
            assert!(error.contains(part), "{error}");
        }
        let memory = Memory::default();
        let mesh = MeshRef::new(&memory, MeshData::new(&base).unwrap()).unwrap();
        let (before, stamp) = (mesh.data().unwrap(), mesh.stamp());
        let long = VertexChange {
            uvs: Some(&[0.0; 6]),
            ..Default::default()
        };
        assert!(mesh.update(2, &long).unwrap_err().0.contains("use set"));
        assert!(mesh.update(usize::MAX, &long).is_err());
        assert!(mesh.update(0, &VertexChange::default()).is_err());
        assert!(mesh.update_indices(4, &[0, 1, 2]).is_err());
        assert!(mesh.update_indices(0, &[0, 1, 9]).is_err());
        assert_eq!((mesh.data().unwrap(), mesh.stamp()), (before, stamp));
        // Nothing at all is a mesh too: everything was dug away.
        let nothing = MeshData::new(&MeshSource::default()).unwrap();
        mesh.set(nothing).unwrap();
        assert!(mesh.data().unwrap().is_empty());
    }
}
