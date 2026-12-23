//! Capsules and triangle meshes (static Mesh and Terrain colliders) and the
//! narrowphase for every pair that involves one of them.
//!
//! Spheres are capsules with a zero-length segment here, so sphere/capsule,
//! capsule/capsule, capsule/box and round/triangle pairs share one path.
//! Triangle meshes are static, stored relative to their body's position
//! and indexed by a uniform XZ grid.
use crate::{Body3d, ColliderShape};
use axiom_core::{Error, Result};
use axiom_runtime::Components;
use glam::{Quat, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Component holding the triangles of a Mesh or Terrain collider. The body
/// refers to it through `Body3d::mesh` (the entity holding this component).
pub const MESH_COMPONENT: &str = "collider_mesh";
pub const MAX_TRIANGLES: usize = 262_144;
const MAX_GRID: usize = 128;

/// One contact: the normal points from the first body toward the second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub normal: Vec3,
    pub depth: f32,
    pub point: Vec3,
}

/// Static triangles relative to their body's position, with a grid over X
/// and Z for finding the triangles near a shape.
#[derive(Debug, Clone, PartialEq)]
pub struct TriMesh {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Heightfields keep their winding: contacts push out along the face.
    one_sided: bool,
    min: Vec3,
    max: Vec3,
    cell: [f32; 2],
    dims: [usize; 2],
    starts: Vec<u32>,
    items: Vec<u32>,
}

impl TriMesh {
    /// The corners of every triangle, around the middle of the mesh.
    pub fn corners(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let triangles = self.triangles.iter();
        triangles.map(|corners| corners.map(|at| self.vertices[at as usize]))
    }

