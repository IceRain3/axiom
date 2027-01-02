//! Read-only spatial queries on the current native collider column.
use crate::index::BodyIndex;
use crate::index::Bounds;
use crate::parts::Owners;
use crate::shapes::{self, Shapes};
use crate::{ccd, Body3d, ColliderShape, MAX_POSITION};
use axiom_core::{Error, PluginContext, Result, Services};
use axiom_runtime::{Column, World};
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BinaryHeap;

pub const MAX_DISTANCE: f32 = 10000.0;
pub const MAX_OVERLAP_RESULTS: usize = 64;
/// How far behind its start a ray must be inside too to have begun inside.
const SURFACE: f64 = 1e-3;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    #[default]
    All,
    Static,
    Dynamic,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub kind: BodyKind,
    pub exclude: Option<u32>,
    /// Query membership mask; independent of physical response masks.
    pub layers: u32,
    /// Leave trigger zones out.
    pub solid_only: bool,
    /// Leave out colliders a ray starts inside of (for casts only), like
    /// the one around a first person camera. One it starts on the surface
    /// of, going in, is hit.
    pub skip_inside: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            kind: BodyKind::All,
            exclude: None,
            layers: u32::MAX,
            solid_only: false,
            skip_inside: false,
        }
    }
}

impl Filter {
    /// Parts of a body are left out with it and are dynamic like it.
    fn accepts(self, id: u32, body: &Body3d, bodies: &Column<Body3d>, owners: &Owners) -> bool {
        self.exclude != Some(id)
            && self.exclude != Some(owners.owner(id))
            && self.layers & body.collision.layers != 0
            && !(self.solid_only && body.trigger)
            && match self.kind {
                BodyKind::All => true,
                BodyKind::Static => !owners.dynamic(id, body, bodies),
                BodyKind::Dynamic => owners.dynamic(id, body, bodies),
            }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ray {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub distance: f32,
    #[serde(default)]
    pub filter: Filter,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SphereCast {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub distance: f32,
    pub radius: f32,
    #[serde(default)]
    pub filter: Filter,
}

fn default_limit() -> usize {
    MAX_OVERLAP_RESULTS
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SphereOverlap {
    pub center: [f32; 3],
    pub radius: f32,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub filter: Filter,
}

/// Position is the moving query center, not the surface contact point for
/// sphere casts. Initial overlaps have zero distance and a zero normal.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub id: u32,
    pub distance: f64,
    pub position: [f64; 3],
    pub normal: [f64; 3],
    pub initial_overlap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overlap {
    pub total: usize,
    pub ids: Vec<u32>,
}

fn position(value: [f32; 3]) -> Result<DVec3> {
    if value
        .iter()
        .any(|v| !(-MAX_POSITION..=MAX_POSITION).contains(v))
    {
        return Err(Error("invalid query position".into()));
    }
    Ok(Vec3::from_array(value).as_dvec3())
}

fn radius(value: f32) -> Result<f64> {
    if !(0.005..=500.0).contains(&value) {
        return Err(Error("invalid query radius".into()));
    }
    Ok(f64::from(value))
}

fn direction(value: [f32; 3], distance: f32) -> Result<DVec3> {
    let v = position(value)?;
    if v.length_squared() < 1e-12 || !(0.001..=MAX_DISTANCE).contains(&distance) {
        return Err(Error("invalid query direction or distance".into()));
    }
    Ok(v.normalize())
}

fn center(body: &Body3d) -> DVec3 {
    Vec3::from_array(body.position).as_dvec3()
}

fn extents(body: &Body3d) -> DVec3 {
    Vec3::from_array(body.half_extents).as_dvec3()
}

fn overlaps(origin: DVec3, radius: f64, body: &Body3d, shapes: &Shapes) -> bool {
    let relative = origin - center(body);
    match body.shape {
        ColliderShape::Capsule => {
            let (p, q, r) = shapes::round(body);
            let point = origin.as_vec3();
            let closest = shapes::closest_on_segment(p, q, point);
            f64::from(closest.distance(point)) <= radius + f64::from(r)
        }
        ColliderShape::Mesh | ColliderShape::Terrain | ColliderShape::Convex => {
            let probe =
                Body3d::dynamic_sphere(origin.as_vec3().to_array(), radius.max(1e-4) as f32);
            shapes::contact(body, &probe, shapes, 0.0).is_some()
        }
        ColliderShape::Box => {
            let e = extents(body);
            let local = body.orientation().as_dquat().conjugate() * relative;
            (local - local.clamp(-e, e)).length_squared() <= radius * radius
        }
        ColliderShape::Sphere => relative.length_squared() <= (radius + extents(body).x).powi(2),
        ColliderShape::None => false,
    }
}

// Unit direction; stable roots with a geometric perpendicular-distance test.
fn ray_sphere(origin: DVec3, dir: DVec3, r: f64) -> Option<(f64, DVec3)> {
    let along = -origin.dot(dir);
    if along < 0.0 {
        return None;
    }
    let perpendicular = origin + dir * along;
    let h2 = r * r - perpendicular.length_squared();
    if h2 < 0.0 {
        return None;
    }
    let t = (origin.length_squared() - r * r) / (along + h2.sqrt());
    if !t.is_finite() || t < 0.0 {
        return None;
    }
    Some((t, (origin + dir * t).normalize_or_zero()))
}

fn ray_box(origin: DVec3, dir: DVec3, e: DVec3) -> Option<(f64, DVec3)> {
    let mut enter = 0.0f64;
    let mut exit = f64::INFINITY;
    let mut normal = DVec3::ZERO;
    for axis in 0..3 {
        if dir[axis] == 0.0 {
            if origin[axis].abs() > e[axis] {
                return None;
            }
            continue;
        }
        let a = (-e[axis] - origin[axis]) / dir[axis];
        let b = (e[axis] - origin[axis]) / dir[axis];
        if a.min(b) > enter {
            enter = a.min(b);
            normal = DVec3::ZERO;
            normal[axis] = -dir[axis].signum();
        }
        exit = exit.min(a.max(b));
        if exit < enter {
            return None;
        }
    }
    Some((enter, normal))
}

/// A ray (from `origin`, relative to the segment start) against a capsule
/// along `axis` with radius `r`.
fn ray_capsule(origin: DVec3, dir: DVec3, axis: DVec3, r: f64) -> Option<(f64, DVec3)> {
    let mut best: Option<(f64, DVec3)> = None;
    let mut keep = |hit: Option<(f64, DVec3)>| {
        if let Some(hit) = hit {
            if best.is_none_or(|old| hit.0 < old.0) {
                best = Some(hit);
            }
        }
    };
    keep(ray_sphere(origin, dir, r));
    keep(ray_sphere(origin - axis, dir, r));
    let length = axis.length();
    if length > 1e-9 {
        let n = axis / length;
        // Infinite cylinder, then within the segment.
        let o = origin - n * origin.dot(n);
        let d = dir - n * dir.dot(n);
        let a = d.length_squared();
        if a > 1e-12 {
            let b = o.dot(d);
            let c = o.length_squared() - r * r;
            let disc = b * b - a * c;
            if disc >= 0.0 {
                let t = (-b - disc.sqrt()) / a;
                if t >= 0.0 {
                    let along = (origin + dir * t).dot(n);
                    if (0.0..=length).contains(&along) {
                        let point = origin + dir * t;
                        keep(Some((t, (point - n * along).normalize_or_zero())));
                    }
                }
            }
        }
    }
    best
}

/// A ray (radius 0) or a moving sphere against a static mesh: exact for
/// rays; spheres are marched in half-radius steps and refined.
fn mesh_cast(
    shapes: &Shapes,
    body: &Body3d,
    origin: DVec3,
    dir: DVec3,
    distance: f32,
    radius: f64,
) -> Option<(f64, DVec3)> {
    let mesh = shapes.get(body.mesh)?;
    if radius == 0.0 {
        // Hulls turn, triangles do not.
        let turn = body.orientation().as_dquat();
        let local = (turn.conjugate() * (origin - center(body))).as_vec3();
        return mesh
            .raycast(local, (turn.conjugate() * dir).as_vec3(), distance)
            .map(|(t, n)| (f64::from(t), turn * n.as_dvec3()));
    }
    let probe = |t: f64| {
        let at = origin + dir * t;
        let sphere = Body3d::dynamic_sphere(at.as_vec3().to_array(), radius as f32);
        shapes::contact(body, &sphere, shapes, 0.0)
    };
    let step = (radius * 0.5).max(0.01);
    let steps = ((f64::from(distance) / step).ceil() as usize).min(20_000);
    let mut previous = 0.0;
    for index in 1..=steps {
        let t = (index as f64 * step).min(f64::from(distance));
        if probe(t).is_some() {
            let (mut lo, mut hi) = (previous, t);
            for _ in 0..16 {
                let mid = (lo + hi) * 0.5;
                if probe(mid).is_some() {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let normal = probe(hi).map_or(DVec3::ZERO, |contact| contact.normal.as_dvec3());
            return Some((hi, normal));
        }
        previous = t;
    }
    None
}

fn cast(
    world: &World,
    origin: DVec3,
    dir: DVec3,
    distance: f32,
    radius: f64,
    filter: Filter,
) -> Result<Option<Hit>> {
    let mut best: Option<Hit> = None;
    cast_each(world, origin, dir, distance, radius, filter, |hit| {
        if best.as_ref().is_none_or(|old| nearer(&hit, old)) {
            best = Some(hit);
        }
        best.map_or(f64::INFINITY, |best| best.distance)
    })?;
    Ok(best)
}

fn nearer(a: &Hit, b: &Hit) -> bool {
    a.distance
        .total_cmp(&b.distance)
        .then(a.id.cmp(&b.id))
        .is_lt()
}

/// Where a ray (radius 0) or moving sphere from outside meets one body: how
/// far, and the normal there.
pub(crate) fn cast_at(
    shapes: &Shapes,
    body: &Body3d,
    origin: DVec3,
    dir: DVec3,
    distance: f32,
    radius: f64,
) -> Option<(f64, DVec3)> {
    let relative = origin - center(body);
    match body.shape {
        ColliderShape::Capsule => {
            let (p, q, r) = shapes::round(body);
            ray_capsule(
                origin - p.as_dvec3(),
                dir,
                (q - p).as_dvec3(),
                radius + f64::from(r),
            )
        }
        ColliderShape::Mesh | ColliderShape::Terrain | ColliderShape::Convex => {
            mesh_cast(shapes, body, origin, dir, distance, radius)
        }
        ColliderShape::None => None,
        ColliderShape::Sphere => ray_sphere(relative, dir, radius + extents(body).x),
        ColliderShape::Box if radius == 0.0 => {
            let rotation = body.orientation().as_dquat();
            ray_box(
                rotation.conjugate() * relative,
                rotation.conjugate() * dir,
                extents(body),
            )
            .map(|(distance, normal)| (distance, rotation * normal))
        }
        ColliderShape::Box => ccd::sweep_sphere_box(
            origin.as_vec3(),
            (dir * f64::from(distance)).as_vec3(),
            radius as f32,
            body,
        )
        .map(|(fraction, normal)| (f64::from(fraction) * f64::from(distance), normal.as_dvec3())),
    }
}

/// Visit the colliders a ray (radius 0) or moving sphere hits; `visit`
/// tells how far hits still matter.
fn cast_each(
    world: &World,
    origin: DVec3,
    dir: DVec3,
    distance: f32,
    radius: f64,
    filter: Filter,
    visit: impl FnMut(Hit) -> f64,
) -> Result<()> {
    let shapes = Shapes::of(world.components());
    let owners = Owners::of(world.components());
    crate::index::with(world, |index, bodies| {
        let among = (index, bodies, &*shapes, &owners);
        cast_among(among, origin, dir, distance, radius, filter, visit);
    })
}

/// [`cast_each`] with all it needs at hand.
fn cast_among(
    (index, bodies, shapes, owners): (&BodyIndex, &Column<Body3d>, &Shapes, &Owners),
    origin: DVec3,
    dir: DVec3,
    distance: f32,
    radius: f64,
    filter: Filter,
    mut visit: impl FnMut(Hit) -> f64,
) {
    let far = f64::from(distance);
    index.cast(origin, dir, far, radius, |at| {
        let (id, body) = (bodies.ids()[at], &bodies.values()[at]);
        if !filter.accepts(id, body, bodies, owners) {
            return far;
        }
        let initial_overlap = overlaps(origin, radius, body, shapes);
        if initial_overlap
            && filter.skip_inside
            && overlaps(origin - dir * SURFACE, radius, body, shapes)
        {
            return far;
        }
        let contact = if initial_overlap {
            Some((0.0, DVec3::ZERO))
        } else {
            cast_at(shapes, body, origin, dir, distance, radius)
        };
        let Some((t, normal)) = contact else {
            return far;
        };
        if t > f64::from(distance) {
            return far;
        }
        visit(Hit {
            id,
            distance: t,
            position: (origin + dir * t).to_array(),
            normal: normal.to_array(),
            initial_overlap,
        })
    });
}

/// Every collider a ray hits, nearest first (at most
/// [`MAX_OVERLAP_RESULTS`]).
pub fn raycast_all(world: &World, query: Ray) -> Result<Vec<Hit>> {
    let origin = position(query.origin)?;
    let dir = direction(query.direction, query.distance)?;
    let mut hits = Vec::new();
    cast_each(
        world,
        origin,
        dir,
        query.distance,
        0.0,
        query.filter,
        |hit| {
            hits.push(hit);
            f64::INFINITY
        },
    )?;
    hits.sort_by(|a, b| a.distance.total_cmp(&b.distance).then(a.id.cmp(&b.id)));
    hits.truncate(MAX_OVERLAP_RESULTS);
    Ok(hits)
}

/// Closest hit against either collider type, without stepping the world.
pub fn raycast(world: &World, query: Ray) -> Result<Option<Hit>> {
    let origin = position(query.origin)?;
    let dir = direction(query.direction, query.distance)?;
    cast(world, origin, dir, query.distance, 0.0, query.filter)
}

/// The closest hit of each ray, as [`raycast`] finds them one by one, but the
/// world is looked up once, and many are shared among threads.
pub fn raycast_many(world: &World, rays: &[Ray]) -> Result<Vec<Option<Hit>>> {
    let shapes = Shapes::of(world.components());
    let owners = Owners::of(world.components());
    crate::index::with(world, |index, bodies| {
        let among = (index, bodies, &*shapes, &owners);
        let one = |ray: &Ray| {
            let origin = position(ray.origin)?;
            let dir = direction(ray.direction, ray.distance)?;
            let mut best: Option<Hit> = None;
            cast_among(among, origin, dir, ray.distance, 0.0, ray.filter, |hit| {
                if best.as_ref().is_none_or(|old| nearer(&hit, old)) {
                    best = Some(hit);
                }
                best.map_or(f64::INFINITY, |best| best.distance)
            });
            Ok(best)
        };
        if rays.len() < 256 {
            rays.iter().map(one).collect()
        } else {
            rays.par_iter().with_min_len(64).map(one).collect()
        }
    })?
}

/// Closest hit for a moving sphere against the current (frozen) collider poses.
pub fn sphere_cast(world: &World, query: SphereCast) -> Result<Option<Hit>> {
    let origin = position(query.origin)?;
    let dir = direction(query.direction, query.distance)?;
    cast(
        world,
        origin,
        dir,
        query.distance,
        radius(query.radius)?,
        query.filter,
    )
}

/// Count all touching/intersecting colliders; return the lowest IDs up to limit.
pub fn overlap_sphere(world: &World, query: SphereOverlap) -> Result<Overlap> {
    let origin = position(query.center)?;
    let radius = radius(query.radius)?;
    if !(1..=MAX_OVERLAP_RESULTS).contains(&query.limit) {
        return Err(Error("invalid overlap result limit".into()));
    }
    let shapes = Shapes::of(world.components());
    let owners = Owners::of(world.components());
    let mut total = 0;
    let mut ids = BinaryHeap::with_capacity(query.limit);
    let around = Bounds::around(origin.as_vec3(), Vec3::splat(query.radius)).grown(2e-3);
    crate::index::with(world, |index, bodies| {
        index.each(&around, |at| {
            let (id, body) = (bodies.ids()[at], &bodies.values()[at]);
            if query.filter.accepts(id, body, bodies, &owners)
                && overlaps(origin, radius, body, &shapes)
            {
                total += 1;
                if ids.len() < query.limit {
                    ids.push(id);
                } else if ids.peek().is_some_and(|&last| id < last) {
                    ids.pop();
                    ids.push(id);
                }
            }
        });
    })?;
    Ok(Overlap {
        total,
        ids: ids.into_sorted_vec(),
    })
}

fn world(services: &Services) -> Result<&World> {
    services
        .get::<World>()
        .ok_or_else(|| Error("missing world".into()))
}

fn parse<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|e| Error(e.to_string()))
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    let vector = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-MAX_POSITION,"maximum":MAX_POSITION}});
    let filter = json!({"type":"object","additionalProperties":false,"properties":{
        "kind":{"type":"string","enum":["all","static","dynamic"],"default":"all"},
        "exclude":{"anyOf":[{"type":"null"},{"type":"integer","minimum":0,"maximum":u32::MAX}]},
        "layers":{"type":"integer","minimum":0,"maximum":u32::MAX,"default":u32::MAX},
        "solid_only":{"type":"boolean","default":false},
        "skip_inside":{"type":"boolean","default":false}
    }});
    let radius = json!({"type":"number","minimum":0.005,"maximum":500});
    let mut ray = json!({"type":"object","additionalProperties":false,"required":["origin","direction","distance"],
        "properties":{"origin":vector,"direction":vector,"distance":{"type":"number","minimum":0.001,"maximum":MAX_DISTANCE},"filter":filter}});
    let mut sphere = ray.clone();
    sphere["required"] = json!(["origin", "direction", "distance", "radius"]);
    sphere["properties"]["radius"] = radius.clone();
    let hit = json!({"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,
        "required":["id","distance","position","normal","initial_overlap"],"properties":{
            "id":{"type":"integer"},"distance":{"type":"number","minimum":0},
            "position":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}},
            "normal":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}},
            "initial_overlap":{"type":"boolean"}}}]});
    context.read_command(
        "raycast",
        "Read-only nearest ray hit; normalized direction, zero distance for initial overlaps.",
        std::mem::take(&mut ray),
        hit.clone(),
        |services, input| Ok(json!(raycast(world(services)?, parse(input)?)?)),
    )?;
    context.read_command(
        "sphere_cast",
        "Read-only nearest swept sphere hit against current box/sphere poses.",
        sphere,
        hit,
        |services, input| Ok(json!(sphere_cast(world(services)?, parse(input)?)?)),
    )?;
    context.read_command("overlap_sphere", "Count sphere overlaps and return up to 64 sorted entity IDs.",
        json!({"type":"object","additionalProperties":false,"required":["center","radius"],
            "properties":{"center":vector,"radius":radius,"limit":{"type":"integer","minimum":1,"maximum":MAX_OVERLAP_RESULTS},"filter":filter}}),
        json!({"type":"object","required":["total","ids"],"properties":{"total":{"type":"integer"},"ids":{"type":"array","maxItems":MAX_OVERLAP_RESULTS,"items":{"type":"integer"}}}}),
        |services, input| Ok(json!(overlap_sphere(world(services)?, parse(input)?)?)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BODY_COMPONENT;
    use crate::{initialize, PhysicsPlugin};
    use axiom_core::Engine;
    use axiom_runtime::RuntimePlugin;

    fn add(world: &mut World, body: Body3d) -> u32 {
        let id = world
            .spawn("query target".into(), [0.0; 2], [0.0; 2])
            .unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    fn ray() -> Ray {
        Ray {
            origin: [0.0; 3],
            direction: [2.0, 0.0, 0.0],
            distance: 10.0,
            filter: Filter::default(),
        }
    }

    #[test]
    fn nearest_ray_filter_range_and_no_mutation() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let far = add(&mut world, Body3d::fixed([6.0, 0.0, 0.0], [1.0; 3]));
        let near = add(&mut world, Body3d::dynamic_sphere([3.0, 0.0, 0.0], 0.5));
        let hit = raycast(&world, ray()).unwrap().unwrap();
        assert_eq!(hit.id, near);
        assert_eq!(hit.distance, 2.5);
        assert_eq!(hit.normal, [-1.0, 0.0, 0.0]);
        let mut query = ray();
        query.filter.kind = BodyKind::Static;
        assert_eq!(raycast(&world, query).unwrap().unwrap().id, far);
        query.filter = Filter {
            exclude: Some(near),
            ..Default::default()
        };
        assert_eq!(raycast(&world, query).unwrap().unwrap().distance, 5.0);
        query.distance = 4.0;
        assert!(raycast(&world, query).unwrap().is_none());
        assert_eq!(world.tick(), 0);
        assert_eq!(
            world
                .components()
                .column::<Body3d>(BODY_COMPONENT)
                .unwrap()
                .get(near)
                .unwrap()
                .position,
            [3.0, 0.0, 0.0]
        );
    }

    #[test]
    fn query_layers_include_nonresponding_colliders() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let mut sensor = Body3d::fixed_sphere([3.0, 0.0, 0.0], 0.5);
        sensor.collision = crate::CollisionFilter { layers: 2, mask: 0 };
        let sensor_id = add(&mut world, sensor);
        let solid = add(&mut world, Body3d::fixed([6.0, 0.0, 0.0], [0.5; 3]));
        let mut query = ray();
        query.filter.layers = 1;
        assert_eq!(raycast(&world, query).unwrap().unwrap().id, solid);
        query.filter.layers = 2;
        assert_eq!(raycast(&world, query).unwrap().unwrap().id, sensor_id);
        let overlap = overlap_sphere(
            &world,
            SphereOverlap {
                center: [3.0, 0.0, 0.0],
                radius: 1.0,
                limit: 64,
                filter: query.filter,
            },
        )
        .unwrap();
        assert_eq!(overlap.ids, [sensor_id]);
        query.filter.layers = 0;
        assert!(raycast(&world, query).unwrap().is_none());
        let old: Filter = serde_json::from_str("{}").unwrap();
        assert_eq!(old.layers, u32::MAX);
    }

    #[test]
    fn initial_overlap_and_stable_tie() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let first = add(&mut world, Body3d::fixed([0.0; 3], [1.0; 3]));
        add(&mut world, Body3d::fixed_sphere([0.0; 3], 1.0));
        let hit = raycast(&world, ray()).unwrap().unwrap();
        assert_eq!(hit.id, first);
        assert!(hit.initial_overlap);
        assert_eq!(hit.distance, 0.0);
        assert_eq!(hit.normal, [0.0; 3]);
    }

    #[test]
    fn rays_from_inside_a_collider_can_leave_it_out() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let mut capsule = Body3d::fixed([0.0; 3], [0.5, 1.0, 0.5]);
        capsule.shape = ColliderShape::Capsule;
        let around = [
            Body3d::fixed([0.0; 3], [1.0; 3]),
            Body3d::fixed_sphere([0.0; 3], 1.0),
            capsule,
        ];
        let wall = add(&mut world, Body3d::fixed([5.0, 0.0, 0.0], [0.5; 3]));
        for body in around {
            let id = add(&mut world, body);
            let cast = |x: f32, skip_inside: bool| {
                let query = Ray {
                    origin: [x, 0.0, 0.0],
                    filter: Filter {
                        skip_inside,
                        ..ray().filter
                    },
                    ..ray()
                };
                let first = raycast(&world, query).unwrap().unwrap().id;
                assert_eq!(raycast_all(&world, query).unwrap()[0].id, first);
                first
            };
            assert_eq!(cast(0.0, false), id);
            assert_eq!(cast(0.0, true), wall);
            // From outside and from its very surface it is hit.
            assert_eq!(cast(-3.0, true), id);
            assert_eq!(cast(-body.half_extents[0], true), id);
            world.despawn(id).unwrap();
        }
    }

    #[test]
    fn ray_parallel_miss_and_surface_tangent() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        add(&mut world, Body3d::fixed([3.0, 2.0, 0.0], [0.5; 3]));
        let sphere = add(&mut world, Body3d::fixed_sphere([6.0, 1.0, 0.0], 1.0));
        let hit = raycast(&world, ray()).unwrap().unwrap();
        assert_eq!(hit.id, sphere);
        assert_eq!(hit.distance, 6.0);
        assert_eq!(hit.normal, [0.0, -1.0, 0.0]);
    }

    #[test]
    fn overlap_is_exact_bounded_sorted_and_counts_all() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let first = add(&mut world, Body3d::fixed_sphere([0.0; 3], 0.5));
        add(&mut world, Body3d::fixed([0.9, 0.9, 0.0], [0.5; 3]));
        let third = add(&mut world, Body3d::fixed([1.0, 0.0, 0.0], [0.5; 3]));
        let mut query = SphereOverlap {
            center: [0.0; 3],
            radius: 0.5,
            limit: 1,
            filter: Filter::default(),
        };
        assert_eq!(
            overlap_sphere(&world, query).unwrap(),
            Overlap {
                total: 2,
                ids: vec![first]
            }
        );
        query.limit = 2;
        assert_eq!(
            overlap_sphere(&world, query).unwrap().ids,
            vec![first, third]
        );
    }

    #[test]
    fn sphere_cast_uses_rounded_box_and_expanded_sphere() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let box_id = add(&mut world, Body3d::fixed([3.0, 0.0, 0.0], [0.5; 3]));
        let sphere_id = add(&mut world, Body3d::dynamic_sphere([6.0, 0.0, 0.0], 0.5));
        let mut query = SphereCast {
            origin: [0.0; 3],
            direction: [1.0, 0.0, 0.0],
            distance: 10.0,
            radius: 0.5,
            filter: Filter::default(),
        };
        let hit = sphere_cast(&world, query).unwrap().unwrap();
        assert_eq!(hit.id, box_id);
        assert!((hit.distance - 2.0).abs() < 1e-5);
        query.filter.exclude = Some(box_id);
        let hit = sphere_cast(&world, query).unwrap().unwrap();
        assert_eq!(hit.id, sphere_id);
        assert!((hit.distance - 5.0).abs() < 1e-6);
        query.filter = Filter::default();
        query.origin = [0.0, 0.9, 0.9];
        assert!(sphere_cast(&world, query).unwrap().is_none());
    }

    #[test]
    fn reflected_queries_and_rejected_inputs() {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(PhysicsPlugin)
            .unwrap();
        engine.invoke("physics.initialize", json!({})).unwrap();
        let id = add(
            engine.services_mut().get_mut::<World>().unwrap(),
            Body3d::fixed([3.0, 0.0, 0.0], [0.5; 3]),
        );
        let hit = engine.invoke("physics.raycast", json!(ray())).unwrap();
        assert_eq!(hit["id"], id);
        assert_eq!(hit["distance"], 2.5);
        let hits = engine
            .invoke(
                "physics.overlap_sphere",
                json!({"center":[3,0,0],"radius":1}),
            )
            .unwrap();
        assert_eq!(hits["ids"], json!([id]));
        assert!(
            engine
                .invoke(
                    "physics.sphere_cast",
                    json!({"origin":[0,0,0],"direction":[1,0,0],"distance":10,"radius":0.5})
                )
                .unwrap()["distance"]
                .as_f64()
                .unwrap()
                < 2.01
        );
        let world = engine.services().get::<World>().unwrap();
        let mut invalid = ray();
        invalid.direction = [0.0; 3];
        assert!(raycast(world, invalid).is_err());
        invalid.direction = [f32::NAN, 0.0, 0.0];
        assert!(raycast(world, invalid).is_err());
        assert_eq!(world.tick(), 0);
    }
}
