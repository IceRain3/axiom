//! Unity's navigation for scene objects: **NavMesh Agent**, **NavMesh
//! Obstacle** and **Off Mesh Link**. When a game starts, the static scene
//! (static colliders and the boxes of meshes) is baked into a walkable
//! heightfield for the largest agent: a grid of cells, each with up to
//! [`MAX_LAYERS`] floors where an agent stands upright, steps between
//! neighbours no higher than its step height, on slopes up to its limit
//! and at least its radius from edges and walls. Agents find paths with A*
//! over the floors and the links, smooth them, steer with acceleration and
//! braking, avoid each other and non-carving obstacles, and carry their
//! objects. Carving obstacles block the floors they cover. All of it is
//! plain arithmetic on the fixed step, without JSON.
mod rebuild;
pub use rebuild::{NavGeometry, NavTriangles, Triangles};

use axiom_core::{Error, Result};
use glam::{Mat4, Quat, Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Agents, obstacles and links per scene (each).
pub const MAX_NAV_COMPONENTS: usize = 1024;
/// Floors per grid cell.
pub const MAX_LAYERS: usize = 4;
/// Cells per side of the baked grid.
pub const MAX_GRID: usize = 400;
/// Nodes A* may expand for one path.
const MAX_EXPANSIONS: usize = 200_000;
/// Paths that are searched side by side.
const AT_ONCE: usize = 8;
/// Nodes after which the searches of one step stop; the other agents get
/// their paths in the next steps.
const STEP_EXPANSIONS: usize = 10_000;

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

fn finite(values: &[f32]) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && value.abs() <= 1e6)
}

// ------------------------------------------------------------- settings

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavMeshAgentSettings {
    /// Metres per second.
    pub speed: f32,
    /// Degrees per second.
    pub angular_speed: f32,
    /// Metres per second squared (speeding up and braking).
    pub acceleration: f32,
    /// Stop this far from the destination.
    pub stopping_distance: f32,
    /// Slow down before the destination.
    pub auto_braking: bool,
    pub radius: f32,
    pub height: f32,
    /// Height of the object's origin above the floor.
    pub base_offset: f32,
    pub obstacle_avoidance: bool,
    /// 0 (most important) … 99: agents give way to more important ones.
    pub avoidance_priority: u32,
    /// Cross Off Mesh Links on the way (else paths avoid them).
    pub auto_traverse_off_mesh_link: bool,
    /// Steepest walkable slope, degrees (baking).
    pub max_slope: f32,
    /// Highest step climbed, metres (baking).
    pub step_height: f32,
    /// Follow this object (no script needed).
    pub target: Option<u32>,
}

impl Default for NavMeshAgentSettings {
    fn default() -> Self {
        Self {
            speed: 3.5,
            angular_speed: 120.0,
            acceleration: 8.0,
            stopping_distance: 0.0,
            auto_braking: true,
            radius: 0.5,
            height: 2.0,
            base_offset: 0.0,
            obstacle_avoidance: true,
            avoidance_priority: 50,
            auto_traverse_off_mesh_link: true,
            max_slope: 45.0,
            step_height: 0.4,
            target: None,
        }
    }
}

impl NavMeshAgentSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.0..=100.0).contains(&self.speed)
                && (0.0..=10_000.0).contains(&self.angular_speed)
                && (0.0..=1000.0).contains(&self.acceleration)
                && (0.0..=1000.0).contains(&self.stopping_distance)
                && (0.05..=10.0).contains(&self.radius)
                && (0.1..=20.0).contains(&self.height)
                && finite(&[self.base_offset])
                && self.base_offset.abs() <= 100.0
                && self.avoidance_priority <= 99
                && (0.0..=60.0).contains(&self.max_slope)
                && (0.0..=5.0).contains(&self.step_height),
            "NavMesh Agent",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObstacleShape {
    #[default]
    Box,
    Capsule,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavMeshObstacleSettings {
    pub shape: ObstacleShape,
    /// In the object's space.
    pub center: [f32; 3],
    /// Box size in the object's space.
    pub size: [f32; 3],
    /// Capsule radius and height.
    pub radius: f32,
    pub height: f32,
    /// Cut a hole in the floors (agents plan around it).
    pub carve: bool,
    /// Carve again after moving this far.
    pub move_threshold: f32,
    /// Seconds still before it carves (with `carve_only_stationary`).
    pub time_to_stationary: f32,
    pub carve_only_stationary: bool,
}

impl Default for NavMeshObstacleSettings {
    fn default() -> Self {
        Self {
            shape: ObstacleShape::Box,
            center: [0.0; 3],
            size: [1.0; 3],
            radius: 0.5,
            height: 2.0,
            carve: false,
            move_threshold: 0.1,
            time_to_stationary: 0.5,
            carve_only_stationary: true,
        }
    }
}

impl NavMeshObstacleSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            finite(&self.center)
                && self.size.iter().all(|v| (0.0..=1000.0).contains(v))
                && (0.0..=1000.0).contains(&self.radius)
                && (0.0..=1000.0).contains(&self.height)
                && (0.0..=100.0).contains(&self.move_threshold)
                && (0.0..=100.0).contains(&self.time_to_stationary),
            "NavMesh Obstacle",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OffMeshLinkSettings {
    /// Objects at the two ends.
    pub start: Option<u32>,
    pub end: Option<u32>,
    /// Path cost of crossing (negative: its length).
    pub cost_override: f32,
    pub bidirectional: bool,
    pub activated: bool,
    /// Follow the ends when they move.
    pub auto_update_positions: bool,
}

impl Default for OffMeshLinkSettings {
    fn default() -> Self {
        Self {
            start: None,
            end: None,
            cost_override: -1.0,
            bidirectional: true,
            activated: true,
            auto_update_positions: false,
        }
    }
}

impl OffMeshLinkSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.cost_override.is_finite() && self.cost_override <= 100_000.0,
            "Off Mesh Link",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NavComponentKind {
    NavMeshAgent,
    NavMeshObstacle,
    OffMeshLink,
}

impl NavComponentKind {
    pub const ALL: [Self; 3] = [Self::NavMeshAgent, Self::NavMeshObstacle, Self::OffMeshLink];

    pub fn name(self) -> &'static str {
        match self {
            Self::NavMeshAgent => "nav_mesh_agent",
            Self::NavMeshObstacle => "nav_mesh_obstacle",
            Self::OffMeshLink => "off_mesh_link",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::NavMeshAgent => "NavMesh Agent",
            Self::NavMeshObstacle => "NavMesh Obstacle",
            Self::OffMeshLink => "Off Mesh Link",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NavComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<u32, NavMeshAgentSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub obstacles: BTreeMap<u32, NavMeshObstacleSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<u32, OffMeshLinkSettings>,
}

impl NavComponents {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.obstacles.is_empty() && self.links.is_empty()
    }

    pub fn objects(&self) -> BTreeSet<u32> {
        self.agents
            .keys()
            .chain(self.obstacles.keys())
            .chain(self.links.keys())
            .copied()
            .collect()
    }

    pub fn has(&self, id: u32, kind: NavComponentKind) -> bool {
        match kind {
            NavComponentKind::NavMeshAgent => self.agents.contains_key(&id),
            NavComponentKind::NavMeshObstacle => self.obstacles.contains_key(&id),
            NavComponentKind::OffMeshLink => self.links.contains_key(&id),
        }
    }

    pub fn kinds(&self, id: u32) -> Vec<NavComponentKind> {
        NavComponentKind::ALL
            .into_iter()
            .filter(|kind| self.has(id, *kind))
            .collect()
    }

    /// The settings of a component as JSON (null without it).
    pub fn get(&self, id: u32, kind: NavComponentKind) -> Value {
        let value = match kind {
            NavComponentKind::NavMeshAgent => self.agents.get(&id).map(serde_json::to_value),
            NavComponentKind::NavMeshObstacle => self.obstacles.get(&id).map(serde_json::to_value),
            NavComponentKind::OffMeshLink => self.links.get(&id).map(serde_json::to_value),
        };
        value.and_then(|value| value.ok()).unwrap_or(Value::Null)
    }

    /// Add (`Some(None)`: defaults), replace (`Some(Some(settings))`) or
    /// remove (`None`) a component.
    pub fn set(
        &mut self,
        id: u32,
        kind: NavComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<()> {
        fn parse<T: serde::de::DeserializeOwned + Default>(value: Option<Value>) -> Result<T> {
            match value {
                None => Ok(T::default()),
                Some(value) => {
                    serde_json::from_value(value).map_err(|error| Error(error.to_string()))
                }
            }
        }
        macro_rules! apply {
            ($map:ident) => {
                match settings {
                    None => {
                        self.$map
                            .remove(&id)
                            .ok_or_else(|| Error(format!("the object has no {}", kind.title())))?;
                    }
                    Some(value) => {
                        self.$map.insert(id, parse(value)?);
                    }
                }
            };
        }
        match kind {
            NavComponentKind::NavMeshAgent => apply!(agents),
            NavComponentKind::NavMeshObstacle => apply!(obstacles),
            NavComponentKind::OffMeshLink => apply!(links),
        }
        Ok(())
    }

    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        let count =
            |title: &str, count: usize| crate::limits::check(title, MAX_NAV_COMPONENTS, count);
        use crate::limits::of_the_scene;
        count("NavMesh Agents", of_the_scene(self.agents.keys()))?;
        count("NavMesh Obstacles", of_the_scene(self.obstacles.keys()))?;
        count("Off Mesh Links", of_the_scene(self.links.keys()))?;
        if self.objects().into_iter().any(|id| !known(id)) {
            return Err(Error("navigation component on an unknown object".into()));
        }
        for agent in self.agents.values() {
            agent.validate()?;
            if agent.target.is_some_and(|target| !known(target)) {
                return Err(Error("a NavMesh Agent follows an unknown object".into()));
            }
        }
        for obstacle in self.obstacles.values() {
            obstacle.validate()?;
        }
        for link in self.links.values() {
            link.validate()?;
            if [link.start, link.end]
                .into_iter()
                .flatten()
                .any(|end| !known(end))
            {
                return Err(Error("an Off Mesh Link ends at an unknown object".into()));
            }
        }
        Ok(())
    }

    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.agents.retain(|id, _| keep(*id));
        self.obstacles.retain(|id, _| keep(*id));
        self.links.retain(|id, _| keep(*id));
        for agent in self.agents.values_mut() {
            agent.target = agent.target.filter(|target| keep(*target));
        }
        for link in self.links.values_mut() {
            link.start = link.start.filter(|end| keep(*end));
            link.end = link.end.filter(|end| keep(*end));
        }
    }

    /// Copy the components of `source` in `from` to `target`; references
    /// to other objects go through `map` (kept when it gives no number).
    pub fn copy_object(
        &mut self,
        from: &Self,
        source: u32,
        target: u32,
        map: &dyn Fn(u32) -> Option<u32>,
    ) {
        let remap = |id: Option<u32>| id.map(|id| map(id).unwrap_or(id));
        if let Some(agent) = from.agents.get(&source) {
            let mut agent = *agent;
            agent.target = remap(agent.target);
            self.agents.insert(target, agent);
        }
        if let Some(obstacle) = from.obstacles.get(&source) {
            self.obstacles.insert(target, *obstacle);
        }
        if let Some(link) = from.links.get(&source) {
            let mut link = *link;
            link.start = remap(link.start);
            link.end = remap(link.end);
            self.links.insert(target, link);
        }
    }

    /// Renumber objects; components `map` gives no number are dropped,
    /// references it gives no number are kept as they are.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> Self {
        let mut out = Self::default();
        for old in self.objects() {
            if let Some(new) = map(old) {
                out.copy_object(self, old, new, &map);
            }
        }
        out
    }
}

// ------------------------------------------------------------- geometry

/// Static scene geometry the floors are baked from.
#[derive(Debug, Clone, PartialEq)]
pub enum NavSolid {
    /// An oriented box: centre and the three half-axes (each a vector as
    /// long as the half-size along it).
    Box {
        center: Vec3,
        axes: [Vec3; 3],
    },
    Sphere {
        center: Vec3,
        radius: f32,
    },
    /// A terrain: `n`×`n` local heights over `size` (x, z) from the local
    /// origin, placed by `world` (translation, scale, turn about Y).
    Heightfield {
        world: Mat4,
        size: [f32; 2],
        n: usize,
        heights: std::sync::Arc<Vec<f32>>,
    },
}

impl NavSolid {
    /// The box `min`..`max` of an object's space placed by `world`.
    pub fn transformed_box(world: Mat4, min: Vec3, max: Vec3) -> Self {
        let center = world.transform_point3((min + max) * 0.5);
        let half = (max - min) * 0.5;
        Self::Box {
            center,
            axes: [
                world.x_axis.truncate() * half.x,
                world.y_axis.truncate() * half.y,
                world.z_axis.truncate() * half.z,
            ],
        }
    }