    /// Build a mesh; degenerate triangles are dropped. `one_sided` meshes
    /// (terrains) always push shapes out along their faces' winding normal.
    pub fn new(vertices: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>, one_sided: bool) -> Result<Self> {
        if triangles.len() > MAX_TRIANGLES || vertices.len() > MAX_TRIANGLES * 3 {
            return Err(Error(format!(
                "a mesh collider has at most {MAX_TRIANGLES} triangles"
            )));
        }
        let vertices: Vec<Vec3> = vertices.into_iter().map(Vec3::from_array).collect();
        if vertices
            .iter()
            .any(|v| !v.is_finite() || v.abs().max_element() > 1e5)
        {
            return Err(Error("mesh collider vertices must be finite".into()));
        }
        let mut kept = Vec::with_capacity(triangles.len());
        for triangle in triangles {
            if triangle.iter().any(|&i| i as usize >= vertices.len()) {
                return Err(Error("mesh collider index out of range".into()));
            }
            let [a, b, c] = triangle.map(|i| vertices[i as usize]);
            if (b - a).cross(c - a).length_squared() > 1e-14 {
                kept.push(triangle);
            }
        }
        if kept.is_empty() {
            return Err(Error("mesh collider has no triangles".into()));
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for triangle in &kept {
            for &i in triangle {
                min = min.min(vertices[i as usize]);
                max = max.max(vertices[i as usize]);
            }
        }
        let size = (max - min).max(Vec3::splat(1e-3));
        let side = ((kept.len() as f32).sqrt().ceil() as usize).clamp(1, MAX_GRID);
        let aspect = size.x / size.z;
        let dims = [
            ((side as f32 * aspect.sqrt()).round() as usize).clamp(1, MAX_GRID),
            ((side as f32 / aspect.sqrt()).round() as usize).clamp(1, MAX_GRID),
        ];
        let cell = [size.x / dims[0] as f32, size.z / dims[1] as f32];
        let mut mesh = Self {
            vertices,
            triangles: kept,
            one_sided,
            min,
            max,
            cell,
            dims,
            starts: Vec::new(),
            items: Vec::new(),
        };
        // Counting sort of triangles into the cells their boxes overlap.
        let mut counts = vec![0u32; dims[0] * dims[1] + 1];
        let ranges: Vec<_> = (0..mesh.triangles.len())
            .map(|index| {
                let (lo, hi) = mesh.triangle_bounds(index);
                mesh.cells(lo, hi)
            })
            .collect();
        for &([x0, z0], [x1, z1]) in &ranges {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    counts[z * dims[0] + x + 1] += 1;
                }
            }
        }
        for index in 1..counts.len() {
            counts[index] += counts[index - 1];
        }
        let mut items = vec![0u32; counts[counts.len() - 1] as usize];
        let mut fill = counts.clone();
        for (triangle, &([x0, z0], [x1, z1])) in ranges.iter().enumerate() {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let slot = &mut fill[z * dims[0] + x];
                    items[*slot as usize] = triangle as u32;
                    *slot += 1;
                }
            }
        }
        mesh.starts = counts;
        mesh.items = items;
        Ok(mesh)
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    pub fn is_one_sided(&self) -> bool {
        self.one_sided
    }

    /// Bounds relative to the body's position: (min, max).
    pub fn bounds(&self) -> (Vec3, Vec3) {
        (self.min, self.max)
    }

    pub fn triangle(&self, index: usize) -> [Vec3; 3] {
        self.triangles[index].map(|i| self.vertices[i as usize])
    }

    /// Every triangle as line segments (for debug drawing), at most `limit`.
    pub fn edges(&self, limit: usize) -> Vec<[Vec3; 2]> {
        let mut lines = Vec::new();
        for index in 0..self.triangles.len() {
            if lines.len() + 3 > limit {
                break;
            }
            let [a, b, c] = self.triangle(index);
            lines.extend([[a, b], [b, c], [c, a]]);
        }
        lines
    }

    fn triangle_bounds(&self, index: usize) -> (Vec3, Vec3) {
        let [a, b, c] = self.triangle(index);
        (a.min(b).min(c), a.max(b).max(c))
    }

    fn cells(&self, lo: Vec3, hi: Vec3) -> ([usize; 2], [usize; 2]) {
        let cell = |value: f32, origin: f32, size: f32, count: usize| {
            (((value - origin) / size).floor().max(0.0) as usize).min(count - 1)
        };
        (
            [
                cell(lo.x, self.min.x, self.cell[0], self.dims[0]),
                cell(lo.z, self.min.z, self.cell[1], self.dims[1]),
            ],
            [
                cell(hi.x, self.min.x, self.cell[0], self.dims[0]),
                cell(hi.z, self.min.z, self.cell[1], self.dims[1]),
            ],
        )
    }

    /// Triangles whose boxes may overlap the local box `lo..hi`, sorted and
    /// without duplicates, written into `out`.
    pub fn query(&self, lo: Vec3, hi: Vec3, out: &mut Vec<u32>) {
        out.clear();
        if hi.cmplt(self.min).any() || lo.cmpgt(self.max).any() {
            return;
        }
        let ([x0, z0], [x1, z1]) = self.cells(lo, hi);
        for z in z0..=z1 {
            for x in x0..=x1 {
                let cell = z * self.dims[0] + x;
                let range = self.starts[cell] as usize..self.starts[cell + 1] as usize;
                for &triangle in &self.items[range] {
                    let (a, b) = self.triangle_bounds(triangle as usize);
                    if !(b.cmplt(lo).any() || a.cmpgt(hi).any()) {
                        out.push(triangle);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
    }

    /// Closest hit of a local ray (unit `dir`) within `distance`: (t, normal).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, distance: f32) -> Option<(f32, Vec3)> {
        let end = origin + dir * distance;
        let mut candidates = Vec::new();
        self.query(origin.min(end), origin.max(end), &mut candidates);
        let mut best: Option<(f32, Vec3)> = None;
        for &index in &candidates {
            let [a, b, c] = self.triangle(index as usize);
            if let Some(t) = ray_triangle(origin, dir, a, b, c) {
                if t <= distance && best.is_none_or(|(old, _)| t < old) {
                    let mut normal = (b - a).cross(c - a).normalize();
                    if !self.one_sided && normal.dot(dir) > 0.0 {
                        normal = -normal;
                    }
                    best = Some((t, normal));
                }
            }
        }
        best
    }
}

/// The triangles of a Mesh or Terrain collider as a component.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshShape(pub Arc<TriMesh>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshData {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    #[serde(default)]
    one_sided: bool,
}

impl Serialize for MeshShape {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        MeshData {
            vertices: self.0.vertices.iter().map(|v| v.to_array()).collect(),
            triangles: self.0.triangles.clone(),
            one_sided: self.0.one_sided,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MeshShape {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let data = MeshData::deserialize(deserializer)?;
        TriMesh::new(data.vertices, data.triangles, data.one_sided)
            .map(|mesh| Self(Arc::new(mesh)))
            .map_err(|error| serde::de::Error::custom(error.0))
    }
}

impl MeshShape {
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }

    pub fn schema() -> serde_json::Value {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["vertices","triangles"],"properties":{
            "vertices":{"type":"array","items":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}}},
            "triangles":{"type":"array","items":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"integer","minimum":0}}},
            "one_sided":{"type":"boolean","default":false}
        }})
    }
}

