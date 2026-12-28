//! Cloth on an object's mesh: one particle per distinct vertex position,
//! stretch constraints along triangle edges and bend constraints across
//! shared edges (position-based dynamics, several substeps per tick).
//! Pinned particles follow the object; the rest fall, blow in Wind Zones
//! and collide with sphere, capsule and box colliders.
use crate::effects::WindZoneSettings;
use crate::physics::{ClothPin, ClothSettings};
use axiom_core::{Error, Result};
use axiom_physics::{Body3d, ColliderShape};
use glam::{Mat4, Quat, Vec3};
use std::collections::BTreeMap;

pub const MAX_CLOTH_VERTICES: usize = 4096;

/// A vertex of a cloth mesh (same layout as an asset mesh vertex).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// The object's mesh a Cloth simulates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

/// Two particles kept `rest` apart. `a` and `b` take these shares of a
/// correction: none for a pinned one, half each for two free ones.
#[derive(Debug, Clone, Copy)]
struct Link {
    a: u32,
    b: u32,
    rest: f32,
    shares: [f32; 2],
}

/// A collider with what every particle asks of it worked out.
#[derive(Debug, Clone, PartialEq)]
struct Solid {
    shape: ColliderShape,
    center: Vec3,
    turn: Quat,
    back: Quat,
    /// Half size of a box with the margin.
    extents: Vec3,
    /// Ends of the axis and radius with the margin of a round one.
    axis: (Vec3, Vec3),
    radius: f32,
}

/// A cloth sleeps after `REST_TICKS` ticks in which no particle moved more
/// than `REST_MOTION` metres a substep (about half a millimetre a second).
const REST_MOTION: f32 = 5e-6;
const REST_TICKS: u32 = 30;

/// Distance kept from colliders.
const MARGIN: f32 = 0.01;

impl Solid {
    fn new(body: &Body3d) -> Self {
        let turn = body.orientation();
        let (a, b, radius) = axiom_physics::shapes::round(body);
        Self {
            // Cloth lies on the box around a hull.
            shape: match body.shape {
                ColliderShape::Convex => ColliderShape::Box,
                shape => shape,
            },
            center: Vec3::from_array(body.position),
            turn,
            back: turn.conjugate(),
            extents: Vec3::from_array(body.half_extents) + Vec3::splat(MARGIN),
            axis: (a, b),
            radius: radius + MARGIN,
        }
    }
}

pub struct ClothSim {
    pub node: u32,
    settings: ClothSettings,
    /// Rest positions in the object's space, one per particle.
    rest: Vec<Vec3>,
    position: Vec<Vec3>,
    previous: Vec<Vec3>,
    pinned: Vec<bool>,
    /// Vertex → particle.
    map: Vec<u32>,
    stretch: Vec<Link>,
    bend: Vec<Link>,
    triangles: Vec<[u32; 3]>,
    /// Deformed vertices in the object's space (for drawing).
    vertices: Vec<Vertex>,
    seed: u32,
    /// Ticks in a row without visible motion.
    resting: u32,
    /// The object's pose and the colliders near it in the last tick.
    around: (Mat4, Vec<Solid>),
    /// Bumped after every simulated tick; not while the cloth sleeps.
    pub stamp: u64,
}

fn key(position: Vec3) -> [i64; 3] {
    (position * 1e4).round().as_i64vec3().to_array()
}

impl ClothSim {
    /// The whole world was moved.
    pub fn shift(&mut self, by: Vec3) {
        for place in self.position.iter_mut().chain(&mut self.previous) {
            *place += by;
        }
        self.around.0.w_axis += by.extend(0.0);
        self.resting = 0;
    }

