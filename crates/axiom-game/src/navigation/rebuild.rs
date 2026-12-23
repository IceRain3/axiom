//! Floors baked again while the game runs (`ctx.build_nav_mesh`), all of
//! them or those of an area, from boxes, terrains and triangles. The
//! geometry is a snapshot, so baking can go on off the game's thread.
use super::{BakeSettings, NavMesh, NavSolid, MAX_GRID};
use crate::dynamic_mesh::MeshData;
use axiom_physics::shapes::TriMesh;
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

/// Triangles that are shared with whoever has them.
#[derive(Clone)]
pub enum Triangles {
    Mesh(Arc<MeshData>),
    Collider(Arc<TriMesh>),
}

/// Triangles in the scene. Their front is where they turn counterclockwise.
#[derive(Clone)]
pub struct NavTriangles {
    pub world: Mat4,
    pub triangles: Triangles,
}

impl NavTriangles {
    fn placed(&self) -> Vec<[Vec3; 3]> {
        // A mirrored object turns its triangles around.
        let mirrored = self.world.determinant() < 0.0;
        let place = |corners: [Vec3; 3]| {
            let [a, b, c] = corners.map(|corner| self.world.transform_point3(corner));
            if mirrored {
                [a, c, b]
            } else {
                [a, b, c]
            }
        };
        let fits = |corners: &[Vec3; 3]| {
            corners
                .iter()
                .all(|corner| corner.is_finite() && corner.abs().max_element() < 1e5)
        };
        match &self.triangles {
            Triangles::Mesh(data) => {
                let at = |index: u32| Vec3::from_array(data.vertices[index as usize].position);
                let all = data.indices.as_chunks::<3>().0.iter();
                all.map(|corners| place(corners.map(at)))
                    .filter(fits)
                    .collect()
            }
            Triangles::Collider(shape) => shape.corners().map(place).filter(fits).collect(),
        }
    }
}

/// Everything floors are baked from.
#[derive(Clone, Default)]
pub struct NavGeometry {
    pub solids: Vec<NavSolid>,
    pub triangles: Vec<NavTriangles>,
}

/// Where the cells are.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub origin: Vec2,
    pub cell: f32,
    pub size: [usize; 2],
}

impl Frame {
    fn center(&self, i: usize, j: usize) -> Vec2 {
        self.origin + Vec2::new(i as f32 + 0.5, j as f32 + 0.5) * self.cell
    }

    /// Cells whose centre may be between two points: first and last.
    fn cells(&self, low: Vec2, high: Vec2) -> Option<[(usize, usize); 2]> {
        let range = |low: f32, high: f32, origin: f32, count: usize| {
            let first = ((low - origin) / self.cell).floor().max(0.0);
            let last = ((high - origin) / self.cell).ceil();
            (last >= 0.0 && first < count as f32)
                .then(|| (first as usize, (last as usize).min(count - 1)))
        };
        let x = range(low.x, high.x, self.origin.x, self.size[0])?;
        let z = range(low.y, high.y, self.origin.y, self.size[1])?;
        Some([x, z])
    }
}

type Span = (f32, f32, f32);

/// What stands between the centres of neighbouring cells, by the first cell
/// and whether the other is beside it in x (0) or z (1): heights from, to.
type Walls = HashMap<(u32, u8), Vec<(f32, f32)>>;

/// Bits of [`NavMesh::closed`]: towards +x, -x, +z, -z.
pub(super) fn side(dx: i32, dz: i32) -> u8 {
    match (dx, dz) {
        (1, 0) => 1,
        (-1, 0) => 2,
        (0, 1) => 4,
        (0, -1) => 8,
        _ => 0,
    }
}

fn height_at([a, b, c]: &[Vec3; 3], point: Vec2) -> Option<f32> {
    let flat = |v: Vec3| Vec2::new(v.x, v.z);
    let (u, v, w) = (flat(*b) - flat(*a), flat(*c) - flat(*a), point - flat(*a));
    let area = u.perp_dot(v);
    if area.abs() < 1e-9 {
        return None;
    }
    let (s, t) = (w.perp_dot(v) / area, u.perp_dot(w) / area);
    // A little over the edge: neighbours leave no gap between them.
    let inside = s >= -1e-4 && t >= -1e-4 && s + t <= 1.0001;
    inside.then_some(a.y + (b.y - a.y) * s + (c.y - a.y) * t)
}