/// Register the mesh component (once, after physics initialization).
pub fn initialize(world: &mut axiom_runtime::World) -> Result<()> {
    if world
        .components()
        .column::<MeshShape>(MESH_COMPONENT)
        .is_ok()
    {
        return Ok(());
    }
    world
        .components_mut()
        .register(MESH_COMPONENT, MeshShape::schema(), MeshShape::validate)
}

/// The meshes bodies refer to, by key (`Body3d::mesh`).
#[derive(Debug, Clone, Default)]
pub struct Shapes {
    meshes: BTreeMap<u32, Arc<TriMesh>>,
}

impl Shapes {
    pub fn from_components(components: &Components) -> Self {
        let meshes = components
            .column::<MeshShape>(MESH_COMPONENT)
            .map(|column| {
                column
                    .iter()
                    .map(|(id, shape)| (id, shape.0.clone()))
                    .collect()
            })
            .unwrap_or_default();
        Self { meshes }
    }

    pub fn insert(&mut self, key: u32, mesh: Arc<TriMesh>) {
        self.meshes.insert(key, mesh);
    }

    pub fn get(&self, key: u32) -> Option<&TriMesh> {
        self.meshes.get(&key).map(|mesh| mesh.as_ref())
    }

    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }
}

pub(crate) fn is_mesh(shape: ColliderShape) -> bool {
    matches!(shape, ColliderShape::Mesh | ColliderShape::Terrain)
}

/// Whether a pair goes through this module rather than the original
/// box/sphere narrowphase.
pub(crate) fn general(a: &Body3d, b: &Body3d) -> bool {
    let special = |body: &Body3d| body.shape == ColliderShape::Capsule || is_mesh(body.shape);
    special(a) || special(b)
}

/// World segment and radius of a sphere or capsule (the capsule's axis is
/// its local Y; `half_extents[1]` is half its total height).
pub fn round(body: &Body3d) -> (Vec3, Vec3, f32) {
    let center = Vec3::from_array(body.position);
    let radius = body.half_extents[0];
    if body.shape != ColliderShape::Capsule {
        return (center, center, radius);
    }
    let half = (body.half_extents[1] - radius).max(0.0);
    let axis = body.orientation() * Vec3::Y * half;
    (center - axis, center + axis, radius)
}

pub fn closest_on_segment(p: Vec3, q: Vec3, point: Vec3) -> Vec3 {
    let d = q - p;
    let length = d.length_squared();
    if length < 1e-12 {
        return p;
    }
    p + d * ((point - p).dot(d) / length).clamp(0.0, 1.0)
}

/// Closest points of two segments (Ericson, Real-Time Collision Detection).
pub(crate) fn segment_segment(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.length_squared();
    let e = d2.length_squared();
    let f = d2.dot(r);
    let (s, t);
    if a <= 1e-12 && e <= 1e-12 {
        return (p1, p2);
    }
    if a <= 1e-12 {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e <= 1e-12 {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s0 = if denom > 1e-12 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t0 = 0.0;
                s0 = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t0 = 1.0;
                s0 = ((b - c) / a).clamp(0.0, 1.0);
            }
            s = s0;
            t = t0;
        }
    }
    (p1 + d1 * s, p2 + d2 * t)
}