    pub fn new(node: u32, mesh: &Mesh, settings: ClothSettings, world: Mat4) -> Result<Self> {
        settings.validate()?;
        if mesh.vertices.len() > MAX_CLOTH_VERTICES {
            return Err(Error(format!(
                "object {node}: the mesh of a Cloth has at most {MAX_CLOTH_VERTICES} vertices, this one has {}; take a simpler mesh",
                mesh.vertices.len()
            )));
        }
        if mesh.indices.len() < 3 {
            return Err(Error("Cloth needs a mesh with triangles".into()));
        }
        // Weld vertices that share a position (UV seams split them).
        let mut welded: BTreeMap<[i64; 3], u32> = BTreeMap::new();
        let mut rest = Vec::new();
        let map: Vec<u32> = mesh
            .vertices
            .iter()
            .map(|vertex| {
                let position = Vec3::from_array(vertex.position);
                *welded.entry(key(position)).or_insert_with(|| {
                    rest.push(position);
                    (rest.len() - 1) as u32
                })
            })
            .collect();
        let triangles: Vec<[u32; 3]> = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| [map[t[0] as usize], map[t[1] as usize], map[t[2] as usize]])
            .filter(|[a, b, c]| a != b && b != c && a != c)
            .collect();
        // Edges and, for each edge shared by two triangles, the two
        // opposite corners (bending).
        let mut edges: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        for &[a, b, c] in &triangles {
            for (x, y, opposite) in [(a, b, c), (b, c, a), (c, a, b)] {
                edges
                    .entry((x.min(y), x.max(y)))
                    .or_default()
                    .push(opposite);
            }
        }
        // Rest lengths in the world (the object may be scaled).
        let position: Vec<Vec3> = rest.iter().map(|p| world.transform_point3(*p)).collect();
        let length = |a: u32, b: u32| position[a as usize].distance(position[b as usize]);
        let pinned = pins(&rest, settings.pin);
        // Links between two pinned particles never do anything.
        let link = |a: u32, b: u32| {
            let free = |at: u32| if pinned[at as usize] { 0.0f32 } else { 1.0 };
            let (wa, wb) = (free(a), free(b));
            (wa + wb > 0.0).then(|| Link {
                a,
                b,
                rest: length(a, b),
                shares: [wa / (wa + wb), wb / (wa + wb)],
            })
        };
        let stretch = edges.keys().filter_map(|&(a, b)| link(a, b)).collect();
        let bend = edges
            .values()
            .filter(|opposite| opposite.len() == 2 && opposite[0] != opposite[1])
            .filter_map(|opposite| link(opposite[0], opposite[1]))
            .collect();
        Ok(Self {
            node,
            settings,
            previous: position.clone(),
            position,
            rest,
            pinned,
            map,
            stretch,
            bend,
            triangles,
            vertices: mesh.vertices.clone(),
            seed: 0x9e37_79b9 ^ node,
            resting: 0,
            around: (world, Vec::new()),
            stamp: 0,
        })
    }

    /// Whether it is drawn from behind too.
    pub fn both_sides(&self) -> bool {
        self.settings.both_sides
    }

    pub fn particle_count(&self) -> usize {
        self.rest.len()
    }

    /// Back to the rest shape at the object's pose.
    pub fn reset(&mut self, world: Mat4) {
        for (index, rest) in self.rest.iter().enumerate() {
            let p = world.transform_point3(*rest);
            self.position[index] = p;
            self.previous[index] = p;
        }
        self.resting = 0;
        self.stamp = self.stamp.wrapping_add(1);
    }

    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// One fixed tick: `world` is the object's pose, `colliders` the
    /// scene's bodies, `winds` the Wind Zones (pose, settings).
    pub fn step(
        &mut self,
        dt: f32,
        time: f32,
        world: Mat4,
        colliders: &[Body3d],
        winds: &[(Mat4, WindZoneSettings)],
    ) {
        let settings = self.settings.clone();
        let substeps = ((settings.solver_frequency * dt).round() as usize).clamp(1, 10);
        let h = dt / substeps as f32;
        let mut acceleration = Vec3::from_array(settings.external_acceleration);
        if settings.use_gravity {
            acceleration.y += axiom_physics::GRAVITY;
        }
        let random = Vec3::from_array(settings.random_acceleration);
        // Colliders near the cloth.
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for p in &self.position {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let near: Vec<Solid> = if settings.collide {
            colliders
                .iter()
                .filter(|body| {
                    !body.trigger
                        && matches!(
                            body.shape,
                            ColliderShape::Sphere
                                | ColliderShape::Capsule
                                | ColliderShape::Box
                                | ColliderShape::Convex
                        )
                        && {
                            let c = Vec3::from_array(body.position);
                            let e = Vec3::from_array(body.half_extents).max_element() * 2.0;
                            c.cmpge(lo - Vec3::splat(e)).all() && c.cmple(hi + Vec3::splat(e)).all()
                        }
                })
                .map(Solid::new)
                .collect()
        } else {
            Vec::new()
        };
        // Nothing new around a cloth that hangs still: it goes on so.
        let blown = random != Vec3::ZERO || (settings.wind && !winds.is_empty());
        if blown || self.around.0 != world || self.around.1 != near {
            self.resting = 0;
            self.around = (world, near);
        }
        if self.resting >= REST_TICKS {
            return;
        }
        let near = std::mem::take(&mut self.around.1);
        let keep = 1.0 - settings.damping.clamp(0.0, 1.0) * 0.5;
        for _ in 0..substeps {
            let gust = if random != Vec3::ZERO {
                Vec3::new(self.random(), self.random(), self.random()) * random
            } else {
                Vec3::ZERO
            };
            for index in 0..self.position.len() {
                if self.pinned[index] {
                    self.previous[index] = self.position[index];
                    self.position[index] = world.transform_point3(self.rest[index]);
                    continue;
                }
                let p = self.position[index];
                let mut a = acceleration + gust;
                if settings.wind {
                    for (pose, wind) in winds {
                        if let Some(force) = wind.force(*pose, p, time) {
                            // Wind moves cloth toward its speed (light fabric).
                            let velocity = (p - self.previous[index]) / h;
                            a += (force * 4.0 - velocity) * 0.8;
                        }
                    }
                }
                let next = p + (p - self.previous[index]) * keep + a * h * h;
                self.previous[index] = p;
                self.position[index] = next;
            }
            for _ in 0..4 {
                relax(
                    &mut self.position,
                    &self.stretch,
                    settings.stretching_stiffness,
                );
                relax(
                    &mut self.position,
                    &self.bend,
                    settings.bending_stiffness * 0.5,
                );
            }
            if !near.is_empty() {
                for index in 0..self.position.len() {
                    if self.pinned[index] {
                        continue;
                    }
                    for solid in &near {
                        self.collide(index, solid, settings.friction);
                    }
                }
            }
        }
        self.around.1 = near;
        let still = self
            .position
            .iter()
            .zip(&self.previous)
            .all(|(now, before)| now.distance_squared(*before) < REST_MOTION * REST_MOTION);
        self.resting = if still { self.resting + 1 } else { 0 };
        self.write_vertices(world);
        self.stamp = self.stamp.wrapping_add(1);
    }

    fn collide(&mut self, index: usize, solid: &Solid, friction: f32) {
        let p = self.position[index];
        let (closest, normal) = match solid.shape {
            ColliderShape::Box => {
                let e = solid.extents;
                let local = solid.back * (p - solid.center);
                if !local.abs().cmple(e).all() {
                    return;
                }
                // Out through the nearest face.
                let gap = e - local.abs();
                let axis = if gap.x <= gap.y && gap.x <= gap.z {
                    0
                } else if gap.y <= gap.z {
                    1
                } else {
                    2
                };
                let mut out = local;
                out[axis] = e[axis] * local[axis].signum();
                let mut n = Vec3::ZERO;
                n[axis] = local[axis].signum();
                (solid.center + solid.turn * out, solid.turn * n)
            }
            _ => {
                let (a, b) = solid.axis;
                let on_axis = axiom_physics::shapes::closest_on_segment(a, b, p);
                let delta = p - on_axis;
                let distance = delta.length();
                if distance >= solid.radius {
                    return;
                }
                let n = if distance > 1e-6 {
                    delta / distance
                } else {
                    Vec3::Y
                };
                (on_axis + n * solid.radius, n)
            }
        };
        self.position[index] = closest;
        // Friction: lose some of the motion along the surface.
        let motion = closest - self.previous[index];
        let along = motion - normal * motion.dot(normal);
        self.previous[index] += along * friction;
    }

    fn write_vertices(&mut self, world: Mat4) {
        let inverse = world.inverse();
        // Particle normals from the triangles around them.
        let mut normals = vec![Vec3::ZERO; self.position.len()];
        for &[a, b, c] in &self.triangles {
            let (pa, pb, pc) = (
                self.position[a as usize],
                self.position[b as usize],
                self.position[c as usize],
            );
            let n = (pb - pa).cross(pc - pa);
            for i in [a, b, c] {
                normals[i as usize] += n;
            }
        }
        let normal_matrix = world.inverse().transpose();
        for (vertex, &particle) in self.vertices.iter_mut().zip(&self.map) {
            let particle = particle as usize;
            vertex.position = inverse.transform_point3(self.position[particle]).to_array();
            let n = normal_matrix
                .transpose()
                .transform_vector3(normals[particle])
                .normalize_or_zero();
            if n != Vec3::ZERO {
                vertex.normal = n.to_array();
            }
        }
    }

    /// Deformed vertices in the object's space (same order as the mesh).
    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    /// World positions of the particles.
    pub fn particles(&self) -> &[Vec3] {
        &self.position
    }
}