/// Where a triangle crosses the vertical plane `along`: two points as
/// (place on the plane, height).
fn cut(corners: &[Vec3; 3], axis: usize, along: f32) -> Option<[Vec2; 2]> {
    let mut found: Option<(Vec2, Vec2)> = None;
    for at in 0..3 {
        let (a, b) = (corners[at], corners[(at + 1) % 3]);
        let (from, to) = (a[axis] - along, b[axis] - along);
        if from * to > 0.0 || from == to {
            continue;
        }
        let point = a.lerp(b, from / (from - to));
        let point = Vec2::new(point[2 - axis], point.y);
        found = Some(match found {
            None => (point, point),
            Some((first, last)) if first.distance_squared(last) < 1e-12 => (first, point),
            Some(both) => both,
        });
    }
    let (a, b) = found?;
    Some(if a.x <= b.x { [a, b] } else { [b, a] })
}

pub(super) struct Raster<'a> {
    pub frame: Frame,
    pub spans: Vec<Vec<Span>>,
    walls: Walls,
    /// Cells to look at (all when empty).
    pub wanted: &'a [bool],
    slope: f32,
}

impl Raster<'_> {
    pub fn new(frame: Frame, wanted: &[bool], slope: f32) -> Raster<'_> {
        Raster {
            frame,
            spans: vec![Vec::new(); frame.size[0] * frame.size[1]],
            walls: Walls::new(),
            wanted,
            slope,
        }
    }

    fn wants(&self, cell: usize) -> bool {
        self.wanted.get(cell).copied().unwrap_or(true)
    }

    pub fn solid(&mut self, solid: &NavSolid) {
        let (low, high) = solid.footprint();
        let Some([(x0, x1), (z0, z1)]) = self.frame.cells(low, high) else {
            return;
        };
        for j in z0..=z1 {
            for i in x0..=x1 {
                let cell = j * self.frame.size[0] + i;
                if !self.wants(cell) {
                    continue;
                }
                let at = self.frame.center(i, j);
                if let Some(span) = solid.column(at.x, at.y) {
                    self.spans[cell].push(span);
                }
            }
        }
    }

    pub fn triangle(&mut self, corners: &[Vec3; 3]) {
        let [a, b, c] = *corners;
        let normal = (b - a).cross(c - a).normalize_or_zero();
        if normal == Vec3::ZERO {
            return;
        }
        let (low, high) = (a.min(b).min(c), a.max(b).max(c));
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        let Some([(x0, x1), (z0, z1)]) = self.frame.cells(flat(low), flat(high)) else {
            return;
        };
        if normal.y.abs() > 1e-4 {
            for j in z0..=z1 {
                for i in x0..=x1 {
                    let cell = j * self.frame.size[0] + i;
                    if !self.wants(cell) {
                        continue;
                    }
                    if let Some(y) = height_at(corners, self.frame.center(i, j)) {
                        self.spans[cell].push((y, y, normal.y));
                    }
                }
            }
        }
        // What is no floor may stand between two cells.
        if normal.y >= self.slope {
            return;
        }
        let [width, depth] = self.frame.size;
        for j in z0..=z1 {
            let along = self.frame.center(0, j).y;
            if let Some(line) = cut(corners, 2, along) {
                let first = x0.saturating_sub(1);
                for i in first..=x1.min(width.saturating_sub(2)) {
                    let cells = [j * width + i, j * width + i + 1];
                    let ends = [self.frame.center(i, j).x, self.frame.center(i + 1, j).x];
                    self.wall(cells, 0, ends, &line);
                }
            }
        }
        for i in x0..=x1 {
            let along = self.frame.center(i, 0).x;
            if let Some(line) = cut(corners, 0, along) {
                let first = z0.saturating_sub(1);
                for j in first..=z1.min(depth.saturating_sub(2)) {
                    let cells = [j * width + i, (j + 1) * width + i];
                    let ends = [self.frame.center(i, j).y, self.frame.center(i, j + 1).y];
                    self.wall(cells, 1, ends, &line);
                }
            }
        }
    }

    fn wall(&mut self, cells: [usize; 2], way: u8, ends: [f32; 2], line: &[Vec2; 2]) {
        let (low, high) = (line[0].x.max(ends[0]), line[1].x.min(ends[1]));
        if low > high || !cells.iter().any(|cell| self.wants(*cell)) {
            return;
        }
        let length = line[1].x - line[0].x;
        let height = |at: f32| {
            let part = (at - line[0].x) / length;
            line[0].y + (line[1].y - line[0].y) * part
        };
        let (from, to) = if length < 1e-6 {
            (line[0].y, line[1].y)
        } else {
            (height(low), height(high))
        };
        self.walls
            .entry((cells[0] as u32, way))
            .or_default()
            .push((from.min(to), from.max(to)));
    }
}