/// Closest point of a triangle to a point (Ericson).
pub(crate) fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Möller–Trumbore; `t` along a unit or non-unit direction.
pub(crate) fn ray_triangle(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inverse = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inverse;
    (t >= 0.0).then_some(t)
}

/// Closest points of a segment and a triangle: (on segment, on triangle).
fn segment_triangle(p: Vec3, q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, Vec3) {
    let d = q - p;
    if d.length_squared() > 1e-12 {
        if let Some(t) = ray_triangle(p, d, a, b, c) {
            if t <= 1.0 {
                let hit = p + d * t;
                return (hit, hit);
            }
        }
    }
    let mut best = (p, closest_on_triangle(p, a, b, c));
    let mut distance = best.0.distance_squared(best.1);
    let mut consider = |pair: (Vec3, Vec3)| {
        let d2 = pair.0.distance_squared(pair.1);
        if d2 < distance {
            distance = d2;
            best = pair;
        }
    };
    consider((q, closest_on_triangle(q, a, b, c)));
    for (e0, e1) in [(a, b), (b, c), (c, a)] {
        consider(segment_segment(p, q, e0, e1));
    }
    best
}

fn box_axes(body: &Body3d) -> [Vec3; 3] {
    let q = body.orientation();
    [q * Vec3::X, q * Vec3::Y, q * Vec3::Z]
}

fn point_box_distance(local: Vec3, e: Vec3) -> f32 {
    (local - local.clamp(-e, e)).length()
}

/// A round shape (segment p..q with radius r) against a box: normal from
/// the box toward the round shape.
fn round_box(p: Vec3, q: Vec3, r: f32, body: &Body3d, tolerance: f32) -> Option<Contact> {
    let rotation = body.orientation();
    let inverse = rotation.conjugate();
    let center = Vec3::from_array(body.position);
    let e = Vec3::from_array(body.half_extents);
    let lp = inverse * (p - center);
    let lq = inverse * (q - center);
    // The distance to a convex set along a segment is convex: golden-section
    // search for its minimum.
    let at = |t: f32| lp + (lq - lp) * t;
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    if lp.distance_squared(lq) > 1e-12 {
        const RATIO: f32 = 0.618_034;
        let mut x1 = hi - RATIO * (hi - lo);
        let mut x2 = lo + RATIO * (hi - lo);
        let mut f1 = point_box_distance(at(x1), e);
        let mut f2 = point_box_distance(at(x2), e);
        for _ in 0..28 {
            if f1 < f2 {
                hi = x2;
                x2 = x1;
                f2 = f1;
                x1 = hi - RATIO * (hi - lo);
                f1 = point_box_distance(at(x1), e);
            } else {
                lo = x1;
                x1 = x2;
                f1 = f2;
                x2 = lo + RATIO * (hi - lo);
                f2 = point_box_distance(at(x2), e);
            }
        }
    }
    let t = (lo + hi) * 0.5;
    let point = at(t);
    let on_box = point.clamp(-e, e);
    let distance = point.distance(on_box);
    if distance > r + tolerance {
        return None;
    }
    if distance > 1e-5 {
        let normal = (point - on_box) / distance;
        return Some(Contact {
            normal: rotation * normal,
            depth: r - distance,
            point: center + rotation * (on_box + normal * ((r - distance) * 0.5).max(0.0)),
        });
    }
    // The segment passes through the box: separating-axis estimate over the
    // box's faces and the segment's cross axes.
    let mid = (lp + lq) * 0.5;
    let half = (lq - lp) * 0.5;
    let mut best = (Vec3::Y, f32::INFINITY);
    let mut test = |axis: Vec3| {
        let length = axis.length();
        if length < 1e-6 {
            return;
        }
        let axis = axis / length;
        let distance = mid.dot(axis);
        let reach = e.x * axis.x.abs() + e.y * axis.y.abs() + e.z * axis.z.abs();
        let overlap = reach + r + half.dot(axis).abs() - distance.abs();
        if overlap < best.1 {
            best = (if distance < 0.0 { -axis } else { axis }, overlap);
        }
    };
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        test(axis);
        test(half.cross(axis));
    }
    let (normal, depth) = best;
    Some(Contact {
        normal: rotation * normal,
        depth,
        point: center + rotation * point,
    })
}