    /// The solid where a movement of its object has brought it.
    pub fn moved(&self, by: Mat4) -> Self {
        match self {
            Self::Box { center, axes } => Self::Box {
                center: by.transform_point3(*center),
                axes: axes.map(|axis| by.transform_vector3(axis)),
            },
            Self::Sphere { center, radius } => Self::Sphere {
                center: by.transform_point3(*center),
                radius: radius * by.x_axis.truncate().length(),
            },
            Self::Heightfield {
                world,
                size,
                n,
                heights,
            } => Self::Heightfield {
                world: by * *world,
                size: *size,
                n: *n,
                heights: heights.clone(),
            },
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::Box { center, axes } => {
                center.is_finite()
                    && center.abs().max_element() < 1e5
                    && axes
                        .iter()
                        .all(|axis| axis.is_finite() && axis.length() < 1e4)
            }
            Self::Sphere { center, radius } => {
                center.is_finite()
                    && center.abs().max_element() < 1e5
                    && radius.is_finite()
                    && (0.0..1e4).contains(radius)
            }
            Self::Heightfield {
                world,
                size,
                n,
                heights,
            } => {
                world.is_finite()
                    && world.inverse().is_finite()
                    && *n >= 2
                    && heights.len() == n * n
                    && heights.iter().all(|h| h.is_finite())
                    && size.iter().all(|s| (0.01..1e4).contains(s))
            }
        }
    }

    /// The x/z extent: (min, max).
    fn footprint(&self) -> (Vec2, Vec2) {
        match self {
            Self::Box { center, axes } => {
                let extent = Vec2::new(
                    axes.iter().map(|axis| axis.x.abs()).sum(),
                    axes.iter().map(|axis| axis.z.abs()).sum(),
                );
                let middle = Vec2::new(center.x, center.z);
                (middle - extent, middle + extent)
            }
            Self::Sphere { center, radius } => {
                let middle = Vec2::new(center.x, center.z);
                (middle - Vec2::splat(*radius), middle + Vec2::splat(*radius))
            }
            Self::Heightfield { world, size, .. } => {
                let mut low = Vec2::splat(f32::INFINITY);
                let mut high = Vec2::splat(f32::NEG_INFINITY);
                for (x, z) in [
                    (0.0, 0.0),
                    (size[0], 0.0),
                    (0.0, size[1]),
                    (size[0], size[1]),
                ] {
                    let point = world.transform_point3(Vec3::new(x, 0.0, z));
                    low = low.min(Vec2::new(point.x, point.z));
                    high = high.max(Vec2::new(point.x, point.z));
                }
                (low, high)
            }
        }
    }

    /// Where the vertical line through `(x, z)` is inside: (bottom, top,
    /// the top surface normal's y).
    fn column(&self, x: f32, z: f32) -> Option<(f32, f32, f32)> {
        match self {
            Self::Box { center, axes } => {
                let offset = Vec3::new(x - center.x, -center.y, z - center.z);
                let (mut low, mut high) = (f32::NEG_INFINITY, f32::INFINITY);
                let mut top_normal = 1.0;
                for axis in axes {
                    let length = axis.length_squared();
                    if length < 1e-12 {
                        return None;
                    }
                    let a = offset.dot(*axis) / length;
                    let b = axis.y / length;
                    if b.abs() < 1e-9 {
                        if a.abs() > 1.0 {
                            return None;
                        }
                        continue;
                    }
                    let (t0, t1) = ((-1.0 - a) / b, (1.0 - a) / b);
                    let (t0, t1) = if t0 < t1 { (t0, t1) } else { (t1, t0) };
                    low = low.max(t0);
                    if t1 < high {
                        high = t1;
                        top_normal = axis.y.abs() / length.sqrt();
                    }
                }
                (low <= high && low.is_finite() && high.is_finite())
                    .then_some((low, high, top_normal))
            }
            Self::Sphere { center, radius } => {
                let d = Vec2::new(x - center.x, z - center.z).length_squared();
                let r = radius * radius;
                (d < r).then(|| {
                    let h = (r - d).sqrt();
                    (center.y - h, center.y + h, h / radius.max(1e-6))
                })
            }
            Self::Heightfield {
                world,
                size,
                n,
                heights,
            } => {
                let inverse = world.inverse();
                let local = inverse.transform_point3(Vec3::new(x, 0.0, z));
                let (u, v) = (local.x / size[0], local.z / size[1]);
                if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                    return None;
                }
                let n = *n;
                let last = (n - 1) as f32;
                let at = |i: usize, j: usize| heights[j.min(n - 1) * n + i.min(n - 1)];
                let (fx, fz) = (u * last, v * last);
                let (i, j) = (fx.floor() as usize, fz.floor() as usize);
                let (tx, tz) = (fx - i as f32, fz - j as f32);
                let top = at(i, j) * (1.0 - tx) + at(i + 1, j) * tx;
                let bottom = at(i, j + 1) * (1.0 - tx) + at(i + 1, j + 1) * tx;
                let height = top * (1.0 - tz) + bottom * tz;
                let dx = (at(i + 1, j) - at(i, j)) / (size[0] / last);
                let dz = (at(i, j + 1) - at(i, j)) / (size[1] / last);
                let normal = inverse
                    .transpose()
                    .transform_vector3(Vec3::new(-dx, 1.0, -dz))
                    .normalize_or_zero();
                let surface = world
                    .transform_point3(Vec3::new(local.x, height, local.z))
                    .y;
                let lowest = heights.iter().copied().fold(f32::INFINITY, f32::min);
                let floor = world
                    .transform_point3(Vec3::new(local.x, lowest - 1.0, local.z))
                    .y;
                Some((floor.min(surface - 0.1), surface, normal.y))
            }
        }
    }
}

/// What the floors are baked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BakeSettings {
    pub radius: f32,
    pub height: f32,
    pub max_slope: f32,
    pub step_height: f32,
}

impl Default for BakeSettings {
    /// Unity's Humanoid agent type.
    fn default() -> Self {
        Self {
            radius: 0.5,
            height: 2.0,
            max_slope: 45.0,
            step_height: 0.4,
        }
    }
}

impl BakeSettings {
    /// The largest of the agents' sizes (the defaults without agents).
    pub fn for_agents<'a>(agents: impl IntoIterator<Item = &'a NavMeshAgentSettings>) -> Self {
        let mut out: Option<Self> = None;
        for agent in agents {
            let next = Self {
                radius: agent.radius,
                height: agent.height,
                max_slope: agent.max_slope,
                step_height: agent.step_height,
            };
            out = Some(match out {
                None => next,
                Some(current) => Self {
                    radius: current.radius.max(next.radius),
                    height: current.height.max(next.height),
                    max_slope: current.max_slope.max(next.max_slope),
                    step_height: current.step_height.max(next.step_height),
                },
            });
        }
        out.unwrap_or_default()
    }
}

/// The baked floors: a grid of cells over the scene, each with its floor
/// nodes (heights), walkable after shrinking by the agent radius.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavMesh {
    origin: Vec2,
    cell: f32,
    size: [usize; 2],
    /// Node range of each cell: `starts[c]..starts[c + 1]`.
    starts: Vec<u32>,
    heights: Vec<f32>,
    cells: Vec<u32>,
    walkable: Vec<bool>,
    /// Sides of nodes a wall of triangles stands at (`rebuild::side`);
    /// empty when there are none.
    closed: Vec<u8>,
    step: f32,
    baked_for: Option<BakeSettings>,
}

const DIRECTIONS: [(i32, i32); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

impl NavMesh {
    /// Bake the floors of `solids` for `settings`.
    pub fn bake(solids: &[NavSolid], settings: BakeSettings) -> Self {
        let geometry = NavGeometry {
            solids: solids.to_vec(),
            ..Default::default()
        };
        Self::bake_all(&geometry, settings)
    }

    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// The same floors somewhere else.
    pub fn shift(&mut self, by: Vec3) {
        self.origin += Vec2::new(by.x, by.z);
        for height in &mut self.heights {
            *height += by.y;
        }
    }

    pub fn cell_size(&self) -> f32 {
        self.cell
    }

    /// Walkable floor nodes.
    pub fn walkable_count(&self) -> usize {
        self.walkable.iter().filter(|walkable| **walkable).count()
    }

    pub fn position(&self, node: usize) -> Vec3 {
        let cell = self.cells[node] as usize;
        let (i, j) = (cell % self.size[0], cell / self.size[0]);
        Vec3::new(
            self.origin.x + (i as f32 + 0.5) * self.cell,
            self.heights[node],
            self.origin.y + (j as f32 + 0.5) * self.cell,
        )
    }

    fn cell_of(&self, x: f32, z: f32) -> Option<(usize, usize)> {
        let i = ((x - self.origin.x) / self.cell).floor();
        let j = ((z - self.origin.y) / self.cell).floor();
        (i >= 0.0 && j >= 0.0 && (i as usize) < self.size[0] && (j as usize) < self.size[1])
            .then_some((i as usize, j as usize))
    }

    fn nodes_of(&self, i: usize, j: usize) -> std::ops::Range<usize> {
        let cell = j * self.size[0] + i;
        self.starts[cell] as usize..self.starts[cell + 1] as usize
    }

    /// The node of the neighbouring cell `(dx, dz)` reachable from `node`
    /// (within the step height; diagonals need both sides open).
    fn neighbour(
        &self,
        node: usize,
        dx: i32,
        dz: i32,
        open: &dyn Fn(usize) -> bool,
    ) -> Option<usize> {
        let step = |dx: i32, dz: i32| self.beside(node, dx, dz, open);
        if dx != 0 && dz != 0 && (step(dx, 0).is_none() || step(0, dz).is_none()) {
            return None;
        }
        step(dx, dz)
    }

    /// The floor of the neighbouring cell `(dx, dz)` within the step height.
    fn beside(
        &self,
        node: usize,
        dx: i32,
        dz: i32,
        open: &(impl Fn(usize) -> bool + ?Sized),
    ) -> Option<usize> {
        let cell = self.cells[node] as usize;
        let (i, j) = ((cell % self.size[0]) as i32, (cell / self.size[0]) as i32);
        let (ni, nj) = (i + dx, j + dz);
        if ni < 0 || nj < 0 || ni as usize >= self.size[0] || nj as usize >= self.size[1] {
            return None;
        }
        let height = self.heights[node];
        // A wall between them; past a corner none may stand on either way.
        let closed = |node: usize, dx: i32, dz: i32| {
            let sides = rebuild::side(dx, 0) | rebuild::side(0, dz);
            self.closed
                .get(node)
                .is_some_and(|closed| closed & sides != 0)
        };
        if closed(node, dx, dz) {
            return None;
        }
        self.nodes_of(ni as usize, nj as usize)
            .filter(|&other| {
                open(other)
                    && (self.heights[other] - height).abs() <= self.step
                    && !closed(other, -dx, -dz)
            })
            .min_by(|a, b| {
                (self.heights[*a] - height)
                    .abs()
                    .total_cmp(&(self.heights[*b] - height).abs())
            })
    }

    /// Every neighbour of `node`, in the order of [`DIRECTIONS`].
    fn neighbours(
        &self,
        node: usize,
        open: &(impl Fn(usize) -> bool + ?Sized),
    ) -> [Option<usize>; 8] {
        let mut out = [None; 8];
        for (slot, &(dx, dz)) in out.iter_mut().zip(&DIRECTIONS[..4]) {
            *slot = self.beside(node, dx, dz, open);
        }
        for index in 4..8 {
            let (dx, dz) = DIRECTIONS[index];
            // The straight neighbours on both sides of the diagonal.
            let sides = [usize::from(dx < 0), 2 + usize::from(dz < 0)];
            if sides.iter().all(|side| out[*side].is_some()) {
                out[index] = self.beside(node, dx, dz, open);
            }
        }
        out
    }

    /// Remove nodes closer than `radius` to an edge or a wall.
    fn erode(&mut self, radius: f32) {
        let count = self.heights.len();
        let all = |_: usize| true;
        let mut distance = vec![f32::INFINITY; count];
        let mut queue = std::collections::VecDeque::new();
        for (node, slot) in distance.iter_mut().enumerate() {
            if DIRECTIONS[..4]
                .iter()
                .any(|&(dx, dz)| self.neighbour(node, dx, dz, &all).is_none())
            {
                *slot = 0.0;
                queue.push_back(node);
            }
        }
        // Breadth-first distance in cells from the border (good enough for
        // a radius of a few cells).
        let limit = radius / self.cell;
        while let Some(node) = queue.pop_front() {
            if distance[node] > limit {
                continue;
            }
            for &(dx, dz) in &DIRECTIONS {
                if let Some(next) = self.neighbour(node, dx, dz, &all) {
                    let cost = if dx != 0 && dz != 0 { 1.414 } else { 1.0 };
                    let candidate = distance[node] + cost;
                    if candidate < distance[next] {
                        distance[next] = candidate;
                        queue.push_back(next);
                    }
                }
            }
        }
        for (walkable, distance) in self.walkable.iter_mut().zip(&distance) {
            // A node's centre is half a cell in from its border side.
            *walkable = (distance + 0.5) * self.cell >= radius - 1e-4;
        }
    }

    /// The walkable node nearest to `point` within `range` metres (not
    /// `blocked`).
    pub fn nearest(&self, point: Vec3, range: f32, blocked: &[bool]) -> Option<usize> {
        if self.is_empty() || !point.is_finite() {
            return None;
        }
        let reach = (range / self.cell).ceil() as i32 + 1;
        let i = ((point.x - self.origin.x) / self.cell).floor() as i32;
        let j = ((point.z - self.origin.y) / self.cell).floor() as i32;
        let mut best: Option<(f32, usize)> = None;
        for nj in (j - reach).max(0)..=(j + reach).min(self.size[1] as i32 - 1) {
            for ni in (i - reach).max(0)..=(i + reach).min(self.size[0] as i32 - 1) {
                for node in self.nodes_of(ni as usize, nj as usize) {
                    if !self.walkable[node] || blocked.get(node).copied().unwrap_or(false) {
                        continue;
                    }
                    let delta = self.position(node) - point;
                    // Floors below count nearer than floors above.
                    let vertical = if delta.y > 0.0 {
                        delta.y * 2.0
                    } else {
                        -delta.y
                    };
                    let distance = (delta.x * delta.x + delta.z * delta.z).sqrt() + vertical;
                    if distance <= range && best.is_none_or(|(d, _)| distance < d) {
                        best = Some((distance, node));
                    }
                }
            }
        }
        best.map(|(_, node)| node)
    }

    /// `point` on the floor of `node`, or that floor's own place when the
    /// point is beyond it: too near an edge or a wall to walk there.
    fn reachable(&self, node: usize, point: Vec3) -> Vec3 {
        let floor = self.position(node);
        let away = (point - floor).abs();
        if away.x.max(away.z) <= self.cell * 0.5 {
            Vec3::new(point.x, floor.y, point.z)
        } else {
            floor
        }
    }

    /// The floor under `point` connected to the floor at `height`.
    fn floor_at(&self, point: Vec2, height: f32, blocked: &[bool]) -> Option<usize> {
        let (i, j) = self.cell_of(point.x, point.y)?;
        self.nodes_of(i, j)
            .filter(|&node| {
                self.walkable[node]
                    && !blocked.get(node).copied().unwrap_or(false)
                    && (self.heights[node] - height).abs() <= self.step + 1e-3
            })
            .min_by(|a, b| {
                (self.heights[*a] - height)
                    .abs()
                    .total_cmp(&(self.heights[*b] - height).abs())
            })
    }

    /// Whether a straight walk from `a` to `b` stays on connected floors.
    fn line_clear(&self, a: Vec3, b: Vec3, blocked: &[bool]) -> bool {
        let delta = Vec2::new(b.x - a.x, b.z - a.z);
        let samples = ((delta.length() / (self.cell * 0.5)).ceil() as usize).max(1);
        let mut height = a.y;
        let mut last = None;
        for k in 1..=samples {
            let t = k as f32 / samples as f32;
            let point = Vec2::new(a.x, a.z) + delta * t;
            match self.floor_at(point, height, blocked) {
                Some(node) => {
                    // With thin walls about, the way between the cells
                    // counts too.
                    if let Some(last) = last.filter(|last| !self.closed.is_empty() && *last != node)
                    {
                        if !self.beside_each_other(last, node, blocked) {
                            return false;
                        }
                    }
                    last = Some(node);
                    height = self.heights[node];
                }
                None => return false,
            }
        }
        (height - b.y).abs() <= self.step + 1e-3
    }

    fn beside_each_other(&self, a: usize, b: usize, blocked: &[bool]) -> bool {
        let place = |node: usize| {
            let cell = self.cells[node] as usize;
            ((cell % self.size[0]) as i32, (cell / self.size[0]) as i32)
        };
        let ((ai, aj), (bi, bj)) = (place(a), place(b));
        let open =
            |node: usize| self.walkable[node] && !blocked.get(node).copied().unwrap_or(false);
        self.neighbour(a, bi - ai, bj - aj, &open) == Some(b)
    }

    /// Lines along the outer edges of the walkable floors (editor drawing),
    /// at most `limit`.
    pub fn edges(&self, limit: usize) -> Vec<[Vec3; 2]> {
        // Sides of cells by line (along which axis, its place across, the
        // height) and place along it, all in steps of half a cell.
        let mut sides: BTreeMap<(bool, usize, u32, usize), [Vec3; 2]> = BTreeMap::new();
        let open = |node: usize| self.walkable[node];
        for node in 0..self.heights.len() {
            if !self.walkable[node] {
                continue;
            }
            let center = self.position(node);
            let half = self.cell * 0.5;
            let cell = self.cells[node] as usize;
            let (i, j) = (cell % self.size[0], cell / self.size[0]);
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                if self.neighbour(node, dx, dz, &open).is_some() {
                    continue;
                }
                let across = if dx != 0 { i } else { j } + usize::from(dx + dz > 0);
                let along = if dx != 0 { j } else { i };
                let (dx, dz) = (dx as f32, dz as f32);
                let side = Vec3::new(center.x + dx * half, center.y, center.z + dz * half);
                let reach = Vec3::new(dz.abs() * half, 0.0, dx.abs() * half);
                sides.insert(
                    (dx != 0.0, across, center.y.to_bits(), along),
                    [side - reach, side + reach],
                );
            }
        }
        // Neighbours on one line are one edge.
        let mut out: Vec<[Vec3; 2]> = Vec::new();
        let mut last = None;
        for ((axis, across, height, along), [from, to]) in sides {
            let next = Some((axis, across, height, along));
            if last == next {
                if let Some(edge) = out.last_mut() {
                    edge[1] = to;
                }
            } else {
                if out.len() >= limit {
                    break;
                }
                out.push([from, to]);
            }
            last = Some((axis, across, height, along + 1));
        }
        out
    }
}