/// Bring linked particles toward their distance, one link after another.
fn relax(position: &mut [Vec3], links: &[Link], stiffness: f32) {
    if stiffness <= 0.0 {
        return;
    }
    for link in links {
        let (a, b) = (link.a as usize, link.b as usize);
        let delta = position[b] - position[a];
        let length = delta.length();
        if length < 1e-7 {
            continue;
        }
        let correction = delta * ((length - link.rest) / length) * stiffness;
        position[a] += correction * link.shares[0];
        position[b] -= correction * link.shares[1];
    }
}

/// Particles held by the object for a pin setting.
fn pins(rest: &[Vec3], pin: ClothPin) -> Vec<bool> {
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for p in rest {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let size = (hi - lo).max(Vec3::splat(1e-6));
    let near = |value: f32, edge: f32, extent: f32| (value - edge).abs() <= extent * 0.02 + 1e-5;
    // "Top" is +Y, or +Z for flat meshes lying in XZ.
    let up = if size.y > size.z * 0.05 { 1 } else { 2 };
    let side = |p: &Vec3, axis: usize, max: bool| {
        near(p[axis], if max { hi[axis] } else { lo[axis] }, size[axis])
    };
    rest.iter()
        .map(|p| match pin {
            ClothPin::None => false,
            ClothPin::Top => side(p, up, true),
            ClothPin::Bottom => side(p, up, false),
            ClothPin::Right => side(p, 0, true),
            ClothPin::Left => side(p, 0, false),
            ClothPin::Front => side(p, 2, true),
            ClothPin::Back => side(p, 2, false),
            ClothPin::TopCorners => side(p, up, true) && (side(p, 0, true) || side(p, 0, false)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat 2 m square in XZ with `n`×`n` quads.
    fn sheet(n: u32) -> Mesh {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for z in 0..=n {
            for x in 0..=n {
                vertices.push(Vertex {
                    position: [
                        x as f32 / n as f32 * 2.0 - 1.0,
                        0.0,
                        z as f32 / n as f32 * 2.0 - 1.0,
                    ],
                    normal: [0.0, 1.0, 0.0],
                    uv: [x as f32 / n as f32, z as f32 / n as f32],
                });
            }
        }
        for z in 0..n {
            for x in 0..n {
                let i = z * (n + 1) + x;
                indices.extend([i, i + n + 1, i + 1, i + 1, i + n + 1, i + n + 2]);
            }
        }
        Mesh { vertices, indices }
    }

    #[test]
    fn a_pinned_sheet_hangs_keeps_its_size_and_drapes_over_a_ball() {
        let world = Mat4::from_translation(Vec3::new(0.0, 3.0, 0.0));
        let settings = ClothSettings {
            pin: ClothPin::Back,
            ..Default::default()
        };
        let mut cloth = ClothSim::new(4, &sheet(8), settings, world).unwrap();
        assert_eq!(cloth.particle_count(), 81);
        for tick in 0..240 {
            cloth.step(1.0 / 60.0, tick as f32 / 60.0, world, &[], &[]);
        }
        // Hanging down from its back edge at z = -1, about 2 m long.
        let lowest = cloth
            .particles()
            .iter()
            .map(|p| p.y)
            .fold(f32::INFINITY, f32::min);
        assert!(lowest < 1.3 && lowest > 0.7, "{lowest}");
        for p in cloth.particles() {
            assert!(p.z < -0.7, "hangs under the pinned edge: {p}");
        }
        let local = cloth.vertices()[80].position;
        assert!(local[1] < -1.5, "{local:?}");
        // Unpinned, it falls onto a ball and stays outside it.
        let settings = ClothSettings {
            pin: ClothPin::None,
            ..Default::default()
        };
        let mut cloth = ClothSim::new(4, &sheet(8), settings, world).unwrap();
        let ball = Body3d::fixed_sphere([0.0, 1.5, 0.0], 0.8);
        for tick in 0..180 {
            cloth.step(1.0 / 60.0, tick as f32 / 60.0, world, &[ball], &[]);
        }
        let center = cloth.particles()[40];
        assert!(
            (center.y - 2.3).abs() < 0.1,
            "rests on top of the ball: {center}"
        );
        assert!(cloth
            .particles()
            .iter()
            .all(|p| p.distance(Vec3::new(0.0, 1.5, 0.0)) > 0.78));
        assert!(ClothSim::new(
            1,
            &Mesh {
                vertices: vec![],
                indices: vec![]
            },
            ClothSettings::default(),
            world
        )
        .is_err());
        // A scaled object keeps the sheet's world size (2 m × 0.25).
        let scaled = world * Mat4::from_scale(Vec3::splat(0.25));
        let settings = ClothSettings {
            pin: ClothPin::Back,
            ..Default::default()
        };
        let mut cloth = ClothSim::new(4, &sheet(8), settings, scaled).unwrap();
        for tick in 0..240 {
            cloth.step(1.0 / 60.0, tick as f32 / 60.0, scaled, &[], &[]);
        }
        let lowest = cloth
            .particles()
            .iter()
            .map(|p| p.y)
            .fold(f32::INFINITY, f32::min);
        assert!(lowest > 2.4 && lowest < 2.6, "hangs 0.5 m: {lowest}");
    }

    #[test]
    fn a_cloth_at_rest_sleeps_until_something_changes() {
        let mut mesh = sheet(8);
        for vertex in &mut mesh.vertices {
            vertex.position.swap(1, 2);
        }
        let settings = ClothSettings {
            damping: 0.3,
            ..Default::default()
        };
        let mut cloth = ClothSim::new(1, &mesh, settings, Mat4::IDENTITY).unwrap();
        let mut world = Mat4::IDENTITY;
        let mut ball = Body3d::dynamic_sphere([0.0, 0.0, 30.0], 0.3);
        let tick = |cloth: &mut ClothSim, world: Mat4, ball: &Body3d, count: usize| {
            let before = cloth.stamp;
            for _ in 0..count {
                cloth.step(1.0 / 60.0, 0.0, world, &[*ball], &[]);
            }
            cloth.stamp - before
        };
        tick(&mut cloth, world, &ball, 1800);
        let hanging = cloth.particles().to_vec();
        assert_eq!(tick(&mut cloth, world, &ball, 60), 0, "asleep");
        assert_eq!(cloth.particles(), hanging);
        // A ball comes: the cloth gives way to it.
        ball.position = [0.0, 0.0, 0.1];
        assert_eq!(tick(&mut cloth, world, &ball, 10), 10);
        let moved = |cloth: &ClothSim| {
            let pairs = cloth.particles().iter().zip(&hanging);
            pairs.map(|(a, b)| a.distance(*b)).fold(0.0, f32::max)
        };
        assert!(moved(&cloth) > 0.1);
        ball.position = [0.0, 0.0, 30.0];
        tick(&mut cloth, world, &ball, 1800);
        assert_eq!(tick(&mut cloth, world, &ball, 1), 0, "asleep again");
        // Its object moves: it comes along.
        world = Mat4::from_translation(Vec3::X * 2.0);
        assert_eq!(tick(&mut cloth, world, &ball, 1), 1);
        tick(&mut cloth, world, &ball, 600);
        let pairs = cloth.particles().iter().zip(&hanging);
        let shift = pairs.map(|(a, b)| a.x - b.x).sum::<f32>() / hanging.len() as f32;
        // It is still swinging after the jump.
        assert!((1.5..2.5).contains(&shift), "{shift}");
    }
}