/// Round shape against a triangle: normal from the triangle toward it.
fn round_triangle(
    p: Vec3,
    q: Vec3,
    r: f32,
    [a, b, c]: [Vec3; 3],
    one_sided: bool,
    tolerance: f32,
) -> Option<Contact> {
    let face = (b - a).cross(c - a).normalize_or_zero();
    let (on_segment, on_triangle) = segment_triangle(p, q, a, b, c);
    let delta = on_segment - on_triangle;
    let distance = delta.length();
    if distance > r + tolerance {
        return None;
    }
    let mid = (p + q) * 0.5;
    let side = if one_sided || (mid - a).dot(face) >= 0.0 {
        face
    } else {
        -face
    };
    let (normal, depth) = if distance > 1e-5 && !(one_sided && delta.dot(face) < 0.0) {
        (delta / distance, r - distance)
    } else {
        // Crossing or behind a one-sided face: out along the face, deep
        // enough to clear the lowest point of the round shape.
        let lowest = (p - a).dot(side).min((q - a).dot(side));
        (side, r - lowest)
    };
    Some(Contact {
        normal,
        depth,
        point: on_triangle,
    })
}

/// Box against a triangle (separating axes): normal from the triangle
/// toward the box.
fn box_triangle(
    body: &Body3d,
    [a, b, c]: [Vec3; 3],
    one_sided: bool,
    tolerance: f32,
) -> Option<Contact> {
    let center = Vec3::from_array(body.position);
    let axes = box_axes(body);
    let e = Vec3::from_array(body.half_extents);
    let face = (b - a).cross(c - a).normalize_or_zero();
    let mut best = (face, f32::INFINITY);
    let mut test = |axis: Vec3, prefer: bool| -> bool {
        let length = axis.length();
        if length < 1e-6 {
            return true;
        }
        let axis = axis / length;
        let reach = e.x * axes[0].dot(axis).abs()
            + e.y * axes[1].dot(axis).abs()
            + e.z * axes[2].dot(axis).abs();
        let middle = center.dot(axis);
        let (lo, hi) = [a, b, c]
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                let d = v.dot(axis);
                (lo.min(d), hi.max(d))
            });
        // Push the box to whichever side of the triangle is nearer.
        let up = hi - (middle - reach);
        let down = (middle + reach) - lo;
        if up < -tolerance || down < -tolerance {
            return false;
        }
        let (normal, overlap) = if (prefer && one_sided) || up <= down {
            (axis, up)
        } else {
            (-axis, down)
        };
        // Favour the face normal when it is nearly as shallow.
        let overlap_score = if prefer { overlap - 1e-4 } else { overlap };
        if overlap_score < best.1 {
            best = (normal, overlap);
        }
        true
    };
    if !test(face, true) {
        return None;
    }
    for axis in axes {
        if !test(axis, false) {
            return None;
        }
    }
    for edge in [b - a, c - b, a - c] {
        for axis in axes {
            if !test(edge.cross(axis), false) {
                return None;
            }
        }
    }
    let (normal, depth) = best;
    // The box corner deepest along -normal, lifted halfway out.
    let mut support = center;
    for (axis, extent) in axes.iter().zip(e.to_array()) {
        let d = axis.dot(-normal);
        if d.abs() > 1e-4 {
            support += *axis * extent * d.signum();
        }
    }
    Some(Contact {
        normal,
        depth,
        point: support + normal * depth * 0.5,
    })
}

