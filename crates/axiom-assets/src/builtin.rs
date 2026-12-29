//! Deterministic native mesh assets; no files or GPU are needed to decode them.
use crate::{Asset, Manifest, Mesh, Picture, Vertex};
use axiom_core::Result;
use std::path::Path;

pub const PREFIX: &str = "__axiom_builtin__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primitive {
    Cube,
    Sphere,
    Cylinder,
    Capsule,
    Plane,
    Quad,
    Circle,
}

impl Primitive {
    pub const ALL: [Self; 7] = [
        Self::Cube,
        Self::Sphere,
        Self::Cylinder,
        Self::Capsule,
        Self::Plane,
        Self::Quad,
        Self::Circle,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cube => "Cube",
            Self::Sphere => "Sphere",
            Self::Cylinder => "Cylinder",
            Self::Capsule => "Capsule",
            Self::Plane => "Plane",
            Self::Quad => "Quad",
            Self::Circle => "Circle",
        }
    }

    pub const fn path(self) -> &'static str {
        match self {
            Self::Cube => "__axiom_builtin__/cube.json",
            Self::Sphere => "__axiom_builtin__/sphere.json",
            Self::Cylinder => "__axiom_builtin__/cylinder.json",
            Self::Capsule => "__axiom_builtin__/capsule.json",
            Self::Plane => "__axiom_builtin__/plane.json",
            Self::Quad => "__axiom_builtin__/quad.json",
            Self::Circle => "__axiom_builtin__/circle.json",
        }
    }

    /// The shape scripts call by its name ("Cube").
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.name() == name)
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|item| Path::new(item.path()) == path)
    }

    pub fn asset(self) -> Result<Asset> {
        let mut mesh = Builder::default();
        match self {
            Self::Cube => {
                for (normal, u, v) in [
                    ([1., 0., 0.], [0., 0., -1.], [0., 1., 0.]),
                    ([-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]),
                    ([0., 1., 0.], [1., 0., 0.], [0., 0., -1.]),
                    ([0., -1., 0.], [1., 0., 0.], [0., 0., 1.]),
                    ([0., 0., 1.], [1., 0., 0.], [0., 1., 0.]),
                    ([0., 0., -1.], [-1., 0., 0.], [0., 1., 0.]),
                ] {
                    mesh.face(normal, u, v, 0.5, 0.5);
                }
            }
            // 10 × 10 cells like Unity's plane (Cloth bends along them).
            Self::Plane => mesh.grid([0., 1., 0.], [1., 0., 0.], [0., 0., -1.], 5., 10),
            Self::Quad => {
                mesh.face([0., 0., 1.], [1., 0., 0.], [0., 1., 0.], 0., 0.5);
                mesh.face([0., 0., -1.], [-1., 0., 0.], [0., 1., 0.], 0., 0.5);
            }
            Self::Circle => {
                mesh.disk(0., false, true);
                mesh.disk(0., false, false);
            }
            Self::Sphere | Self::Capsule => {
                let offset = if self == Self::Capsule { 0.5 } else { 0. };
                // Rings run from bottom to top. Duplicate the equator
                // for capsules to insert the straight middle section.
                let mut rings = Vec::new();
                for i in 0..=16 {
                    let latitude =
                        -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 16.;
                    let (sin, cos) = latitude.sin_cos();
                    let radial = if i == 0 || i == 16 { 0. } else { cos * 0.5 };
                    let y = sin * 0.5;
                    if i == 8 && offset != 0. {
                        rings.push((radial, -offset, cos, sin));
                        rings.push((radial, offset, cos, sin));
                    } else {
                        rings.push((radial, y + if i < 8 { -offset } else { offset }, cos, sin));
                    }
                }
                mesh.lathe(&rings);
            }
            Self::Cylinder => {
                mesh.lathe(&[(0.5, -1., 1., 0.), (0.5, 1., 1., 0.)]);
                mesh.disk(-1., true, false);
                mesh.disk(1., true, true);
            }
        }
        let asset = Asset {
            mesh: Mesh {
                vertices: mesh.vertices,
                indices: mesh.indices,
            },
            texture: Picture::white(),
            normal_texture: None,
            maps: Default::default(),
            material: Manifest {
                mesh: self.path().into(),
                texture: "builtin-white".into(),
                tint: [1.; 4],
                pbr: None,
                normal_map: None,
                maps: Default::default(),
                skin: None,
                shapes: None,
                sides: Default::default(),
                blend: Default::default(),
                cutoff: super::CUTOFF,
                values: Default::default(),
            },
        };
        asset.validate()?;
        Ok(asset)
    }
}