// ------------------------------------------------------------- paths

/// A point of a path; `link` is the Off Mesh Link crossed to reach it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathPoint {
    pub position: Vec3,
    pub link: Option<usize>,
}

/// An Off Mesh Link as path finding sees it.
#[derive(Debug, Clone, Copy)]
struct LinkEdge {
    from: usize,
    to: usize,
    start: Vec3,
    end: Vec3,
    cost: f32,
    bidirectional: bool,
}

#[derive(PartialEq)]
struct Open(f32, usize);

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

/// What a path search remembers about every floor node, kept between
/// searches: a mark tells which entries belong to the current one.
#[derive(Default)]
struct Search {
    mark: u32,
    nodes: Vec<Reached>,
    heap: BinaryHeap<Open>,
    /// Nodes searched in this step.
    expanded: usize,
}

#[derive(Clone, Copy, Default)]
struct Reached {
    mark: u32,
    cost: f32,
    /// The node before, and the link crossed from it; `NONE` for neither.
    from: u32,
    link: u32,
}

const NONE: u32 = u32::MAX;

fn number(node: Option<usize>) -> u32 {
    node.map_or(NONE, |node| node as u32)
}

/// The floors beside each in the order of [`DIRECTIONS`], [`NONE`] where there
/// is none: what a search asks for most.
#[derive(Debug)]
struct Ways(Vec<[u32; 8]>);

thread_local! {
    /// Room for the searches of this thread.
    static SEARCH: std::cell::RefCell<Search> = std::cell::RefCell::default();
}

impl Search {
    fn begin(&mut self, count: usize) {
        self.heap.clear();
        if self.nodes.len() != count || self.mark == u32::MAX {
            self.nodes.clear();
            self.nodes.resize(count, Reached::default());
            self.mark = 0;
        }
        self.mark += 1;
    }

    fn cost(&self, node: usize) -> f32 {
        let reached = &self.nodes[node];
        if reached.mark == self.mark {
            reached.cost
        } else {
            f32::INFINITY
        }
    }

    fn reach(&mut self, node: usize, cost: f32, came: Option<(usize, Option<usize>)>) {
        self.nodes[node] = Reached {
            mark: self.mark,
            cost,
            from: came.map_or(NONE, |(from, _)| from as u32),
            link: came
                .and_then(|(_, link)| link)
                .map_or(NONE, |link| link as u32),
        };
    }

    fn came(&self, node: usize) -> Option<(usize, Option<usize>)> {
        let reached = &self.nodes[node];
        (reached.mark == self.mark && reached.from != NONE).then(|| {
            let link = (reached.link != NONE).then_some(reached.link as usize);
            (reached.from as usize, link)
        })
    }
}

impl NavMesh {
    /// A* from `start` to `goal` over walkable, unblocked floors and the
    /// links; without a full path, the path to the node nearest the goal.
    fn find_path(
        &self,
        search: &mut Search,
        start: usize,
        goal: usize,
        links: &[LinkEdge],
        (blocked, known): (&[bool], Option<&Ways>),
    ) -> Option<Vec<(usize, Option<usize>)>> {
        let open_node =
            |node: usize| self.walkable[node] && !blocked.get(node).copied().unwrap_or(false);
        if !open_node(start) {
            return None;
        }
        let target = self.position(goal);
        // How far a place is, and the least that is left to go from there:
        // over cells one goes straight or aslant. The nearer the guess the
        // fewer cells are looked at.
        let left = |place: Vec3| {
            let off = place - target;
            let (x, z) = (off.x.abs(), off.z.abs());
            let steps = x.max(z) + (std::f32::consts::SQRT_2 - 1.0) * x.min(z);
            let away = off.length();
            // A hair more than that: of many ways as long as each other over
            // cells one is followed to its end, not all of them abreast.
            (away, steps.max(away) * 1.002)
        };
        search.begin(self.heights.len());
        search.reach(start, 0.0, None);
        let (away, guess) = left(self.position(start));
        search.heap.push(Open(guess, start));
        let mut best = (away, start);
        let mut expanded = 0;
        while let Some(Open(estimate, node)) = search.heap.pop() {
            if node == goal {
                best = (0.0, goal);
                break;
            }
            let here = search.cost(node);
            let position = self.position(node);
            // A shorter way here was found and searched on already.
            // What is left was worked out from beside it: by a hair other.
            if estimate > here + left(position).1 + 1e-3 {
                continue;
            }
            expanded += 1;
            if expanded > MAX_EXPANSIONS {
                break;
            }
            let mut push = |next: usize, place: Vec3, step: f32, link: Option<usize>| {
                let candidate = here + step;
                if candidate < search.cost(next) {
                    search.reach(next, candidate, Some((node, link)));
                    let (away, guess) = left(place);
                    if away < best.0 {
                        best = (away, next);
                    }
                    search.heap.push(Open(candidate + guess, next));
                }
            };
            let beside = match known {
                Some(known) => known.0[node],
                None => self.neighbours(node, &open_node).map(number),
            };
            for (next, (dx, dz)) in beside.into_iter().zip(DIRECTIONS) {
                if next != NONE {
                    let next = next as usize;
                    let place = Vec3::new(
                        position.x + dx as f32 * self.cell,
                        self.heights[next],
                        position.z + dz as f32 * self.cell,
                    );
                    push(next, place, position.distance(place), None);
                }
            }
            for (index, link) in links.iter().enumerate() {
                if link.from == node && open_node(link.to) {
                    push(link.to, self.position(link.to), link.cost, Some(index));
                } else if link.bidirectional && link.to == node && open_node(link.from) {
                    push(link.from, self.position(link.from), link.cost, Some(index));
                }
            }
        }
        search.expanded += expanded;
        // Back from the end; each entry's link is the one crossed to reach it.
        let mut path = Vec::new();
        let mut current = best.1;
        loop {
            let came = search.came(current);
            path.push((current, came.and_then(|(_, link)| link)));
            match came {
                Some((previous, _)) if path.len() <= self.heights.len() => current = previous,
                Some(_) => return None,
                None => break,
            }
        }
        path.reverse();
        Some(path)
    }

    /// Path points from `from` to `to` (positions on the floors), smoothed;
    /// `None` when there is no floor near either end.
    fn path(
        &self,
        search: &mut Search,
        from: Vec3,
        to: Vec3,
        links: &[LinkEdge],
        (blocked, known): (&[bool], Option<&Ways>),
    ) -> Option<Vec<PathPoint>> {
        let start = self.nearest(from, 1.0 + self.cell, blocked)?;
        let goal = self.nearest(to, 3.0, blocked)?;
        let nodes = self.find_path(search, start, goal, links, (blocked, known))?;
        let mut points: Vec<PathPoint> = Vec::with_capacity(nodes.len() + 1);
        points.push(PathPoint {
            position: Vec3::new(from.x, self.heights[start], from.z),
            link: None,
        });
        for (index, &(node, link)) in nodes.iter().enumerate().skip(1) {
            match link {
                Some(link_index) => {
                    let edge = &links[link_index];
                    let previous = nodes[index - 1].0;
                    let (enter, exit) = if edge.from == previous {
                        (edge.start, edge.end)
                    } else {
                        (edge.end, edge.start)
                    };
                    let _ = node;
                    points.push(PathPoint {
                        position: enter,
                        link: None,
                    });
                    points.push(PathPoint {
                        position: exit,
                        link: Some(link_index),
                    });
                }
                None => points.push(PathPoint {
                    position: self.position(node),
                    link: None,
                }),
            }
        }
        // End at the destination itself when it is on this floor.
        let reached = nodes.last().is_some_and(|(node, _)| *node == goal);
        if reached {
            if let Some(last) = points.last_mut() {
                if last.link.is_none()
                    && self
                        .floor_at(Vec2::new(to.x, to.z), last.position.y, blocked)
                        .is_some()
                {
                    last.position = Vec3::new(to.x, last.position.y, to.z);
                }
            }
        }
        Some(self.smooth(points, blocked))
    }

    /// Drop corners a straight walk can skip (not across links).
    fn smooth(&self, points: Vec<PathPoint>, blocked: &[bool]) -> Vec<PathPoint> {
        if points.len() <= 2 {
            return points;
        }
        let mut out = vec![points[0]];
        let mut anchor = 0;
        while anchor < points.len() - 1 {
            let mut next = anchor + 1;
            if points[next].link.is_none() {
                // Not past a link; and in strides that grow while the way is
                // clear and shrink where it is not: a long way would be
                // walked in thought for each of its points otherwise.
                let rest = points[next..].iter();
                let last = anchor + rest.take_while(|point| point.link.is_none()).count();
                let clear = |at: usize| {
                    self.line_clear(points[anchor].position, points[at].position, blocked)
                };
                let (mut stride, mut grows) = (1, true);
                while stride > 0 && next < last {
                    let candidate = (next + stride).min(last);
                    if clear(candidate) {
                        next = candidate;
                        stride *= if grows { 2 } else { 1 };
                    } else {
                        grows = false;
                        stride /= 2;
                    }
                }
            }
            out.push(points[next]);
            anchor = next;
        }
        out
    }
}