/// Keep the part of a polygon on the inner side of a plane.
fn clip(polygon: &mut Vec<Vec3>, outward: Vec3, limit: f32) {
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (index, &p) in polygon.iter().enumerate() {
        let q = polygon[(index + 1) % polygon.len()];
        let (dp, dq) = (p.dot(outward) - limit, q.dot(outward) - limit);
        if dp <= 0.0 {
            kept.push(p);
        }
        if (dp < 0.0 && dq > 0.0) || (dp > 0.0 && dq < 0.0) {
            kept.push(p + (q - p) * (dp / (dp - dq)));
        }
    }
    *polygon = kept;
}

/// Where a box touches a triangle, for the contact found by
/// [`mesh_triangle_contact`]: points and how deep each is, those at most
/// `gap` apart included. A box lies on the whole of what it touches; on one
/// point of each triangle it would rock.
pub(crate) fn box_triangle_points(
    body: &Body3d,
    mesh_body: &Body3d,
    mesh: &TriMesh,
    triangle: u32,
    contact: &Contact,
    gap: f32,
    out: &mut Vec<(Vec3, f32)>,
) {
    let origin = Vec3::from_array(mesh_body.position);
    let corners = mesh.triangle(triangle as usize).map(|v| v + origin);
    let [a, b, c] = corners;
    let normal = contact.normal;
    let face = (b - a).cross(c - a).normalize_or_zero();
    let center = Vec3::from_array(body.position);
    let axes = box_axes(body);
    let e = Vec3::from_array(body.half_extents);
    // The side of the box toward the triangle.
    let near = (0..3)
        .max_by(|&i, &j| {
            let along = |k: usize| axes[k].dot(normal).abs();
            along(i).total_cmp(&along(j))
        })
        .unwrap_or(0);
    let outward = -axes[near] * axes[near].dot(normal).signum();
    let sides = [(near + 1) % 3, (near + 2) % 3];
    let before = out.len();
    if face.dot(normal).abs() > 0.999 {
        let middle = center + outward * e[near];
        let [u, v] = sides.map(|side| axes[side] * e[side]);
        let mut polygon = vec![
            middle + u + v,
            middle - u + v,
            middle - u - v,
            middle + u - v,
        ];
        for (p, q, across) in [(a, b, c), (b, c, a), (c, a, b)] {
            let side = (q - p).cross(face).normalize_or_zero();
            let side = if side.dot(across - p) > 0.0 {
                -side
            } else {
                side
            };
            clip(&mut polygon, side, p.dot(side));
        }
        for point in polygon {
            let deep = (a - point).dot(normal);
            if deep >= -gap {
                out.push((point + normal * deep * 0.5, deep));
            }
        }
    } else if outward.dot(normal) < -0.999 {
        let mut polygon = corners.to_vec();
        for side in sides {
            for axis in [axes[side], -axes[side]] {
                clip(&mut polygon, axis, center.dot(axis) + e[side]);
            }
        }
        for point in polygon {
            let deep = center.dot(outward) + e[near] - point.dot(outward);
            if deep >= -gap {
                out.push((point + outward * deep * 0.5, deep));
            }
        }
    }
    if out.len() == before {
        out.push((contact.point, contact.depth));
    }
}

/// Triangles of a static mesh near a shape, into `scratch`.
pub(crate) fn mesh_candidates(
    shape: &Body3d,
    mesh_body: &Body3d,
    mesh: &TriMesh,
    tolerance: f32,
    scratch: &mut Vec<u32>,
) {
    let origin = Vec3::from_array(mesh_body.position);
    let reach = crate::geometry::world_extents(shape) + Vec3::splat(tolerance);
    let center = Vec3::from_array(shape.position) - origin;
    mesh.query(center - reach, center + reach, scratch);
}

/// A shape against one triangle of a static mesh, at the current
/// positions; the normal points from the mesh toward the shape.
pub(crate) fn mesh_triangle_contact(
    shape: &Body3d,
    mesh_body: &Body3d,
    mesh: &TriMesh,
    triangle: u32,
    tolerance: f32,
) -> Option<Contact> {
    let origin = Vec3::from_array(mesh_body.position);
    let triangle = mesh.triangle(triangle as usize).map(|v| v + origin);
    if shape.shape == ColliderShape::Box {
        box_triangle(shape, triangle, mesh.one_sided, tolerance)
    } else {
        let (p, q, r) = round(shape);
        round_triangle(p, q, r, triangle, mesh.one_sided, tolerance)
    }
}