const SEGMENTS: u32 = 32;

#[derive(Default)]
struct Builder {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
}

impl Builder {
    fn face(&mut self, normal: [f32; 3], u: [f32; 3], v: [f32; 3], distance: f32, radius: f32) {
        let base = self.vertices.len() as u32;
        for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            self.vertices.push(Vertex {
                position: std::array::from_fn(|i| {
                    normal[i] * distance + (u[i] * x + v[i] * y) * radius
                }),
                normal,
                uv: [(x + 1.) * 0.5, (y + 1.) * 0.5],
            });
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// A square face of `cells` × `cells` quads.
    fn grid(&mut self, normal: [f32; 3], u: [f32; 3], v: [f32; 3], radius: f32, cells: u32) {
        let base = self.vertices.len() as u32;
        for j in 0..=cells {
            for i in 0..=cells {
                let x = i as f32 / cells as f32 * 2. - 1.;
                let y = j as f32 / cells as f32 * 2. - 1.;
                self.vertices.push(Vertex {
                    position: std::array::from_fn(|k| (u[k] * x + v[k] * y) * radius),
                    normal,
                    uv: [(x + 1.) * 0.5, (y + 1.) * 0.5],
                });
            }
        }
        for j in 0..cells {
            for i in 0..cells {
                let a = base + j * (cells + 1) + i;
                let b = a + cells + 1;
                self.indices.extend([a, a + 1, b + 1, a, b + 1, b]);
            }
        }
    }

    fn lathe(&mut self, rings: &[(f32, f32, f32, f32)]) {
        let base = self.vertices.len() as u32;
        for (i, &(radius, y, nr, ny)) in rings.iter().enumerate() {
            for j in 0..=SEGMENTS {
                let u = j as f32 / SEGMENTS as f32;
                let (sin, cos) = (u * std::f32::consts::TAU).sin_cos();
                self.vertices.push(Vertex {
                    position: [radius * cos, y, radius * sin],
                    normal: [nr * cos, ny, nr * sin],
                    uv: [u, i as f32 / (rings.len() - 1) as f32],
                });
            }
        }
        for i in 0..(rings.len() - 1) as u32 {
            for j in 0..SEGMENTS {
                let a = base + i * (SEGMENTS + 1) + j;
                let b = a + SEGMENTS + 1;
                // Avoid degenerate pole triangles.
                if rings[i as usize].0 > 0. {
                    self.indices.extend([a, b, a + 1]);
                }
                if rings[(i + 1) as usize].0 > 0. {
                    self.indices.extend([a + 1, b, b + 1]);
                }
            }
        }
    }

    fn disk(&mut self, height: f32, horizontal: bool, positive: bool) {
        let base = self.vertices.len() as u32;
        let sign = if positive { 1. } else { -1. };
        let normal = if horizontal {
            [0., sign, 0.]
        } else {
            [0., 0., sign]
        };
        let point = |x: f32, y: f32| {
            if horizontal {
                [x, height, -y]
            } else {
                [x, y, height]
            }
        };
        self.vertices.push(Vertex {
            position: point(0., 0.),
            normal,
            uv: [0.5, 0.5],
        });
        for i in 0..SEGMENTS {
            let (sin, cos) = (i as f32 / SEGMENTS as f32 * std::f32::consts::TAU).sin_cos();
            self.vertices.push(Vertex {
                position: point(cos * 0.5, sin * 0.5),
                normal,
                uv: [0.5 + cos * 0.5, 0.5 + sin * 0.5],
            });
        }
        for i in 0..SEGMENTS {
            let a = base + 1 + i;
            let b = base + 1 + (i + 1) % SEGMENTS;
            self.indices
                .extend(if positive { [base, a, b] } else { [base, b, a] });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssetStore;

    #[test]
    fn native_primitives_decode_and_cache_without_manifest_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut store = AssetStore::default();
        for primitive in Primitive::ALL {
            let path = Path::new(primitive.path());
            let id = store.load(root, path).unwrap();
            assert_eq!(store.load(root, path).unwrap(), id);
            let asset = store.get(id).unwrap();
            assert!(!asset.mesh.indices.is_empty());
            asset.validate().unwrap();
            assert_eq!(store.reload(root, path).unwrap(), id);
        }
        assert_eq!(store.len(), Primitive::ALL.len());
        assert!(store
            .load(root, Path::new("__axiom_builtin__/unknown.json"))
            .is_err());
    }
}