impl NavMesh {
    /// Bake the floors of everything for `settings`.
    pub fn bake_all(geometry: &NavGeometry, settings: BakeSettings) -> Self {
        Self::bake_area(None, geometry, settings, None)
    }

    /// Bake the floors between two corners of an area again and keep the
    /// others of `old`. All are baked when the old ones are for other
    /// agents, or the scene has grown too large for their grid.
    pub fn bake_area(
        old: Option<&Self>,
        geometry: &NavGeometry,
        settings: BakeSettings,
        area: Option<(Vec3, Vec3)>,
    ) -> Self {
        let solids: Vec<&NavSolid> = geometry
            .solids
            .iter()
            .filter(|solid| solid.valid())
            .collect();
        let triangles: Vec<[Vec3; 3]> = geometry
            .triangles
            .iter()
            .flat_map(NavTriangles::placed)
            .collect();
        let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for solid in &solids {
            let (low, high) = solid.footprint();
            (min, max) = (min.min(low), max.max(high));
        }
        for corner in triangles.iter().flatten() {
            let corner = Vec2::new(corner.x, corner.z);
            (min, max) = (min.min(corner), max.max(corner));
        }
        let old = old.filter(|old| !old.starts.is_empty() && old.baked_for == Some(settings));
        let partial = old.zip(area).and_then(|(old, area)| {
            let frame = old.grown(min, max, area)?;
            Some((old, frame, area))
        });
        if let Some((old, frame, (low, high))) = partial {
            return old.patched(frame, &solids, &triangles, settings, (low, high));
        }
        if !min.is_finite() || !max.is_finite() {
            return Self::default();
        }
        let extent = (max - min).max(Vec2::splat(1e-3));
        let cell = (settings.radius / 2.0)
            .max(0.05)
            .max(extent.max_element() / MAX_GRID as f32);
        let frame = Frame {
            origin: min,
            cell,
            size: [extent.x, extent.y]
                .map(|side| ((side / cell).ceil() as usize).clamp(1, MAX_GRID)),
        };
        let mut raster = Raster::new(frame, &[], slope_of(settings));
        solids.iter().for_each(|solid| raster.solid(solid));
        triangles
            .iter()
            .for_each(|corners| raster.triangle(corners));
        let mut mesh = Self::layered(frame, settings, |cell, floors| {
            floors_of(&mut raster.spans[cell], settings, raster.slope, floors)
        });
        mesh.close(&raster.walls, settings.height);
        mesh.erode(settings.radius);
        mesh
    }

    /// The grid with room for what is new between `low` and `high`, None
    /// when it gets too large.
    fn grown(&self, min: Vec2, max: Vec2, (low, high): (Vec3, Vec3)) -> Option<Frame> {
        let have = Vec2::new(self.size[0] as f32, self.size[1] as f32) * self.cell;
        let margin = Vec2::splat(self.cell);
        let low = min.max(Vec2::new(low.x, low.z) - margin);
        let high = max.min(Vec2::new(high.x, high.z) + margin);
        let mut frame = Frame {
            origin: self.origin,
            cell: self.cell,
            size: self.size,
        };
        if low.cmpge(high).any() {
            return Some(frame);
        }
        let before = ((self.origin - low) / self.cell).ceil().max(Vec2::ZERO);
        let after = ((high - self.origin - have) / self.cell)
            .ceil()
            .max(Vec2::ZERO);
        let more = before + after;
        frame.origin -= before * self.cell;
        frame.size[0] += more.x as usize;
        frame.size[1] += more.y as usize;
        (frame.size.iter().all(|side| *side <= MAX_GRID)).then_some(frame)
    }