/// The deepest contact of a pair handled here (meshes give their deepest
/// triangle). Normal from `a` toward `b`.
pub(crate) fn contact(a: &Body3d, b: &Body3d, shapes: &Shapes, tolerance: f32) -> Option<Contact> {
    let flip = |contact: Contact| Contact {
        normal: -contact.normal,
        ..contact
    };
    match (is_mesh(a.shape), is_mesh(b.shape)) {
        (true, true) => None,
        (true, false) => deepest_mesh(b, a, shapes, tolerance),
        (false, true) => deepest_mesh(a, b, shapes, tolerance).map(flip),
        (false, false) => match (a.shape == ColliderShape::Box, b.shape == ColliderShape::Box) {
            (true, true) => {
                crate::geometry::oriented_contact(a, b, tolerance).map(|(normal, depth)| Contact {
                    normal,
                    depth,
                    point: crate::geometry::contact_point(a, b, normal, depth),
                })
            }
            (true, false) => {
                let (p, q, r) = round(b);
                round_box(p, q, r, a, tolerance)
            }
            (false, true) => {
                let (p, q, r) = round(a);
                round_box(p, q, r, b, tolerance).map(flip)
            }
            (false, false) => {
                let (p1, q1, ra) = round(a);
                let (p2, q2, rb) = round(b);
                let (ca, cb) = segment_segment(p1, q1, p2, q2);
                let delta = cb - ca;
                let distance = delta.length();
                if distance > ra + rb + tolerance {
                    return None;
                }
                let normal = if distance > 1e-6 {
                    delta / distance
                } else {
                    // Coincident axes: any perpendicular, deterministically.
                    let axis = (q1 - p1).normalize_or_zero();
                    if axis == Vec3::ZERO {
                        Vec3::X
                    } else {
                        axis.any_orthonormal_vector()
                    }
                };
                Some(Contact {
                    normal,
                    depth: ra + rb - distance,
                    point: ca + normal * (ra - (ra + rb - distance) * 0.5),
                })
            }
        },
    }
}

fn deepest_mesh(
    shape: &Body3d,
    mesh_body: &Body3d,
    shapes: &Shapes,
    tolerance: f32,
) -> Option<Contact> {
    let mesh = shapes.get(mesh_body.mesh)?;
    let mut scratch = Vec::new();
    mesh_candidates(shape, mesh_body, mesh, tolerance, &mut scratch);
    // Normals from the mesh toward the shape (mesh is "a" here).
    scratch
        .iter()
        .filter_map(|&triangle| mesh_triangle_contact(shape, mesh_body, mesh, triangle, tolerance))
        .max_by(|x, y| x.depth.total_cmp(&y.depth))
}

