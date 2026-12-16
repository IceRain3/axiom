//! Cloth on an object's mesh: one particle per distinct vertex position,
//! stretch constraints along triangle edges and bend constraints across
//! shared edges (position-based dynamics, several substeps per tick).
//! Pinned particles follow the object; the rest fall, blow in Wind Zones
//! and collide with sphere, capsule and box colliders.
use crate::effects::WindZoneSettings;
use crate::physics::{ClothPin, ClothSettings};
use axiom_core::{Error, Result};
use axiom_physics::{Body3d, ColliderShape};
use glam::{Mat4, Vec3};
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
    stretch: Vec<(u32, u32, f32)>,
    bend: Vec<(u32, u32, f32)>,
    triangles: Vec<[u32; 3]>,
    /// Deformed vertices in the object's space (for drawing).
    vertices: Vec<Vertex>,
    seed: u32,
    /// Bumped after every simulated tick.
    pub stamp: u64,
}

fn key(position: Vec3) -> [i64; 3] {
    (position * 1e4).round().as_i64vec3().to_array()
}

impl ClothSim {
    pub fn new(node: u32, mesh: &Mesh, settings: ClothSettings, world: Mat4) -> Result<Self> {
        settings.validate()?;
        if mesh.vertices.len() > MAX_CLOTH_VERTICES {
            return Err(Error(format!(
                "Cloth meshes have at most {MAX_CLOTH_VERTICES} vertices"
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
        let stretch = edges.keys().map(|&(a, b)| (a, b, length(a, b))).collect();
        let bend = edges
            .values()
            .filter(|opposite| opposite.len() == 2 && opposite[0] != opposite[1])
            .map(|opposite| (opposite[0], opposite[1], length(opposite[0], opposite[1])))
            .collect();
        let pinned = pins(&rest, settings.pin);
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
            stamp: 0,
        })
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
        let near: Vec<&Body3d> = if settings.collide {
            colliders
                .iter()
                .filter(|body| {
                    !body.trigger
                        && matches!(
                            body.shape,
                            ColliderShape::Sphere | ColliderShape::Capsule | ColliderShape::Box
                        )
                        && {
                            let c = Vec3::from_array(body.position);
                            let e = Vec3::from_array(body.half_extents).max_element() * 2.0;
                            c.cmpge(lo - Vec3::splat(e)).all() && c.cmple(hi + Vec3::splat(e)).all()
                        }
                })
                .collect()
        } else {
            Vec::new()
        };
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
                self.relax(&self.stretch.clone(), settings.stretching_stiffness);
                self.relax(&self.bend.clone(), settings.bending_stiffness * 0.5);
            }
            for index in 0..self.position.len() {
                if self.pinned[index] {
                    continue;
                }
                for body in &near {
                    self.collide(index, body, settings.friction);
                }
            }
        }
        self.write_vertices(world);
        self.stamp = self.stamp.wrapping_add(1);
    }

    fn relax(&mut self, constraints: &[(u32, u32, f32)], stiffness: f32) {
        if stiffness <= 0.0 {
            return;
        }
        for &(a, b, rest) in constraints {
            let (a, b) = (a as usize, b as usize);
            let wa = if self.pinned[a] { 0.0 } else { 1.0 };
            let wb = if self.pinned[b] { 0.0 } else { 1.0 };
            if wa + wb == 0.0 {
                continue;
            }
            let delta = self.position[b] - self.position[a];
            let length = delta.length();
            if length < 1e-7 {
                continue;
            }
            let correction = delta * ((length - rest) / length) * stiffness / (wa + wb);
            self.position[a] += correction * wa;
            self.position[b] -= correction * wb;
        }
    }

    fn collide(&mut self, index: usize, body: &Body3d, friction: f32) {
        let p = self.position[index];
        let margin = 0.01;
        let center = Vec3::from_array(body.position);
        let (closest, normal, inside) = match body.shape {
            ColliderShape::Box => {
                let q = body.orientation();
                let e = Vec3::from_array(body.half_extents) + Vec3::splat(margin);
                let local = q.conjugate() * (p - center);
                if local.abs().cmple(e).all() {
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
                    (center + q * out, q * n, true)
                } else {
                    (p, Vec3::ZERO, false)
                }
            }
            _ => {
                let (a, b, r) = axiom_physics::shapes::round(body);
                let on_axis = axiom_physics::shapes::closest_on_segment(a, b, p);
                let delta = p - on_axis;
                let distance = delta.length();
                let r = r + margin;
                if distance < r {
                    let n = if distance > 1e-6 {
                        delta / distance
                    } else {
                        Vec3::Y
                    };
                    (on_axis + n * r, n, true)
                } else {
                    (p, Vec3::ZERO, false)
                }
            }
        };
        if inside {
            self.position[index] = closest;
            // Friction: lose some of the motion along the surface.
            let motion = closest - self.previous[index];
            let along = motion - normal * motion.dot(normal);
            self.previous[index] += along * friction;
        }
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
}