// ------------------------------------------------------------- runtime

/// What scripts read about an agent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentStatus {
    pub destination: Option<Vec3>,
    pub remaining_distance: f32,
    pub has_path: bool,
    pub on_link: bool,
    pub on_navmesh: bool,
    pub velocity: Vec3,
}

#[derive(Debug, Clone)]
struct Agent {
    node: u32,
    settings: NavMeshAgentSettings,
    started: bool,
    on_navmesh: bool,
    /// Feet on the floor.
    position: Vec3,
    yaw: f32,
    scale: Vec3,
    velocity: Vec3,
    destination: Option<Vec3>,
    path: Vec<PathPoint>,
    corner: usize,
    /// Crossing a link: (from, to, progress 0..1).
    crossing: Option<(Vec3, Vec3, f32)>,
    repath: bool,
    since_repath: f32,
    /// Seconds it has been unable to take a step.
    held_up: f32,
    /// Seconds others have kept it from getting on; below zero while it
    /// presses on past them because of that.
    crowded: f32,
    /// Where the followed object was when last aimed at.
    target_at: Option<Vec3>,
}

/// Seconds others may keep an agent from getting on, and how long it presses
/// on then. Each agent has its own times, so that two that lean on each
/// other do not both give way.
const CROWDED: f32 = 0.4;
const PRESSING: f32 = 0.6;
/// How near a corner an agent looks whether it is past it already: others
/// may keep it from the very point.
const PAST_CORNER: f32 = 2.0;

/// Seconds without a step after which an agent gives its path up.
const HELD_UP: f32 = 1.0;

impl Agent {
    fn restart(&mut self) {
        self.started = false;
        self.on_navmesh = false;
        self.velocity = Vec3::ZERO;
        self.destination = None;
        self.path.clear();
        self.corner = 0;
        self.crossing = None;
        self.repath = false;
        self.since_repath = 0.0;
        self.held_up = 0.0;
        self.crowded = 0.0;
        self.target_at = None;
    }
}

impl Agent {
    /// Whether its path is not searched yet (Unity's pathPending).
    fn waits_for_path(&self) -> bool {
        self.on_navmesh && self.repath && self.destination.is_some()
    }

    fn remaining(&self) -> f32 {
        if self.path.is_empty() || self.corner >= self.path.len() {
            return 0.0;
        }
        let mut total = self.position.distance(self.path[self.corner].position);
        for pair in self.path[self.corner..].windows(2) {
            total += pair[0].position.distance(pair[1].position);
        }
        total
    }
}

#[derive(Debug, Clone)]
struct Obstacle {
    node: u32,
    /// Its object: an agent does not avoid what is its own.
    owner: u32,
    /// The floors blocked by all others, for the agent on its object.
    others: Option<Vec<bool>>,
    settings: NavMeshObstacleSettings,
    /// World footprint: centre, half-axes (x and z), vertical extent.
    center: Vec3,
    axes: [Vec3; 2],
    bottom: f32,
    top: f32,
    capsule: Option<f32>,
    carved_at: Option<Vec3>,
    still: f32,
    started: bool,
}

#[derive(Debug, Clone)]
struct Link {
    node: u32,
    settings: OffMeshLinkSettings,
    edge: Option<LinkEdge>,
    started: bool,
}

/// The floors blocked for an agent.
fn blocked_for<'a>(obstacles: &'a [Obstacle], all: &'a [bool], agent: u32) -> &'a [bool] {
    let mut own = obstacles.iter().filter(|own| own.owner == agent);
    own.find_map(|own| own.others.as_deref()).unwrap_or(all)
}

/// Agents, obstacles and links of a running game over its baked floors.
pub struct NavRuntime {
    mesh: NavMesh,
    /// The floors of the start, once others took their place.
    first: Option<NavMesh>,
    radius: f32,
    agents: Vec<Agent>,
    obstacles: Vec<Obstacle>,
    links: Vec<Link>,
    blocked: Vec<bool>,
    /// Where one gets from each floor, once somebody looks for a way.
    ways: std::sync::OnceLock<Ways>,
    /// The agent whose path is searched first in the next step.
    next_planned: usize,
}

fn yaw_of(matrix: Mat4) -> f32 {
    let forward = matrix.z_axis.truncate();
    if forward.x.abs() + forward.z.abs() < 1e-6 {
        0.0
    } else {
        forward.x.atan2(forward.z)
    }
}