/// Rotation that turns local +Y onto a world axis (capsule directions).
pub fn axis_rotation(axis: usize) -> Quat {
    match axis {
        0 => Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
        2 => Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        _ => Quat::IDENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(size: f32) -> TriMesh {
        TriMesh::new(
            vec![
                [-size, 0.0, -size],
                [size, 0.0, -size],
                [size, 0.0, size],
                [-size, 0.0, size],
            ],
            vec![[0, 2, 1], [0, 3, 2]],
            true,
        )
        .unwrap()
    }

    #[test]
    fn mesh_grid_finds_nearby_triangles_and_rays_hit() {
        let mesh = quad(5.0);
        let mut out = Vec::new();
        mesh.query(Vec3::new(-1.0, -1.0, -1.0), Vec3::ONE, &mut out);
        assert_eq!(out, vec![0, 1]);
        mesh.query(Vec3::splat(10.0), Vec3::splat(11.0), &mut out);
        assert!(out.is_empty());
        let (t, normal) = mesh
            .raycast(Vec3::new(1.0, 3.0, 1.0), Vec3::NEG_Y, 10.0)
            .unwrap();
        assert!((t - 3.0).abs() < 1e-5);
        assert!((normal - Vec3::Y).length() < 1e-5, "{normal}");
        assert!(TriMesh::new(vec![[0.0; 3]; 3], vec![[0, 1, 2]], false).is_err());
        assert!(TriMesh::new(vec![[0.0; 3]], vec![[0, 1, 2]], false).is_err());
    }

    #[test]
    fn capsules_touch_spheres_capsules_and_boxes() {
        let mut capsule = Body3d::dynamic([0.0, 0.0, 0.0], [0.5, 1.0, 0.5]);
        capsule.shape = ColliderShape::Capsule;
        let sphere = Body3d::dynamic_sphere([0.0, 1.3, 0.0], 0.5);
        let shapes = Shapes::default();
        let hit = contact(&capsule, &sphere, &shapes, 0.0).unwrap();
        assert!((hit.normal - Vec3::Y).length() < 1e-5);
        assert!((hit.depth - 0.2).abs() < 1e-5, "{}", hit.depth);
        let side = Body3d::dynamic_sphere([0.9, 0.3, 0.0], 0.5);
        let hit = contact(&capsule, &side, &shapes, 0.0).unwrap();
        assert!((hit.normal - Vec3::X).length() < 1e-5);
        assert!(contact(
            &capsule,
            &Body3d::dynamic_sphere([1.2, 1.4, 0.0], 0.4),
            &shapes,
            0.0
        )
        .is_none());
        let floor = Body3d::fixed([0.0, -1.5, 0.0], [5.0, 0.6, 5.0]);
        let hit = contact(&floor, &capsule, &shapes, 0.0).unwrap();
        assert!((hit.normal - Vec3::Y).length() < 1e-4, "{}", hit.normal);
        assert!((hit.depth - 0.1).abs() < 1e-3, "{}", hit.depth);
        // Lying along X (rotated), a capsule reaches sideways.
        let mut lying = capsule;
        lying.angular = Some(crate::AngularMotion {
            orientation: axis_rotation(0).to_array(),
            velocity: [0.0; 3],
        });
        assert!(contact(
            &lying,
            &Body3d::dynamic_sphere([1.3, 0.0, 0.0], 0.5),
            &shapes,
            0.0
        )
        .is_some());
        assert!(contact(
            &capsule,
            &Body3d::dynamic_sphere([1.3, 0.0, 0.0], 0.5),
            &shapes,
            0.0
        )
        .is_none());
    }

    #[test]
    fn shapes_rest_on_one_sided_meshes() {
        let mut shapes = Shapes::default();
        shapes.insert(9, Arc::new(quad(5.0)));
        let mut ground = Body3d::fixed([0.0; 3], [5.0, 0.01, 5.0]);
        ground.shape = ColliderShape::Terrain;
        ground.mesh = 9;
        let sphere = Body3d::dynamic_sphere([0.5, 0.4, 0.5], 0.5);
        let hit = contact(&ground, &sphere, &shapes, 0.0).unwrap();
        assert!((hit.normal - Vec3::Y).length() < 1e-5);
        assert!((hit.depth - 0.1).abs() < 1e-5);
        // Sunk below a one-sided face: still pushed up, not through.
        let sunk = Body3d::dynamic_sphere([0.5, -0.3, 0.5], 0.5);
        let hit = contact(&ground, &sunk, &shapes, 0.0).unwrap();
        assert!(
            hit.normal.y > 0.99 && (hit.depth - 0.8).abs() < 1e-4,
            "{hit:?}"
        );
        let cube = Body3d::dynamic([1.0, 0.45, 1.0], [0.5; 3]);
        let hit = contact(&ground, &cube, &shapes, 0.0).unwrap();
        assert!(
            hit.normal.y > 0.99 && (hit.depth - 0.05).abs() < 1e-4,
            "{hit:?}"
        );
        assert!(contact(
            &ground,
            &Body3d::dynamic([1.0, 0.6, 1.0], [0.5; 3]),
            &shapes,
            0.0
        )
        .is_none());
    }
}