    fn patched(
        &self,
        frame: Frame,
        solids: &[&NavSolid],
        triangles: &[[Vec3; 3]],
        settings: BakeSettings,
        (low, high): (Vec3, Vec3),
    ) -> Self {
        let shift = ((self.origin - frame.origin) / frame.cell).round();
        let shift = [shift.x as usize, shift.y as usize];
        // The cell of the old grid at a place of the new one.
        let before = |cell: usize| {
            let (i, j) = (cell % frame.size[0], cell / frame.size[0]);
            let (i, j) = (i.checked_sub(shift[0])?, j.checked_sub(shift[1])?);
            (i < self.size[0] && j < self.size[1]).then(|| j * self.size[0] + i)
        };
        let margin = frame.cell;
        let wanted: Vec<bool> = (0..frame.size[0] * frame.size[1])
            .map(|cell| {
                let at = frame.center(cell % frame.size[0], cell / frame.size[0]);
                before(cell).is_none()
                    || (at.x >= low.x - margin
                        && at.x <= high.x + margin
                        && at.y >= low.z - margin
                        && at.y <= high.z + margin)
            })
            .collect();
        let mut raster = Raster::new(frame, &wanted, slope_of(settings));
        solids.iter().for_each(|solid| raster.solid(solid));
        triangles
            .iter()
            .for_each(|corners| raster.triangle(corners));
        let mut mesh = Self::layered(frame, settings, |cell, floors| {
            match before(cell).filter(|_| !wanted[cell]) {
                Some(old) => {
                    let nodes = self.starts[old] as usize..self.starts[old + 1] as usize;
                    floors.extend(&self.heights[nodes]);
                }
                None => floors_of(&mut raster.spans[cell], settings, raster.slope, floors),
            }
        });
        // Walls between cells that stay are as they were.
        if !self.closed.is_empty() {
            mesh.closed = vec![0; mesh.heights.len()];
            for cell in 0..wanted.len() {
                let Some(old) = before(cell).filter(|_| !wanted[cell]) else {
                    continue;
                };
                let (i, j) = (cell % frame.size[0], cell / frame.size[0]);
                let stays = |di: i32, dj: i32| {
                    let (i, j) = (i as i32 + di, j as i32 + dj);
                    i >= 0
                        && j >= 0
                        && (i as usize) < frame.size[0]
                        && (j as usize) < frame.size[1]
                        && !wanted[j as usize * frame.size[0] + i as usize]
                };
                let mut keep = 0;
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if stays(dx, dz) {
                        keep |= side(dx, dz);
                    }
                }
                let from = self.starts[old] as usize..self.starts[old + 1] as usize;
                let to = mesh.starts[cell] as usize;
                for (at, node) in from.enumerate() {
                    mesh.closed[to + at] = self.closed[node] & keep;
                }
            }
        }
        mesh.close(&raster.walls, settings.height);
        mesh.erode(settings.radius);
        mesh
    }

    /// A mesh of the floors `of` gives for each cell, not eroded yet.
    fn layered(
        frame: Frame,
        settings: BakeSettings,
        mut of: impl FnMut(usize, &mut Vec<f32>),
    ) -> Self {
        let count = frame.size[0] * frame.size[1];
        let mut starts = Vec::with_capacity(count + 1);
        let (mut heights, mut cells) = (Vec::new(), Vec::new());
        let mut floors = Vec::new();
        for cell in 0..count {
            starts.push(heights.len() as u32);
            floors.clear();
            of(cell, &mut floors);
            heights.extend(&floors);
            cells.resize(heights.len(), cell as u32);
        }
        starts.push(heights.len() as u32);
        Self {
            origin: frame.origin,
            cell: frame.cell,
            size: frame.size,
            starts,
            walkable: vec![true; heights.len()],
            closed: Vec::new(),
            heights,
            cells,
            step: settings.step_height,
            baked_for: Some(settings),
        }
    }

    /// Close the ways between floors a wall stands between.
    fn close(&mut self, walls: &Walls, height: f32) {
        if walls.is_empty() {
            return;
        }
        self.closed.resize(self.heights.len(), 0);
        for (&(cell, way), spans) in walls {
            let cell = cell as usize;
            let (other, bits) = match way {
                0 => (cell + 1, [side(1, 0), side(-1, 0)]),
                _ => (cell + self.size[0], [side(0, 1), side(0, -1)]),
            };
            for a in self.starts[cell] as usize..self.starts[cell + 1] as usize {
                for b in self.starts[other] as usize..self.starts[other + 1] as usize {
                    let (from, to) = (self.heights[a], self.heights[b]);
                    let foot = from.max(to);
                    if (from - to).abs() <= self.step
                        && spans.iter().any(|&(low, high)| {
                            high > foot + self.step + 1e-3 && low < foot + height - 1e-3
                        })
                    {
                        self.closed[a] |= bits[0];
                        self.closed[b] |= bits[1];
                    }
                }
            }
        }
    }
}