fn wrap(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Agents, obstacles and links of objects on their way in or out.
#[derive(Default)]
pub struct NavPieces {
    agents: Vec<Agent>,
    obstacles: Vec<Obstacle>,
    links: Vec<Link>,
}

impl NavRuntime {
    pub fn new(components: &NavComponents, solids: &[NavSolid]) -> Self {
        let settings = BakeSettings::for_agents(components.agents.values());
        let mesh = NavMesh::bake(solids, settings);
        Self {
            blocked: vec![false; mesh.heights.len()],
            ways: Default::default(),
            mesh,
            first: None,
            next_planned: 0,
            radius: settings.radius,
            agents: components
                .agents
                .iter()
                .map(|(&node, settings)| Agent {
                    node,
                    settings: *settings,
                    started: false,
                    on_navmesh: false,
                    position: Vec3::ZERO,
                    yaw: 0.0,
                    scale: Vec3::ONE,
                    velocity: Vec3::ZERO,
                    destination: None,
                    path: Vec::new(),
                    corner: 0,
                    crossing: None,
                    repath: false,
                    since_repath: 0.0,
                    held_up: 0.0,
                    crowded: 0.0,
                    target_at: None,
                })
                .collect(),
            obstacles: components
                .obstacles
                .iter()
                .map(|(&node, settings)| Obstacle {
                    node,
                    owner: node,
                    others: None,
                    settings: *settings,
                    center: Vec3::ZERO,
                    axes: [Vec3::ZERO; 2],
                    bottom: 0.0,
                    top: 0.0,
                    capsule: None,
                    carved_at: None,
                    still: 0.0,
                    started: false,
                })
                .collect(),
            links: components
                .links
                .iter()
                .map(|(&node, settings)| Link {
                    node,
                    settings: *settings,
                    edge: None,
                    started: false,
                })
                .collect(),
        }
    }

    /// Obstacles that are components of another object than their node.
    pub fn set_owners(&mut self, owners: &BTreeMap<u32, u32>) {
        for obstacle in &mut self.obstacles {
            if let Some(owner) = owners.get(&obstacle.node) {
                obstacle.owner = *owner;
            }
        }
    }

    pub fn mesh(&self) -> &NavMesh {
        &self.mesh
    }

    /// What floors have to be baked for: the agents there are.
    pub fn bake_settings(&self) -> BakeSettings {
        BakeSettings::for_agents(self.agents.iter().map(|agent| &agent.settings))
    }

    /// Walk on other floors from now on. Agents keep where they go to and
    /// look for a new way there.
    pub fn replace_mesh(&mut self, mesh: NavMesh) {
        let old = std::mem::replace(&mut self.mesh, mesh);
        self.first.get_or_insert(old);
        self.settle();
    }

    /// Everything that knows places of the old floors finds its new ones.
    fn settle(&mut self) {
        if let Some(settings) = self.mesh.baked_for {
            self.radius = settings.radius;
        }
        self.blocked = vec![false; self.mesh.heights.len()];
        self.ways.take();
        for obstacle in &mut self.obstacles {
            obstacle.carved_at = None;
            obstacle.others = None;
        }
        for link in &mut self.links {
            link.started = false;
            link.edge = None;
        }
        for agent in &mut self.agents {
            if !agent.started {
                continue;
            }
            agent.path.clear();
            agent.corner = 0;
            agent.crossing = None;
            agent.held_up = 0.0;
            agent.repath = agent.destination.is_some();
            if !agent.on_navmesh {
                // It had no floor: it looks again, and still wants to go.
                agent.started = false;
                continue;
            }
            match self.mesh.nearest(agent.position, 2.0, &[]) {
                Some(node) => agent.position = self.mesh.reachable(node, agent.position),
                None => {
                    agent.on_navmesh = false;
                    agent.velocity = Vec3::ZERO;
                }
            }
        }
    }

    /// Take the agents, obstacles and links of other objects in. They walk
    /// on the floors of this scene.
    pub fn absorb(&mut self, other: Self) {
        self.agents.extend(other.agents);
        self.obstacles.extend(other.obstacles);
        self.links.extend(other.links);
        self.sort();
    }

    /// Agents are found by their ids.
    fn sort(&mut self) {
        self.agents.sort_by_key(|agent| agent.node);
        self.next_planned = 0;
    }

    /// Take out what is on the objects `mine` accepts, without the floors.
    pub fn split(&mut self, mine: impl Fn(u32) -> bool) -> NavPieces {
        fn part<T>(list: &mut Vec<T>, mine: impl Fn(&T) -> bool) -> Vec<T> {
            let (out, kept) = std::mem::take(list).into_iter().partition(mine);
            *list = kept;
            out
        }
        self.next_planned = 0;
        NavPieces {
            agents: part(&mut self.agents, |agent| mine(agent.node)),
            obstacles: part(&mut self.obstacles, |obstacle| mine(obstacle.node)),
            links: part(&mut self.links, |link| mine(link.node)),
        }
    }

    pub fn put(&mut self, pieces: NavPieces) {
        self.agents.extend(pieces.agents);
        self.obstacles.extend(pieces.obstacles);
        self.links.extend(pieces.links);
        self.sort();
    }

    /// Back to the start (game reset): agents start again at their objects.
    pub fn reset(&mut self) {
        if let Some(first) = self.first.take() {
            self.mesh = first;
            self.settle();
        }
        self.next_planned = 0;
        for agent in &mut self.agents {
            agent.restart();
        }
        for obstacle in &mut self.obstacles {
            obstacle.started = false;
            obstacle.carved_at = None;
            obstacle.others = None;
            obstacle.still = 0.0;
        }
        for link in &mut self.links {
            link.started = false;
            link.edge = None;
        }
        self.blocked.iter_mut().for_each(|blocked| *blocked = false);
    }

    /// The agent on `node` starts again where its object is now (it was
    /// spawned, switched on or moved by a script).
    pub fn restart_agent(&mut self, node: u32) {
        for agent in &mut self.agents {
            if agent.node == node {
                agent.restart();
            }
        }
    }

    /// Move the agent on `node` to a new place at once; it forgets its
    /// path there.
    /// The whole world was moved: paths go on where they were.
    pub fn shift(&mut self, by: Vec3) {
        // The floors of the start stay for a restart.
        if self.first.is_none() && !self.mesh.is_empty() {
            self.first = Some(self.mesh.clone());
        }
        self.mesh.shift(by);
        for agent in &mut self.agents {
            agent.position += by;
            for place in [&mut agent.destination, &mut agent.target_at]
                .into_iter()
                .flatten()
            {
                *place += by;
            }
            for point in &mut agent.path {
                point.position += by;
            }
            if let Some((from, to, _)) = &mut agent.crossing {
                *from += by;
                *to += by;
            }
        }
        for obstacle in &mut self.obstacles {
            obstacle.center += by;
            obstacle.bottom += by.y;
            obstacle.top += by.y;
            if let Some(place) = &mut obstacle.carved_at {
                *place += by;
            }
        }
        for edge in self.links.iter_mut().filter_map(|link| link.edge.as_mut()) {
            edge.start += by;
            edge.end += by;
        }
    }

    pub fn warp(&mut self, node: u32, world: Mat4) {
        self.restart_agent(node);
        if let Some(agent) = self.agents.iter_mut().find(|agent| agent.node == node) {
            agent.yaw = yaw_of(world);
        }
    }

    pub fn is_obstacle(&self, node: u32) -> bool {
        self.obstacles.iter().any(|obstacle| obstacle.node == node)
    }

    pub fn is_agent(&self, node: u32) -> bool {
        self.agents.iter().any(|agent| agent.node == node)
    }

    /// Whether agents wait for floors: there are none at all.
    pub fn lacks_floors(&self) -> bool {
        self.mesh.is_empty() && self.agents.iter().any(|agent| agent.started)
    }

    /// Objects whose world matrices [`NavRuntime::step`] reads.
    pub fn inputs(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self.agents.iter().map(|agent| agent.node).collect();
        out.extend(self.agents.iter().filter_map(|agent| agent.settings.target));
        out.extend(self.obstacles.iter().map(|obstacle| obstacle.node));
        for link in &self.links {
            out.extend(
                [link.settings.start, link.settings.end]
                    .into_iter()
                    .flatten(),
            );
        }
        out
    }

    /// Go to `destination`, or stop (`None`).
    pub fn set_destination(&mut self, node: u32, destination: Option<Vec3>) {
        if let Some(agent) = self.agents.iter_mut().find(|agent| agent.node == node) {
            if destination.is_some_and(|point| !point.is_finite()) {
                return;
            }
            agent.destination = destination;
            agent.repath = true;
            if destination.is_none() {
                agent.path.clear();
                agent.corner = 0;
            }
        }
    }

    pub fn status(&self, node: u32) -> Option<AgentStatus> {
        let agent = self.agents.iter().find(|agent| agent.node == node)?;
        Some(AgentStatus {
            destination: agent.destination,
            // Until the new path is known, the straight way.
            remaining_distance: match agent.destination {
                Some(to) if agent.waits_for_path() => agent.position.distance(to),
                _ => agent.remaining(),
            },
            has_path: agent.waits_for_path() || agent.corner < agent.path.len(),
            on_link: agent.crossing.is_some(),
            on_navmesh: agent.on_navmesh,
            velocity: agent.velocity,
        })
    }

    /// The agent's object placement (after the agent started).
    /// The objects that may be placed by [`Self::agent_matrix`].
    pub fn agent_nodes(&self) -> impl Iterator<Item = u32> + '_ {
        self.agents.iter().map(|agent| agent.node)
    }

    pub fn agent_matrix(&self, node: u32) -> Option<Mat4> {
        // Every object is asked about, few are agents. They are in the order
        // of their ids, like the components they were made from.
        let slot = self.agents.binary_search_by_key(&node, |agent| agent.node);
        let agent = &self.agents[slot.ok()?];
        if !(agent.started && agent.on_navmesh) {
            return None;
        }
        Some(Mat4::from_scale_rotation_translation(
            agent.scale,
            Quat::from_rotation_y(agent.yaw),
            agent.position + Vec3::Y * agent.settings.base_offset,
        ))
    }

    /// Link ends for path finding (active links only).
    fn link_edges(&self, with_links: bool) -> Vec<LinkEdge> {
        if !with_links {
            return Vec::new();
        }
        self.links
            .iter()
            .filter(|link| link.settings.activated)
            .filter_map(|link| link.edge)
            .collect()
    }

    /// One fixed step: start new agents, follow targets and links, carve,
    /// plan and move. `world` gives objects' world matrices, `alive`
    /// whether they still exist.
    pub fn step(
        &mut self,
        dt: f32,
        world: &dyn Fn(u32) -> Option<Mat4>,
        alive: &dyn Fn(u32) -> bool,
    ) {
        if !(dt > 0.0 && dt.is_finite()) {
            return;
        }
        let links = self.update_links(world, alive);
        if self.update_obstacles(dt, world) || links {
            for agent in &mut self.agents {
                agent.repath = agent.destination.is_some();
            }
        }
        // Start agents at their objects.
        for agent in &mut self.agents {
            if agent.started {
                continue;
            }
            let Some(matrix) = world(agent.node) else {
                continue;
            };
            let (scale, _, translation) = matrix.to_scale_rotation_translation();
            agent.started = true;
            agent.scale = scale;
            agent.yaw = yaw_of(matrix);
            let feet = translation - Vec3::Y * agent.settings.base_offset;
            let blocked = blocked_for(&self.obstacles, &self.blocked, agent.node);
            match self.mesh.nearest(feet, 2.0, blocked) {
                Some(node) => {
                    let floor = self.mesh.position(node);
                    agent.on_navmesh = true;
                    agent.position = if Vec2::new(feet.x - floor.x, feet.z - floor.z).length()
                        <= self.mesh.cell
                    {
                        Vec3::new(feet.x, floor.y, feet.z)
                    } else {
                        floor
                    };
                }
                None => agent.on_navmesh = false,
            }
        }
        // Targets: follow objects.
        for index in 0..self.agents.len() {
            let agent = &self.agents[index];
            let Some(target) = agent.settings.target else {
                continue;
            };
            if !alive(target) {
                continue;
            }
            if let Some(point) = world(target).map(|matrix| matrix.w_axis.truncate()) {
                let moved = agent
                    .target_at
                    .is_none_or(|last| last.distance(point) > 0.5);
                // Retry now and then while far from a target it could not reach.
                let stuck = agent.since_repath > 0.5
                    && agent.path.is_empty()
                    && agent.position.distance(point) > agent.settings.stopping_distance + 0.5;
                if moved || stuck {
                    self.agents[index].target_at = Some(point);
                    self.agents[index].destination = Some(point);
                    self.agents[index].repath = true;
                }
            }
        }
        self.plan(alive);
        // Move: each by where all were before, so that it is the same on any
        // number of threads.
        let agents = self.agents.iter().map(|agent| Walker {
            position: agent.position,
            velocity: agent.velocity,
            radius: agent.settings.radius,
            priority: agent.settings.avoidance_priority,
            active: agent.on_navmesh && alive(agent.node),
        });
        let others = Crowd::new(agents.collect());
        let obstacles: Vec<(Vec3, f32, u32)> = self
            .obstacles
            .iter()
            .filter(|obstacle| obstacle.started && obstacle.carved_at.is_none())
            .map(|obstacle| {
                let reach = match obstacle.capsule {
                    Some(radius) => radius,
                    None => {
                        Vec2::new(
                            obstacle.axes[0].x.abs() + obstacle.axes[1].x.abs(),
                            obstacle.axes[0].z.abs() + obstacle.axes[1].z.abs(),
                        )
                        .length()
                            * 0.75
                    }
                };
                (obstacle.center, reach, obstacle.owner)
            })
            .collect();
        let (mesh, all) = (&self.mesh, &self.obstacles);
        let blocked = &self.blocked;
        let go = |(index, agent): (usize, &mut Agent)| {
            if others.all[index].active {
                let blocked = blocked_for(all, blocked, agent.node);
                agent.go(index, dt, (mesh, blocked), &others, &obstacles);
            }
        };
        if self.agents.len() > 128 {
            let agents = self.agents.par_iter_mut().enumerate();
            agents.with_min_len(64).for_each(go);
        } else {
            self.agents.iter_mut().enumerate().for_each(go);
        }
    }

    /// Search the paths agents wait for, in turn. Many long searches are
    /// spread over several steps, so that they do not hold up a frame.
    fn plan(&mut self, alive: &dyn Fn(u32) -> bool) {
        let count = self.agents.len();
        let first = self.next_planned;
        let mut turns = (0..count)
            .map(|turn| (first + turn) % count)
            .filter(|index| {
                let agent = &self.agents[*index];
                let waits = agent.on_navmesh && agent.repath && agent.crossing.is_none();
                waits && alive(agent.node)
            })
            .collect::<Vec<_>>()
            .into_iter();
        let links = [false, true].map(|with| self.link_edges(with));
        let mut expanded = 0;
        // Before any search: that is worked out by all threads, and one that
        // waited for it in a search might wait for itself.
        if turns.len() > 0 {
            self.ways();
        }
        // So many at once, whoever is free: how many are found in a step does
        // not depend on that.
        while expanded < STEP_EXPANSIONS {
            let batch: Vec<usize> = turns.by_ref().take(AT_ONCE).collect();
            let Some(last) = batch.last() else {
                break;
            };
            self.next_planned = (last + 1) % count;
            let find = |index: &usize| {
                let agent = &self.agents[*index];
                let links = &links[usize::from(agent.settings.auto_traverse_off_mesh_link)];
                let blocked = blocked_for(&self.obstacles, &self.blocked, agent.node);
                let usual = std::ptr::eq(blocked, self.blocked.as_slice());
                let known = self.ways.get().filter(|_| usual);
                SEARCH.with(|search| {
                    let search = &mut *search.borrow_mut();
                    search.expanded = 0;
                    let path = agent.destination.and_then(|to| {
                        self.mesh
                            .path(search, agent.position, to, links, (blocked, known))
                    });
                    (path, search.expanded)
                })
            };
            let found: Vec<_> = match batch.len() {
                1 => batch.iter().map(find).collect(),
                _ => batch.par_iter().map(find).collect(),
            };
            for (index, (path, searched)) in batch.into_iter().zip(found) {
                expanded += searched;
                let agent = &mut self.agents[index];
                agent.repath = false;
                agent.since_repath = 0.0;
                agent.corner = 1.min(path.as_ref().map_or(0, Vec::len));
                agent.path = path.unwrap_or_default();
            }
        }
    }

    /// Links work while they and both their ends are in the game; returns
    /// whether one began or ceased to join its floors.
    fn update_links(
        &mut self,
        world: &dyn Fn(u32) -> Option<Mat4>,
        alive: &dyn Fn(u32) -> bool,
    ) -> bool {
        let mut changed = false;
        for link in &mut self.links {
            let position = |id: Option<u32>| id.and_then(world).map(|m| m.w_axis.truncate());
            let ends = alive(link.node)
                .then(|| position(link.settings.start).zip(position(link.settings.end)))
                .flatten();
            let Some((start, end)) = ends else {
                changed |= link.edge.take().is_some();
                link.started = false;
                continue;
            };
            if link.started && !link.settings.auto_update_positions {
                continue;
            }
            link.started = true;
            let joined = link.edge.map(|edge| (edge.from, edge.to));
            let from = self.mesh.nearest(start, 1.5, &[]);
            let to = self.mesh.nearest(end, 1.5, &[]);
            link.edge = match (from, to) {
                (Some(from), Some(to)) if from != to => Some(LinkEdge {
                    from,
                    to,
                    start: self.mesh.reachable(from, start),
                    end: self.mesh.reachable(to, end),
                    cost: if link.settings.cost_override >= 0.0 {
                        link.settings.cost_override
                    } else {
                        start.distance(end)
                    },
                    bidirectional: link.settings.bidirectional,
                }),
                _ => None,
            };
            changed |= joined != link.edge.map(|edge| (edge.from, edge.to));
        }
        changed
    }

    /// Place obstacles; returns whether the carved floors changed.
    fn update_obstacles(&mut self, dt: f32, world: &dyn Fn(u32) -> Option<Mat4>) -> bool {
        let mut changed = false;
        for obstacle in &mut self.obstacles {
            let Some(matrix) = world(obstacle.node) else {
                if obstacle.carved_at.take().is_some() {
                    changed = true;
                }
                continue;
            };
            let settings = obstacle.settings;
            let (scale, _, _) = matrix.to_scale_rotation_translation();
            let center = matrix.transform_point3(Vec3::from_array(settings.center));
            let moved = !obstacle.started || center.distance(obstacle.center) > 1e-4;
            if moved && obstacle.started {
                obstacle.still = 0.0;
            } else {
                obstacle.still += dt;
            }
            obstacle.started = true;
            obstacle.center = center;
            match settings.shape {
                ObstacleShape::Box => {
                    let half = Vec3::from_array(settings.size) * 0.5;
                    let axes = [
                        matrix.x_axis.truncate() * half.x,
                        matrix.y_axis.truncate() * half.y,
                        matrix.z_axis.truncate() * half.z,
                    ];
                    let vertical: f32 = axes.iter().map(|axis| axis.y.abs()).sum();
                    obstacle.axes = [axes[0], axes[2]];
                    obstacle.bottom = center.y - vertical;
                    obstacle.top = center.y + vertical;
                    obstacle.capsule = None;
                }
                ObstacleShape::Capsule => {
                    let radius = settings.radius * scale.x.abs().max(scale.z.abs());
                    let half = settings.height * scale.y.abs() * 0.5;
                    obstacle.capsule = Some(radius);
                    obstacle.bottom = center.y - half;
                    obstacle.top = center.y + half;
                }
            }
            let carving = settings.carve
                && (!settings.carve_only_stationary
                    || obstacle.still >= settings.time_to_stationary);
            let wanted = if carving {
                match obstacle.carved_at {
                    Some(at) if at.distance(center) <= settings.move_threshold => Some(at),
                    _ => Some(center),
                }
            } else {
                None
            };
            if wanted != obstacle.carved_at {
                obstacle.carved_at = wanted;
                changed = true;
            }
        }
        if changed {
            self.carve();
        }
        changed
    }

    fn ways(&self) -> &Ways {
        self.ways.get_or_init(|| {
            let (mesh, blocked) = (&self.mesh, &self.blocked);
            let open =
                |node: usize| mesh.walkable[node] && !blocked.get(node).copied().unwrap_or(false);
            let all = (0..mesh.heights.len()).into_par_iter().with_min_len(4096);
            let beside = all.map(|node| match open(node) {
                true => mesh.neighbours(node, &open).map(number),
                false => [NONE; 8],
            });
            Ways(beside.collect())
        })
    }

    fn carve(&mut self) {
        self.ways.take();
        let own =
            |obstacle: &Obstacle| obstacle.carved_at.is_some() && self.is_agent(obstacle.owner);
        let owners: Vec<Option<u32>> = self
            .obstacles
            .iter()
            .map(|obstacle| own(obstacle).then_some(obstacle.owner))
            .collect();
        self.blocked = self.blocked_without(None);
        for (at, owner) in owners.into_iter().enumerate() {
            self.obstacles[at].others = owner.map(|owner| self.blocked_without(Some(owner)));
        }
    }

    /// The floors obstacles block, but for those of an object.
    fn blocked_without(&self, owner: Option<u32>) -> Vec<bool> {
        let mut blocked = vec![false; self.mesh.heights.len()];
        let radius = self.radius;
        for obstacle in &self.obstacles {
            if obstacle.carved_at.is_none() || owner == Some(obstacle.owner) {
                continue;
            }
            for (node, blocked) in blocked.iter_mut().enumerate() {
                let point = self.mesh.position(node);
                if point.y < obstacle.bottom - self.mesh.step || point.y > obstacle.top + 0.1 {
                    continue;
                }
                if obstacle_distance(obstacle, point) < radius {
                    *blocked = true;
                }
            }
        }
        blocked
    }
}

/// What the others see of an agent.
#[derive(Clone, Copy)]
struct Walker {
    position: Vec3,
    velocity: Vec3,
    radius: f32,
    priority: u32,
    active: bool,
}