fn slope_of(settings: BakeSettings) -> f32 {
    settings.max_slope.clamp(0.0, 89.0).to_radians().cos() - 1e-4
}

/// The floors an agent stands upright on in a column of solid spans.
fn floors_of(column: &mut [Span], settings: BakeSettings, slope: f32, floors: &mut Vec<f32>) {
    column.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Merge overlapping spans; a merged span's top is its highest.
    let mut merged: Vec<Span> = Vec::new();
    for &(bottom, top, normal) in column.iter() {
        match merged.last_mut() {
            Some(last) if bottom <= last.1 + 0.01 => {
                if top > last.1 {
                    last.1 = top;
                    last.2 = normal;
                } else if last.2 < 0.0 {
                    // The back of a face at the height of a floor.
                    last.2 = normal;
                }
            }
            _ => merged.push((bottom, top, normal)),
        }
    }
    for (k, &(_, top, normal)) in merged.iter().enumerate() {
        let ceiling = merged.get(k + 1).map_or(f32::INFINITY, |next| next.0);
        if ceiling - top >= settings.height && normal >= slope {
            floors.push(top);
        }
    }
    // The highest floors when there are too many.
    let skip = floors.len().saturating_sub(super::MAX_LAYERS);
    floors.drain(..skip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dynamic_mesh::MeshSource;

    fn quad(corners: [[f32; 3]; 4]) -> NavTriangles {
        let data = MeshData::new(&MeshSource {
            vertices: corners.as_flattened(),
            indices: &[0, 1, 2, 0, 2, 3],
            ..Default::default()
        });
        NavTriangles {
            world: Mat4::IDENTITY,
            triangles: Triangles::Mesh(Arc::new(data.unwrap())),
        }
    }

    /// A floor that is seen from above, from `low` to `high`.
    fn floor(low: [f32; 2], high: [f32; 2], y: f32) -> NavTriangles {
        quad([
            [low[0], y, low[1]],
            [low[0], y, high[1]],
            [high[0], y, high[1]],
            [high[0], y, low[1]],
        ])
    }

    /// An upright sheet across x at `z`.
    fn wall(x: [f32; 2], z: f32, y: [f32; 2]) -> NavTriangles {
        quad([
            [x[0], y[0], z],
            [x[1], y[0], z],
            [x[1], y[1], z],
            [x[0], y[1], z],
        ])
    }

    fn mesh(triangles: Vec<NavTriangles>) -> NavMesh {
        let geometry = NavGeometry {
            triangles,
            ..Default::default()
        };
        NavMesh::bake_all(&geometry, BakeSettings::default())
    }

    /// Whether floors at two places hang together.
    fn joined(mesh: &NavMesh, a: Vec3, b: Vec3) -> bool {
        let at = |point| mesh.nearest(point, 1.0, &[]);
        let (Some(a), Some(b)) = (at(a), at(b)) else {
            return false;
        };
        let open = |node: usize| mesh.walkable[node];
        let mut seen = std::collections::HashSet::from([a]);
        let mut way = vec![a];
        while let Some(node) = way.pop() {
            for next in mesh.neighbours(node, &open).into_iter().flatten() {
                if seen.insert(next) {
                    way.push(next);
                }
            }
        }
        seen.contains(&b)
    }

    #[test]
    fn a_floor_of_triangles_is_like_one_of_a_box() {
        let settings = BakeSettings::default();
        let solid =
            NavSolid::transformed_box(Mat4::IDENTITY, Vec3::splat(-8.0), Vec3::new(8.0, 0.0, 8.0));
        let of_box = NavMesh::bake(&[solid], settings);
        let of_mesh = mesh(vec![floor([-8.0; 2], [8.0; 2], 0.0)]);
        assert!(of_box.walkable_count() > 1000);
        assert_eq!(of_box.walkable, of_mesh.walkable);
        // From below there is no floor.
        let turned = quad([
            [-8.0, 0.0, -8.0],
            [8.0, 0.0, -8.0],
            [8.0, 0.0, 8.0],
            [-8.0, 0.0, 8.0],
        ]);
        assert!(mesh(vec![turned]).is_empty());
    }

    #[test]
    fn thin_walls_part_floors_and_steps_and_gates_do_not() {
        let ground = || floor([-8.0; 2], [8.0; 2], 0.0);
        let (here, there) = (Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, 0.0, 4.0));
        // On a border of cells, on their middle and somewhere.
        for z in [0.0, 0.125, 0.07] {
            let whole = mesh(vec![ground(), wall([-8.0, 8.0], z, [0.0, 3.0])]);
            assert!(!joined(&whole, here, there), "a wall at {z}");
            let line = whole.line_clear(here, there, &[]);
            assert!(!line, "through the wall at {z}");
            let gate = mesh(vec![
                ground(),
                wall([-8.0, -1.0], z, [0.0, 3.0]),
                wall([1.0, 8.0], z, [0.0, 3.0]),
            ]);
            assert!(joined(&gate, here, there), "a gate at {z}");
            let curb = mesh(vec![ground(), wall([-8.0, 8.0], z, [0.0, 0.3])]);
            assert!(joined(&curb, here, there), "a curb at {z}");
            let above = mesh(vec![ground(), wall([-8.0, 8.0], z, [2.1, 4.0])]);
            assert!(joined(&above, here, there), "a beam at {z}");
        }
        // A low ceiling leaves no room to stand.
        let low = mesh(vec![ground(), floor([-8.0, -2.0], [8.0, 2.0], 1.5)]);
        assert!(!joined(&low, here, there));
    }

    #[test]
    fn an_area_is_baked_like_everything_and_the_rest_stays() {
        let settings = BakeSettings::default();
        let bake = |old: Option<&NavMesh>, triangles: Vec<NavTriangles>, area| {
            let geometry = NavGeometry {
                triangles,
                ..Default::default()
            };
            NavMesh::bake_area(old, &geometry, settings, area)
        };
        let ground = || floor([-10.0; 2], [10.0; 2], 0.0);
        let far = || wall([-9.0, 9.0], -6.0, [0.0, 3.0]);
        let near = || wall([-3.0, 3.0], 2.0, [0.0, 3.0]);
        let old = bake(None, vec![ground(), far()], None);
        let all = bake(None, vec![ground(), far(), near()], None);
        let area = Some((Vec3::new(-3.5, 0.0, 1.0), Vec3::new(3.5, 3.0, 3.0)));
        assert_eq!(bake(Some(&old), vec![ground(), far(), near()], area), all);
        assert_eq!(bake(Some(&all), vec![ground(), far()], area), old);
        // What changed elsewhere is not looked at.
        let elsewhere = Some((Vec3::splat(5.0), Vec3::splat(8.0)));
        assert_eq!(bake(Some(&old), vec![ground(), near()], elsewhere), old);
        // The floors grow by an area beyond the old ones.
        let annex = || floor([10.0, -2.0], [15.0, 2.0], 0.0);
        let area = Some((Vec3::new(9.0, 0.0, -3.0), Vec3::new(16.0, 1.0, 3.0)));
        let grown = bake(Some(&old), vec![ground(), far(), annex()], area);
        assert!(joined(&grown, Vec3::ZERO, Vec3::new(13.0, 0.0, 0.0)));
        let across = |mesh: &NavMesh| joined(mesh, Vec3::ZERO, Vec3::new(0.0, 0.0, -8.0));
        assert_eq!(across(&grown), across(&old));
        // Other agents need everything anew.
        let small = BakeSettings {
            radius: 0.2,
            ..settings
        };
        let geometry = NavGeometry {
            triangles: vec![ground()],
            ..Default::default()
        };
        let anew = NavMesh::bake_area(Some(&old), &geometry, small, area);
        assert_eq!(anew, NavMesh::bake_all(&geometry, small));
    }
}