/// So far (s) ahead agents look for whom they would run into.
const LOOK_AHEAD: f32 = 1.5;

/// All agents by place, so that each looks only at those it may meet.
struct Crowd {
    all: Vec<Walker>,
    /// The quickest of them and the widest.
    speed: f32,
    radius: f32,
    /// The smallest corner, cells across and down, and how large one is.
    from: Vec2,
    size: [usize; 2],
    cell: f32,
    /// The first of each cell among `order`, which has them by cells.
    starts: Vec<u32>,
    order: Vec<u32>,
}

impl Crowd {
    fn new(all: Vec<Walker>) -> Self {
        let mut crowd = Self {
            speed: 0.0,
            radius: 0.0,
            from: Vec2::INFINITY,
            size: [1, 1],
            cell: 4.0,
            starts: Vec::new(),
            order: Vec::new(),
            all,
        };
        let mut to = Vec2::NEG_INFINITY;
        let flat = |place: Vec3| Vec2::new(place.x, place.z);
        for own in crowd.all.iter().filter(|own| own.active) {
            crowd.speed = crowd.speed.max(own.velocity.length());
            crowd.radius = crowd.radius.max(own.radius);
            crowd.from = crowd.from.min(flat(own.position));
            to = to.max(flat(own.position));
        }
        let wide = to - crowd.from;
        if !wide.is_finite() {
            crowd.from = Vec2::ZERO;
            crowd.starts = vec![0; 2];
            return crowd;
        }
        // No more cells than some for each agent, however far they are apart.
        let most = (crowd.all.len() * 4).max(64) as f32;
        crowd.cell = crowd.cell.max((wide.x * wide.y / most).sqrt());
        crowd.cell = crowd.cell.max(wide.max_element() / most);
        crowd.size = (wide / crowd.cell)
            .to_array()
            .map(|cells| cells as usize + 1);
        let cells = crowd.size[0] * crowd.size[1];
        let places: Vec<Option<usize>> = crowd
            .all
            .iter()
            .map(|own| own.active.then(|| crowd.cell_of(flat(own.position))))
            .collect();
        let mut starts = vec![0u32; cells + 1];
        places
            .iter()
            .flatten()
            .for_each(|cell| starts[cell + 1] += 1);
        for cell in 0..cells {
            starts[cell + 1] += starts[cell];
        }
        let mut next = starts.clone();
        let mut order = vec![0; starts[cells] as usize];
        for (index, cell) in places.iter().enumerate() {
            if let Some(cell) = cell {
                order[next[*cell] as usize] = index as u32;
                next[*cell] += 1;
            }
        }
        (crowd.starts, crowd.order) = (starts, order);
        crowd
    }

    fn cell_of(&self, place: Vec2) -> usize {
        let at = (place - self.from) / self.cell;
        let [x, y] = [at.x as usize, at.y as usize];
        y.min(self.size[1] - 1) * self.size[0] + x.min(self.size[0] - 1)
    }

    /// Those within `range` of a place, in their order: the sum of what they
    /// do has to be the same each time.
    fn near(&self, place: Vec2, range: f32, found: &mut Vec<u32>) {
        found.clear();
        let low = (place - range - self.from) / self.cell;
        let high = (place + range - self.from) / self.cell;
        if high.x < 0.0 || high.y < 0.0 {
            return;
        }
        let [x0, y0] = [low.x.max(0.0) as usize, low.y.max(0.0) as usize];
        let x1 = (high.x as usize).min(self.size[0] - 1);
        let y1 = (high.y as usize).min(self.size[1] - 1);
        if x0 > x1 {
            return;
        }
        for y in y0..=y1 {
            let row = y * self.size[0];
            let from = self.starts[row + x0] as usize;
            let to = self.starts[row + x1 + 1] as usize;
            let own = self.order[from..to].iter();
            found.extend(own.filter(|at| {
                let at = self.all[**at as usize].position;
                Vec2::new(at.x, at.z).distance_squared(place) <= range * range
            }));
        }
        found.sort_unstable();
    }
}

impl Agent {
    /// One step on its way, past the others and the obstacles (their centres,
    /// how far they reach, and whose they are).
    fn go(
        &mut self,
        index: usize,
        dt: f32,
        (mesh, blocked): (&NavMesh, &[bool]),
        others: &Crowd,
        obstacles: &[(Vec3, f32, u32)],
    ) {
        let agent = self;
        agent.since_repath += dt;
        let settings = agent.settings;
        // Crossing a link: straight from end to end at the agent's speed.
        if let Some((from, to, progress)) = agent.crossing {
            let length = from.distance(to).max(1e-3);
            let progress = (progress + settings.speed.max(0.1) * dt / length).min(1.0);
            agent.position = from.lerp(to, progress);
            agent.velocity = (to - from) / length * settings.speed;
            if progress >= 1.0 {
                agent.crossing = None;
                agent.corner += 1;
            } else {
                agent.crossing = Some((from, to, progress));
            }
            return;
        }
        // Past a corner once the one after it can be walked to.
        while agent.corner + 1 < agent.path.len() {
            let (corner, next) = (agent.path[agent.corner], agent.path[agent.corner + 1]);
            let near = agent.position.distance_squared(corner.position) < PAST_CORNER.powi(2);
            if corner.link.is_some()
                || next.link.is_some()
                || !near
                || !mesh.line_clear(agent.position, next.position, blocked)
            {
                break;
            }
            agent.corner += 1;
        }
        let mut desired = Vec3::ZERO;
        if agent.corner < agent.path.len() {
            let corner = agent.path[agent.corner];
            let to_corner = Vec3::new(
                corner.position.x - agent.position.x,
                0.0,
                corner.position.z - agent.position.z,
            );
            let distance = to_corner.length();
            let last = agent.corner + 1 == agent.path.len();
            let next_is_link = agent
                .path
                .get(agent.corner + 1)
                .is_some_and(|point| point.link.is_some());
            let remaining = agent.remaining();
            let arrive = (settings.speed * dt).max(0.05);
            if last && remaining <= settings.stopping_distance.max(0.05) {
                // Arrived.
                agent.path.clear();
                agent.corner = 0;
            } else if !last && distance <= arrive {
                agent.corner += 1;
                if next_is_link {
                    let target = agent.path[agent.corner].position;
                    agent.crossing = Some((agent.position, target, 0.0));
                    agent.velocity = Vec3::ZERO;
                    return;
                }
            } else if distance > 1e-5 {
                let mut speed = settings.speed;
                if last && settings.auto_braking {
                    let room = (remaining - settings.stopping_distance).max(0.0);
                    speed = speed.min((2.0 * settings.acceleration.max(0.1) * room).sqrt());
                }
                desired = to_corner / distance * speed;
            }
        }
        let wanted = desired;
        // Avoid other agents and non-carving obstacles.
        if settings.obstacle_avoidance {
            let position = Vec2::new(agent.position.x, agent.position.z);
            let mut steer = Vec2::ZERO;
            let mut avoid = |other: Vec2, other_velocity: Vec2, reach: f32, weight: f32| {
                let offset = other - position;
                let distance = offset.length();
                if distance < 1e-4 {
                    steer += Vec2::X * reach / dt * 0.1 * weight;
                    return;
                }
                if distance < reach {
                    steer -= offset / distance * (reach - distance) / dt * 0.5 * weight;
                    return;
                }
                let relative = Vec2::new(desired.x, desired.z) - other_velocity;
                let speed_squared = relative.length_squared();
                if speed_squared < 1e-6 {
                    return;
                }
                let time = offset.dot(relative) / speed_squared;
                if !(0.0..LOOK_AHEAD).contains(&time) {
                    return;
                }
                let closest = offset - relative * time;
                let miss = closest.length();
                if miss < reach {
                    let side = if miss > 1e-4 {
                        -closest / miss
                    } else {
                        Vec2::new(-offset.y, offset.x) / distance
                    };
                    steer += side * (reach - miss) / time.max(0.1) * weight;
                }
            };
            // Whoever is farther cannot be met in the time looked ahead.
            let quick = desired.length() + others.speed;
            let touching = others.radius + settings.radius + 0.05;
            let range = quick * LOOK_AHEAD + touching + 0.01;
            let mut near = Vec::new();
            others.near(position, range, &mut near);
            for other in near {
                let Walker {
                    position: at,
                    velocity,
                    radius,
                    priority,
                    ..
                } = others.all[other as usize];
                if other as usize == index || (at.y - agent.position.y).abs() > settings.height {
                    continue;
                }
                let pressing = if agent.crowded < 0.0 { 0.1 } else { 1.0 };
                let weight = pressing
                    * match priority.cmp(&settings.avoidance_priority) {
                        Ordering::Less => 1.0,
                        Ordering::Equal => 0.5,
                        Ordering::Greater => 0.15,
                    };
                avoid(
                    Vec2::new(at.x, at.z),
                    Vec2::new(velocity.x, velocity.z),
                    radius + settings.radius + 0.05,
                    weight,
                );
            }
            for &(center, reach, owner) in obstacles {
                if owner == agent.node || center.y > agent.position.y + settings.height + 1.0 {
                    continue;
                }
                avoid(
                    Vec2::new(center.x, center.z),
                    Vec2::ZERO,
                    reach + settings.radius,
                    1.0,
                );
            }
            if steer != Vec2::ZERO && desired != Vec3::ZERO {
                let mut adjusted = Vec2::new(desired.x, desired.z) + steer;
                if adjusted.length() > settings.speed {
                    adjusted = adjusted.normalize() * settings.speed;
                }
                desired = Vec3::new(adjusted.x, 0.0, adjusted.y);
            } else if steer != Vec2::ZERO {
                // Standing agents step aside a little.
                let nudge = steer.clamp_length_max(settings.speed * 0.5);
                desired = Vec3::new(nudge.x, 0.0, nudge.y);
            }
        }
        // Leaning on each other two agents may stand still for ever: after a
        // while one of them goes first.
        let ahead = agent.velocity.dot(wanted.normalize_or_zero());
        agent.crowded = if agent.crowded < 0.0 {
            (agent.crowded + dt).min(0.0)
        } else if wanted.length() > 0.5 * settings.speed && ahead < 0.15 * settings.speed {
            agent.crowded + dt
        } else {
            0.0
        };
        let patience = CROWDED * (1.0 + (agent.node % 7) as f32 * 0.3);
        if agent.crowded > patience {
            agent.crowded = -PRESSING;
        }
        let change = desired - agent.velocity;
        let limit = settings.acceleration.max(0.1) * dt;
        agent.velocity += change.clamp_length_max(limit);
        agent.velocity.y = 0.0;
        let step = agent.velocity * dt;
        if step.length_squared() > 1e-12 {
            let from = Vec2::new(agent.position.x, agent.position.z);
            let height = agent.position.y;
            let tries = [
                Vec2::new(step.x, step.z),
                Vec2::new(step.x, 0.0),
                Vec2::new(0.0, step.z),
            ];
            let mut moved = false;
            // Kept back by an edge; hardly sliding along it counts as well.
            let mut held = true;
            for (attempt, delta) in tries.into_iter().enumerate() {
                if delta.length_squared() < 1e-12 {
                    continue;
                }
                let next = from + delta;
                if let Some(node) = mesh.floor_at(next, height, blocked) {
                    agent.position = Vec3::new(next.x, mesh.heights[node], next.y);
                    if attempt > 0 {
                        // Sliding along an edge keeps only that part.
                        agent.velocity = Vec3::new(delta.x, 0.0, delta.y) / dt;
                    }
                    moved = true;
                    held = attempt > 0 && delta.length() < 0.1 * settings.speed * dt;
                    break;
                }
            }
            if !moved {
                agent.velocity = Vec3::ZERO;
            }
            if held && agent.since_repath > 0.25 {
                // Carried past a corner it needs another way from there.
                agent.repath = agent.destination.is_some();
            }
            agent.held_up = if held { agent.held_up + dt } else { 0.0 };
            if agent.held_up > HELD_UP {
                // The way leads where it cannot go: there is none.
                agent.path.clear();
                agent.corner = 0;
                agent.held_up = 0.0;
                agent.repath = false;
            }
        }
        // Turn towards the motion.
        let flat = Vec2::new(agent.velocity.x, agent.velocity.z);
        if flat.length() > 0.1 {
            let wanted = flat.x.atan2(flat.y);
            let difference = wrap(wanted - agent.yaw);
            let turn = settings.angular_speed.to_radians() * dt;
            agent.yaw = wrap(agent.yaw + difference.clamp(-turn, turn));
        }
    }
}

/// Horizontal distance from `point` to an obstacle's footprint.
fn obstacle_distance(obstacle: &Obstacle, point: Vec3) -> f32 {
    let offset = Vec2::new(point.x - obstacle.center.x, point.z - obstacle.center.z);
    if let Some(radius) = obstacle.capsule {
        return (offset.length() - radius).max(0.0);
    }
    // Distance to a parallelogram spanned by the two half-axes.
    let a = Vec2::new(obstacle.axes[0].x, obstacle.axes[0].z);
    let b = Vec2::new(obstacle.axes[1].x, obstacle.axes[1].z);
    let determinant = a.x * b.y - a.y * b.x;
    if determinant.abs() < 1e-8 {
        return offset.length();
    }
    // Local coordinates in units of the half-axes.
    let u = (offset.x * b.y - offset.y * b.x) / determinant;
    let v = (a.x * offset.y - a.y * offset.x) / determinant;
    let inside = a * u.clamp(-1.0, 1.0) + b * v.clamp(-1.0, 1.0);
    (offset - inside).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor(center: Vec3, half: Vec3) -> NavSolid {
        NavSolid::Box {
            center,
            axes: [Vec3::X * half.x, Vec3::Y * half.y, Vec3::Z * half.z],
        }
    }

    fn world_of(placements: BTreeMap<u32, Vec3>) -> impl Fn(u32) -> Option<Mat4> {
        move |id| placements.get(&id).map(|p| Mat4::from_translation(*p))
    }

    #[test]
    fn floors_are_baked_with_walls_steps_and_slopes() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(5.0, 0.5, 5.0));
        let wall = floor(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.25, 1.0, 5.0));
        let step = floor(Vec3::new(3.0, 0.15, 0.0), Vec3::new(1.0, 0.15, 1.0));
        let mesh = NavMesh::bake(&[ground, wall, step], BakeSettings::default());
        assert!(!mesh.is_empty());
        assert_eq!(mesh.cell_size(), 0.25);
        // On the ground away from edges: walkable at height 0.
        let left = mesh.nearest(Vec3::new(-2.5, 0.0, 0.0), 0.3, &[]).unwrap();
        assert!(mesh.position(left).y.abs() < 1e-4);
        // The wall top is too narrow for a 0.5 m radius; next to it, the
        // floor is eroded.
        assert!(mesh.nearest(Vec3::new(0.0, 2.0, 0.0), 0.1, &[]).is_none());
        assert!(mesh.nearest(Vec3::new(-0.5, 0.0, 0.0), 0.1, &[]).is_none());
        // A 0.3 m step is climbed.
        let top = mesh.nearest(Vec3::new(3.0, 0.3, 0.0), 0.2, &[]).unwrap();
        assert!((mesh.position(top).y - 0.3).abs() < 1e-4);
        // A 45°+ ramp is not walkable.
        let ramp = NavSolid::Box {
            center: Vec3::ZERO,
            axes: [
                Vec3::new(2.0, 2.0, 0.0).normalize() * 3.0,
                Vec3::new(-1.0, 1.0, 0.0).normalize() * 0.2,
                Vec3::Z * 3.0,
            ],
        };
        let steep = NavMesh::bake(
            std::slice::from_ref(&ramp),
            BakeSettings {
                max_slope: 40.0,
                ..Default::default()
            },
        );
        assert_eq!(steep.walkable_count(), 0);
        let gentle = NavMesh::bake(
            &[ramp],
            BakeSettings {
                max_slope: 50.0,
                ..Default::default()
            },
        );
        assert!(gentle.walkable_count() > 0);
        assert!(!mesh.edges(100).is_empty());
        // A plain floor has four edges, however many cells it has.
        let plain = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(8.0, 0.5, 6.0));
        let edges = NavMesh::bake(&[plain], BakeSettings::default()).edges(100);
        assert_eq!(edges.len(), 4, "{edges:?}");
        let length: f32 = edges.iter().map(|[a, b]| a.distance(*b)).sum();
        assert!((length - 2.0 * (15.0 + 11.0)).abs() < 1.1, "{length}");
        assert!(NavMesh::bake(&[], BakeSettings::default()).is_empty());
    }

    #[test]
    fn terrains_are_walked_on_their_slopes() {
        // A 10×10 m terrain rising 2 m along x, placed at (-5, 0, -5).
        let n = 11;
        let heights: Vec<f32> = (0..n * n).map(|k| (k % n) as f32 * 0.2).collect();
        let terrain = NavSolid::Heightfield {
            world: Mat4::from_translation(Vec3::new(-5.0, 0.0, -5.0)),
            size: [10.0, 10.0],
            n,
            heights: std::sync::Arc::new(heights),
        };
        let mesh = NavMesh::bake(&[terrain], BakeSettings::default());
        let node = mesh.nearest(Vec3::new(0.0, 1.0, 0.0), 0.5, &[]).unwrap();
        assert!(
            (mesh.position(node).y - 1.0).abs() < 0.1,
            "{}",
            mesh.position(node)
        );
        assert!(mesh.walkable_count() > 500);
    }

    #[test]
    fn paths_go_around_walls_and_through_links() {
        // Two rooms split by a wall with a gap at z > 3.
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(6.0, 0.5, 6.0));
        let wall = floor(Vec3::new(0.0, 1.0, -1.0), Vec3::new(0.25, 1.0, 5.0));
        let mesh = NavMesh::bake(&[ground.clone(), wall], BakeSettings::default());
        let path = mesh
            .path(
                &mut Search::default(),
                Vec3::new(-3.0, 0.0, -3.0),
                Vec3::new(3.0, 0.0, -3.0),
                &[],
                (&[], None),
            )
            .unwrap();
        let last = path.last().unwrap().position;
        assert!(last.distance(Vec3::new(3.0, 0.0, -3.0)) < 0.01, "{path:?}");
        assert!(
            path.iter().any(|point| point.position.z > 3.5),
            "around the wall: {path:?}"
        );
        assert!(path.len() < 8, "smoothed: {path:?}");
        // A platform reachable only by a link.
        let platform = floor(Vec3::new(10.0, 2.5, 0.0), Vec3::new(2.0, 0.5, 2.0));
        let mesh = NavMesh::bake(&[ground, platform], BakeSettings::default());
        let to = Vec3::new(10.0, 3.0, 0.0);
        let no_link = mesh
            .path(
                &mut Search::default(),
                Vec3::new(-3.0, 0.0, 0.0),
                to,
                &[],
                (&[], None),
            )
            .unwrap();
        assert!(no_link.last().unwrap().position.y < 1.0, "partial path");
        let from = mesh.nearest(Vec3::new(5.0, 0.0, 0.0), 1.0, &[]).unwrap();
        let onto = mesh.nearest(Vec3::new(9.0, 3.0, 0.0), 1.0, &[]).unwrap();
        let links = [LinkEdge {
            from,
            to: onto,
            start: mesh.position(from),
            end: mesh.position(onto),
            cost: 1.0,
            bidirectional: false,
        }];
        let linked = mesh
            .path(
                &mut Search::default(),
                Vec3::new(-3.0, 0.0, 0.0),
                to,
                &links,
                (&[], None),
            )
            .unwrap();
        assert!(
            (linked.last().unwrap().position.y - 3.0).abs() < 1e-3,
            "{linked:?}"
        );
        assert!(linked.iter().any(|point| point.link == Some(0)));
        let back = mesh
            .path(
                &mut Search::default(),
                to,
                Vec3::new(-3.0, 0.0, 0.0),
                &links,
                (&[], None),
            )
            .unwrap();
        assert!(back.last().unwrap().position.y > 2.0, "one-way link");
    }

    fn components() -> NavComponents {
        let mut components = NavComponents::default();
        components.agents.insert(
            1,
            NavMeshAgentSettings {
                target: Some(9),
                ..Default::default()
            },
        );
        components
    }

    /// An agent that is an obstacle too goes its way, and others go around
    /// it, whether it carves the floors or not.
    #[test]
    fn agents_do_not_avoid_their_own_obstacles() {
        for (carve, node) in [(false, 1), (true, 1), (true, 5)] {
            let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(10.0, 0.5, 10.0));
            let mut components = components();
            let own = NavMeshObstacleSettings {
                carve,
                carve_only_stationary: false,
                ..Default::default()
            };
            components.obstacles.insert(node, own);
            let mut runtime = NavRuntime::new(&components, &[ground]);
            // The second is on a hidden node of the agent.
            runtime.set_owners(&BTreeMap::from([(5, 1)]));
            let mut at = Vec3::new(-5.0, 0.0, 0.0);
            for _ in 0..600 {
                let world = world_of(BTreeMap::from([
                    (1, at),
                    (5, at),
                    (9, Vec3::new(5.0, 0.0, 0.0)),
                ]));
                runtime.step(1.0 / 60.0, &world, &|_| true);
                at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
            }
            assert!(at.distance(Vec3::new(5.0, 0.0, 0.0)) < 0.6, "{carve}: {at}");
            assert_eq!(runtime.blocked.iter().any(|blocked| *blocked), carve);
        }
    }

    #[test]
    fn agents_follow_targets_brake_and_stop() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(10.0, 0.5, 10.0));
        let mut runtime = NavRuntime::new(&components(), &[ground]);
        let world = world_of(BTreeMap::from([
            (1, Vec3::new(-5.0, 0.0, 0.0)),
            (9, Vec3::new(5.0, 0.0, 0.0)),
        ]));
        for _ in 0..600 {
            runtime.step(1.0 / 60.0, &world, &|_| true);
        }
        let matrix = runtime.agent_matrix(1).unwrap();
        let at = matrix.w_axis.truncate();
        assert!(at.distance(Vec3::new(5.0, 0.0, 0.0)) < 0.1, "{at}");
        let status = runtime.status(1).unwrap();
        assert!(
            !status.has_path && status.velocity.length() < 0.2,
            "{status:?}"
        );
        // Faces +X after walking there.
        assert!((yaw_of(matrix) - std::f32::consts::FRAC_PI_2).abs() < 0.1);
        // A destination set by a script replaces the target until it moves.
        runtime.set_destination(1, Some(Vec3::new(5.0, 0.0, 5.0)));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        assert!(runtime.status(1).unwrap().has_path);
    }

    #[test]
    fn agents_cross_links_and_avoid_each_other() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(6.0, 0.5, 6.0));
        let platform = floor(Vec3::new(10.0, 2.5, 0.0), Vec3::new(2.0, 0.5, 2.0));
        let mut components = NavComponents::default();
        components.agents.insert(1, NavMeshAgentSettings::default());
        components.links.insert(
            5,
            OffMeshLinkSettings {
                start: Some(6),
                end: Some(7),
                ..Default::default()
            },
        );
        let mut runtime = NavRuntime::new(&components, &[ground.clone(), platform]);
        let world = world_of(BTreeMap::from([
            (1, Vec3::new(-3.0, 0.0, 0.0)),
            (6, Vec3::new(5.0, 0.0, 0.0)),
            (7, Vec3::new(9.0, 3.0, 0.0)),
        ]));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        runtime.set_destination(1, Some(Vec3::new(10.0, 3.0, 0.0)));
        let mut crossed = false;
        for _ in 0..900 {
            runtime.step(1.0 / 60.0, &world, &|_| true);
            crossed |= runtime.status(1).unwrap().on_link;
        }
        assert!(crossed);
        let at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
        assert!(at.distance(Vec3::new(10.0, 3.0, 0.0)) < 0.2, "{at}");

        // Two agents walking at each other pass without overlapping.
        let mut components = NavComponents::default();
        components.agents.insert(1, NavMeshAgentSettings::default());
        components.agents.insert(2, NavMeshAgentSettings::default());
        let mut runtime = NavRuntime::new(&components, &[ground]);
        let world = world_of(BTreeMap::from([
            (1, Vec3::new(-4.0, 0.0, 0.0)),
            (2, Vec3::new(4.0, 0.0, 0.05)),
        ]));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        runtime.set_destination(1, Some(Vec3::new(4.0, 0.0, 0.0)));
        runtime.set_destination(2, Some(Vec3::new(-4.0, 0.0, 0.0)));
        let mut closest = f32::INFINITY;
        for _ in 0..600 {
            runtime.step(1.0 / 60.0, &world, &|_| true);
            let a = runtime.agent_matrix(1).unwrap().w_axis.truncate();
            let b = runtime.agent_matrix(2).unwrap().w_axis.truncate();
            closest = closest.min(a.distance(b));
        }
        assert!(closest > 0.7, "{closest}");
        let a = runtime.agent_matrix(1).unwrap().w_axis.truncate();
        assert!(a.x > 3.0, "{a}");
    }

    /// Groups that go around the end of a wall together: two of them must
    /// not lean on each other at the corner for ever.
    #[test]
    fn a_group_gets_around_a_corner() {
        let mut left_behind = Vec::new();
        for case in 0..60u32 {
            let shift =
                |step: f32| Vec3::new(case as f32 % 7.0 * step, 0.0, case as f32 % 5.0 * step);
            let mut components = NavComponents::default();
            let settings = NavMeshAgentSettings {
                radius: 0.4,
                speed: 4.6,
                ..Default::default()
            };
            let mut places = BTreeMap::new();
            for agent in 0..5u32 {
                components.agents.insert(agent + 1, settings);
                // A clump, a row and two rows.
                let (x, z) = match case % 3 {
                    0 => (agent % 3, agent / 3),
                    1 => (agent, 0),
                    _ => (agent % 2, agent / 2),
                };
                let place = Vec3::new(-4.0 + x as f32 * 0.7, 0.0, 2.0 + z as f32 * 0.7);
                places.insert(agent + 1, place + shift(0.11));
            }
            let sources = [
                floor(Vec3::new(0.0, -0.1, 0.0), Vec3::new(12.0, 0.1, 12.0)),
                floor(Vec3::new(-5.0, 1.0, 0.0), Vec3::new(6.0, 1.0, 0.3)),
            ];
            let mut runtime = NavRuntime::new(&components, &sources);
            let world = world_of(places);
            runtime.step(1.0 / 60.0, &world, &|_| true);
            let to = Vec3::new(-3.0, 0.0, -4.0) + shift(0.13);
            for agent in 1..=5 {
                runtime.set_destination(agent, Some(to));
            }
            for _ in 0..60 * 12 {
                runtime.step(1.0 / 60.0, &world, &|_| true);
            }
            for agent in 1..=5 {
                let at = runtime.agent_matrix(agent).unwrap().w_axis.truncate();
                if at.z > -1.0 {
                    left_behind.push((case, agent, at));
                }
            }
        }
        assert!(
            left_behind.is_empty(),
            "{} of 300: {left_behind:?}",
            left_behind.len()
        );
    }

    /// Two plates with a gap between them; the ends of the link `edge`
    /// metres from their sides.
    #[test]
    fn links_begin_where_agents_can_stand() {
        let plate = |x: f32| floor(Vec3::new(x, -0.1, 0.0), Vec3::new(3.0, 0.1, 3.0));
        for edge in [0.0, 0.1, 0.25, 0.4, 0.5, 0.8, 1.4] {
            for side in [0.0, 2.9] {
                let mut components = NavComponents::default();
                components.agents.insert(1, NavMeshAgentSettings::default());
                let link = OffMeshLinkSettings {
                    start: Some(6),
                    end: Some(7),
                    ..Default::default()
                };
                components.links.insert(5, link);
                let mut runtime = NavRuntime::new(&components, &[plate(-4.0), plate(4.0)]);
                let world = world_of(BTreeMap::from([
                    (1, Vec3::new(-5.0, 0.0, 0.0)),
                    (6, Vec3::new(-1.0 - edge, 0.0, side)),
                    (7, Vec3::new(1.0 + edge, 0.0, side)),
                ]));
                runtime.step(1.0 / 60.0, &world, &|_| true);
                let to = Vec3::new(5.0, 0.0, 0.0);
                runtime.set_destination(1, Some(to));
                let mut crossed = false;
                for _ in 0..900 {
                    runtime.step(1.0 / 60.0, &world, &|_| true);
                    crossed |= runtime.status(1).unwrap().on_link;
                }
                let at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
                let status = runtime.status(1).unwrap();
                assert!(crossed && at.distance(to) < 0.2, "{edge} {side}: {at}");
                assert!(!status.has_path, "{edge} {side}: arrived");
            }
        }
    }

    #[test]
    fn an_agent_that_cannot_get_there_has_no_path() {
        let plate = |x: f32| floor(Vec3::new(x, -0.1, 0.0), Vec3::new(3.0, 0.1, 3.0));
        let mut components = NavComponents::default();
        components.agents.insert(1, NavMeshAgentSettings::default());
        let mut runtime = NavRuntime::new(&components, &[plate(-4.0), plate(4.0)]);
        let world = world_of(BTreeMap::from([(1, Vec3::new(-5.0, 0.0, 0.0))]));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        runtime.set_destination(1, Some(Vec3::new(5.0, 0.0, 0.0)));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        assert!(runtime.status(1).unwrap().has_path, "as near as it gets");
        for _ in 0..300 {
            runtime.step(1.0 / 60.0, &world, &|_| true);
        }
        assert!(!runtime.status(1).unwrap().has_path);
        // A way that leads over the edge is given up as well.
        let agent = &mut runtime.agents[0];
        agent.path = vec![
            PathPoint {
                position: agent.position,
                link: None,
            },
            PathPoint {
                position: Vec3::ZERO,
                link: None,
            },
        ];
        agent.corner = 1;
        agent.destination = None;
        for _ in 0..200 {
            runtime.step(1.0 / 60.0, &world, &|_| true);
        }
        assert!(!runtime.status(1).unwrap().has_path);
    }

    #[test]
    fn links_work_while_their_ends_are_in_the_game() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(6.0, 0.5, 6.0));
        let platform = floor(Vec3::new(10.0, 2.5, 0.0), Vec3::new(2.0, 0.5, 2.0));
        let mut components = NavComponents::default();
        components.agents.insert(1, NavMeshAgentSettings::default());
        components.links.insert(
            5,
            OffMeshLinkSettings {
                start: Some(6),
                end: Some(7),
                ..Default::default()
            },
        );
        let mut runtime = NavRuntime::new(&components, &[ground, platform]);
        let agent = (1, Vec3::new(-3.0, 0.0, 0.0));
        let start = (6, Vec3::new(5.0, 0.0, 0.0));
        let end = (7, Vec3::new(9.0, 3.0, 0.0));
        let off = world_of(BTreeMap::from([agent, start]));
        let on = world_of(BTreeMap::from([agent, start, end]));
        let up = Vec3::new(10.0, 3.0, 0.0);
        let walk = |runtime: &mut NavRuntime,
                    world: &dyn Fn(u32) -> Option<Mat4>,
                    alive: &dyn Fn(u32) -> bool| {
            let mut crossed = false;
            for _ in 0..600 {
                runtime.step(1.0 / 60.0, world, alive);
                crossed |= runtime.status(1).unwrap().on_link;
            }
            let at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
            (crossed, at.y > 2.5)
        };
        // One end is off at the start: the agent waits below.
        runtime.step(1.0 / 60.0, &off, &|_| true);
        runtime.set_destination(1, Some(up));
        assert_eq!(walk(&mut runtime, &off, &|_| true), (false, false));
        // It comes in: the agent goes on by itself.
        assert_eq!(walk(&mut runtime, &on, &|_| true), (true, true));
        let at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
        assert!(at.distance(up) < 0.2, "{at}");
        // Off again: the way back is closed, until the end returns.
        let down = Vec3::new(-3.0, 0.0, 0.0);
        runtime.set_destination(1, Some(down));
        assert_eq!(walk(&mut runtime, &off, &|_| true), (false, true));
        // The object of the link itself is off: closed as well.
        assert_eq!(walk(&mut runtime, &on, &|id| id != 5), (false, true));
        assert_eq!(walk(&mut runtime, &on, &|_| true), (true, false));
        let at = runtime.agent_matrix(1).unwrap().w_axis.truncate();
        assert!(at.distance(down) < 0.2, "{at}");
    }

    #[test]
    fn carving_obstacles_block_floors_and_paths() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(6.0, 0.5, 6.0));
        let mut components = NavComponents::default();
        components.agents.insert(1, NavMeshAgentSettings::default());
        components.obstacles.insert(
            3,
            NavMeshObstacleSettings {
                size: [1.0, 2.0, 8.0],
                carve: true,
                carve_only_stationary: false,
                ..Default::default()
            },
        );
        let mut runtime = NavRuntime::new(&components, &[ground]);
        let world = world_of(BTreeMap::from([
            (1, Vec3::new(-3.0, 0.0, 0.0)),
            (3, Vec3::new(0.0, 1.0, -1.0)),
        ]));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        assert!(runtime.blocked.iter().any(|blocked| *blocked));
        assert!(runtime
            .mesh
            .nearest(Vec3::new(0.0, 0.0, -1.0), 0.2, &runtime.blocked)
            .is_none());
        runtime.set_destination(1, Some(Vec3::new(3.0, 0.0, -1.0)));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        let path = &runtime.agents[0].path;
        assert!(path.iter().any(|point| point.position.z > 3.0), "{path:?}");
        // What is known of the floors is what a look at them tells.
        let same = |runtime: &NavRuntime| {
            let (mesh, blocked) = (&runtime.mesh, &runtime.blocked);
            let open = |node: usize| mesh.walkable[node] && !blocked[node];
            let all = (0..mesh.heights.len()).filter(|node| open(*node));
            all.fold(0, |count, node| {
                let beside = mesh.neighbours(node, &open).map(number);
                assert_eq!(runtime.ways().0[node], beside);
                count + 1
            })
        };
        let carved = same(&runtime);
        // Without the obstacle the floors are whole again.
        let world = world_of(BTreeMap::from([(1, Vec3::new(-3.0, 0.0, 0.0))]));
        runtime.step(1.0 / 60.0, &world, &|_| true);
        assert!(same(&runtime) > carved);
    }

    #[test]
    fn many_agents_get_their_paths_in_turn() {
        let ground = floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(30.0, 0.5, 30.0));
        // A wall across the floor: every search visits most of it.
        let wall = floor(Vec3::new(0.0, 1.0, -2.0), Vec3::new(0.5, 1.0, 28.0));
        let mut components = NavComponents::default();
        let mut places = BTreeMap::new();
        for id in 1..=10 {
            components
                .agents
                .insert(id, NavMeshAgentSettings::default());
            places.insert(id, Vec3::new(-20.0, 0.0, -27.0 + id as f32 * 2.0));
        }
        let mut runtime = NavRuntime::new(&components, &[ground, wall]);
        let world = world_of(places);
        let step = |runtime: &mut NavRuntime| runtime.step(1.0 / 60.0, &world, &|_| true);
        step(&mut runtime);
        for id in 1..=10 {
            runtime.set_destination(id, Some(Vec3::new(20.0, 0.0, -20.0)));
        }
        let planned = |runtime: &NavRuntime| {
            let agents = runtime.agents.iter();
            agents.filter(|agent| !agent.path.is_empty()).count()
        };
        let mut steps = 0;
        while planned(&runtime) < 10 {
            let before = planned(&runtime);
            step(&mut runtime);
            steps += 1;
            assert!(planned(&runtime) > before, "every step finds a path");
            // Those that wait are under way for scripts too.
            for id in 1..=10 {
                let status = runtime.status(id).unwrap();
                assert!(status.has_path && status.remaining_distance > 30.0);
            }
        }
        assert!((2..=10).contains(&steps), "{steps}");
        // An agent stopped while it waits does not go anywhere.
        runtime.set_destination(1, Some(Vec3::new(20.0, 0.0, 20.0)));
        runtime.set_destination(1, None);
        step(&mut runtime);
        assert!(!runtime.status(1).unwrap().has_path);
    }

    /// Agents that go from place to place among pillars, and where they are
    /// after some steps, to the bit.
    fn crowd(count: u32, steps: u32) -> (Vec<[u32; 3]>, f64) {
        let mut solids = vec![floor(Vec3::new(0.0, -0.5, 0.0), Vec3::new(50.0, 0.5, 50.0))];
        solids.extend((0..100).map(|at| {
            let place = Vec3::new(
                (at % 10) as f32 * 10.0 - 45.0,
                1.0,
                (at / 10) as f32 * 10.0 - 45.0,
            );
            floor(place, Vec3::new(0.5, 1.0, 0.5))
        }));
        let mut components = NavComponents::default();
        let mut places = BTreeMap::new();
        for id in 1..=count {
            components
                .agents
                .insert(id, NavMeshAgentSettings::default());
            let (x, z) = ((id * 37 % 97) as f32 - 48.0, (id * 61 % 89) as f32 - 44.0);
            places.insert(id, Vec3::new(x + 0.3, 1.0, z + 0.2));
        }
        let mut runtime = NavRuntime::new(&components, &solids);
        let world = world_of(places);
        let mut time = 0.0;
        for step in 0..steps {
            for id in (1..=count).filter(|id| (id + step) % 300 == 0 || step == 0) {
                let (x, z) = ((id * 53 + step) % 93, (id * 29 + step * 3) % 91);
                let to = Vec3::new(x as f32 - 46.0, 0.0, z as f32 - 45.0);
                runtime.set_destination(id, Some(to));
            }
            let start = std::time::Instant::now();
            runtime.step(1.0 / 60.0, &world, &|_| true);
            time += start.elapsed().as_secs_f64() * 1000.0;
        }
        let places = runtime
            .agents
            .iter()
            .map(|agent| agent.position.to_array().map(f32::to_bits));
        (places.collect(), time / f64::from(steps))
    }

    /// `cargo test --release -p axiom-game agents_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn agents_cost() {
        for count in [100, 500, 1000] {
            let (places, time) = crowd(count, 300);
            let sum = places.iter().flatten().fold(0u64, |sum, part| {
                sum.wrapping_mul(31).wrapping_add(u64::from(*part))
            });
            println!("{count} agents: {time:.2} ms a step ({sum:x})");
        }
    }

    #[test]
    fn components_are_validated_and_renumbered() {
        let mut components = components();
        components.links.insert(
            4,
            OffMeshLinkSettings {
                start: Some(1),
                end: Some(9),
                ..Default::default()
            },
        );
        assert!(components.validate(|id| [1, 4, 9].contains(&id)).is_ok());
        assert!(components.validate(|id| id != 9).is_err(), "unknown target");
        let mut both = components.clone();
        both.obstacles.insert(1, Default::default());
        both.validate(|_| true).unwrap();
        let mut bad = components.clone();
        bad.agents.get_mut(&1).unwrap().radius = 0.0;
        assert!(bad.validate(|_| true).is_err());
        let copied = components.rekey(|id| match id {
            1 => Some(11),
            4 => Some(14),
            _ => None,
        });
        assert_eq!(copied.agents[&11].target, Some(9), "outside reference kept");
        assert_eq!(copied.links[&14].start, Some(11));
        assert_eq!(copied.links[&14].end, Some(9));
        components.retain(|id| id != 9);
        assert_eq!(components.agents[&1].target, None);
        assert!(components
            .set(
                1,
                NavComponentKind::NavMeshAgent,
                Some(Some(serde_json::json!({"speed": 2.0})))
            )
            .is_ok());
        assert_eq!(components.agents[&1].speed, 2.0);
        assert_eq!(
            components.get(1, NavComponentKind::NavMeshAgent)["speed"],
            2.0
        );
        assert!(components
            .set(1, NavComponentKind::OffMeshLink, None)
            .is_err());
        assert_eq!(
            NavComponentKind::parse("off_mesh_link"),
            Some(NavComponentKind::OffMeshLink)
        );
    }
}
