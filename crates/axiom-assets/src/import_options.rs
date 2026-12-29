//! What the author of a project wants of the import of a model: its size,
//! its normals, whether its clips and materials come along. It is applied to
//! what the importers made, the same for every format.
use crate::gltf_import::{error, Package, MAX_MESH};
use crate::shapes::MeshShapes;
use crate::{decode_mesh, Manifest, Mesh, PbrMaterial, Vertex, MAX_VERTICES};
use axiom_core::Result;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// Faces that meet at a sharper angle keep an edge between them.
const EDGE_DEGREES: f32 = 60.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Normals {
    #[default]
    File,
    /// From the faces: smooth but for edges.
    Computed,
}

/// Whether the clips of a model repeat.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipLoop {
    /// As the Animator that plays them is set, or as it was chosen for a clip
    /// in the Animation window.
    #[default]
    Animator,
    Repeat,
    Once,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportOptions {
    /// Times the size the file has.
    pub scale: f32,
    pub normals: Normals,
    /// A Mesh Collider on every object with a mesh without bones.
    pub mesh_collider: bool,
    pub animations: bool,
    pub clips: ClipLoop,
    pub materials: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            normals: Normals::File,
            mesh_collider: false,
            animations: true,
            clips: ClipLoop::Animator,
            materials: true,
        }
    }
}

impl ImportOptions {
    pub fn validate(&self) -> Result<()> {
        if !(0.0001..=10000.0).contains(&self.scale) {
            return Err(error(format!(
                "the scale of a model is 0.0001 to 10000, not {}",
                self.scale
            )));
        }
        Ok(())
    }

    /// Change a package to what is wanted; a Mesh Collider is up to the host.
    pub fn apply(&self, package: &mut Package) -> Result<()> {
        self.validate()?;
        if !self.animations {
            let clip = |name: &str| name.starts_with("anim-") && name.ends_with(".aanim");
            package.files.retain(|name, _| !clip(name));
            package.report.animations = 0;
            if package.report.asset_bundles == 0 {
                return Err(error(
                    "the file has only animations, and they are switched off in its import settings",
                ));
            }
        }
        if self.clips != ClipLoop::Animator {
            for name in named(package, "anim-") {
                let mut clip: Value = read(&package.files[&name])?;
                clip["looping"] = (self.clips == ClipLoop::Repeat).into();
                package.files.insert(name, write(&clip)?);
            }
        }
        if !self.materials {
            plain_materials(package)?;
        }
        if self.normals == Normals::Computed {
            compute_normals(package)?;
        }
        if self.scale != 1.0 {
            scale(package, self.scale)?;
        }
        Ok(())
    }
}

fn read<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|problem| error(problem.to_string()))
}

fn write(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec_pretty(value).map_err(|problem| error(problem.to_string()))
}

fn named(package: &Package, start: &str) -> Vec<String> {
    let names = package.files.keys();
    names
        .filter(|name| name.starts_with(start))
        .cloned()
        .collect()
}

fn plain_materials(package: &mut Package) -> Result<()> {
    const WHITE: &str = "white.ppm";
    for name in named(package, "material-") {
        let own: Manifest = read(&package.files[&name])?;
        let plain = Manifest {
            mesh: own.mesh,
            texture: WHITE.into(),
            tint: [1.0; 4],
            pbr: Some(PbrMaterial {
                metallic: 0.0,
                roughness: 0.6,
                emissive: [0.0; 3],
            }),
            normal_map: None,
            maps: Default::default(),
            skin: own.skin,
            shapes: own.shapes,
            sides: Default::default(),
            blend: Default::default(),
            cutoff: crate::CUTOFF,
            values: Default::default(),
        };
        package.files.insert(name, write(&plain)?);
    }
    let picture = |name: &str| name.ends_with(".png");
    package.files.retain(|name, _| !picture(name));
    let white = b"P3\n1 1\n255\n255 255 255\n".to_vec();
    package.files.entry(WHITE.into()).or_insert(white);
    Ok(())
}

/// The text the importers write: every corner names one vertex.
fn obj_of(mesh: &Mesh) -> Result<Vec<u8>> {
    let mut obj = String::new();
    for vertex in &mesh.vertices {
        let [x, y, z] = vertex.position;
        writeln!(obj, "v {x} {y} {z}").expect("String write");
    }
    for vertex in &mesh.vertices {
        let [u, v] = vertex.uv;
        // The reader of these files turns pictures over.
        writeln!(obj, "vt {u} {}", 1.0 - v).expect("String write");
    }
    for vertex in &mesh.vertices {
        let [x, y, z] = vertex.normal;
        writeln!(obj, "vn {x} {y} {z}").expect("String write");
    }
    for &[a, b, c] in mesh.indices.as_chunks::<3>().0 {
        let (a, b, c) = (a + 1, b + 1, c + 1);
        writeln!(obj, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").expect("String write");
    }
    if obj.len() > MAX_MESH {
        return Err(error("converted OBJ exceeds native byte limit"));
    }
    Ok(obj.into_bytes())
}

/// The mesh with normals from its faces, and which vertex each of its
/// vertices was. They are in the order of their first use, as skins need.
fn smoothed(mesh: &Mesh) -> (Mesh, Vec<u32>) {
    let faces = mesh.indices.as_chunks::<3>().0;
    let place = |at: u32| {
        mesh.vertices[at as usize]
            .position
            .map(|v| (v + 0.0).to_bits())
    };
    let corners = |face: &[u32; 3]| face.map(|at| Vec3::from(mesh.vertices[at as usize].position));
    let normals: Vec<Vec3> = faces
        .iter()
        .map(|face| {
            let [a, b, c] = corners(face);
            (b - a).cross(c - a).normalize_or_zero()
        })
        .collect();
    // A face counts at a corner by its angle there.
    let mut around: HashMap<[u32; 3], Vec<(usize, f32)>> = HashMap::new();
    for (at, face) in faces.iter().enumerate() {
        let points = corners(face);
        for (side, corner) in face.iter().enumerate() {
            let to = |other: usize| points[(side + other) % 3] - points[side];
            let angle = match normals[at] == Vec3::ZERO {
                true => 0.0,
                false => to(1).angle_between(to(2)),
            };
            around.entry(place(*corner)).or_default().push((at, angle));
        }
    }
    let least = EDGE_DEGREES.to_radians().cos();
    let mut known: HashMap<(u32, [u32; 3]), u32> = HashMap::new();
    let mut out = Mesh {
        vertices: Vec::new(),
        indices: Vec::with_capacity(mesh.indices.len()),
    };
    let mut sources = Vec::new();
    for (at, face) in faces.iter().enumerate() {
        let own = normals[at];
        for &corner in face {
            let near = around[&place(corner)].iter();
            let smooth = near.filter(|(face, _)| normals[*face].dot(own) >= least);
            let sum: Vec3 = smooth.map(|(face, angle)| normals[*face] * *angle).sum();
            let normal = sum.normalize_or(own);
            let normal = normal.try_normalize().unwrap_or(Vec3::Y);
            // Faces add up in another order at each corner.
            let rounded = normal
                .to_array()
                .map(|v| ((v * 1e4).round() + 0.0).to_bits());
            let index = *known.entry((corner, rounded)).or_insert_with(|| {
                sources.push(corner);
                out.vertices.push(Vertex {
                    normal: normal.to_array(),
                    ..mesh.vertices[corner as usize]
                });
                sources.len() as u32 - 1
            });
            out.indices.push(index);
        }
    }
    (out, sources)
}

/// Vertices the file split only for their normals are one again.
fn joined(mesh: &Mesh, influences: Option<&[Value]>) -> (Mesh, Vec<u32>) {
    let mut known: HashMap<([u32; 3], [u32; 2], String), u32> = HashMap::new();
    let mut out = Mesh {
        vertices: Vec::new(),
        indices: Vec::with_capacity(mesh.indices.len()),
    };
    let mut sources = Vec::new();
    for &corner in &mesh.indices {
        let vertex = mesh.vertices[corner as usize];
        let weights = influences.and_then(|all| all.get(corner as usize));
        let key = (
            vertex.position.map(|v| (v + 0.0).to_bits()),
            vertex.uv.map(|v| (v + 0.0).to_bits()),
            weights.map(Value::to_string).unwrap_or_default(),
        );
        let index = *known.entry(key).or_insert_with(|| {
            sources.push(corner);
            out.vertices.push(vertex);
            sources.len() as u32 - 1
        });
        out.indices.push(index);
    }
    (out, sources)
}

fn compute_normals(package: &mut Package) -> Result<()> {
    let mut skinned = 0;
    for name in named(package, "material-") {
        let manifest: Manifest = read(&package.files[&name])?;
        let mesh = decode_mesh(&package.files[&manifest.mesh])?;
        let mut skin: Option<Value> = match &manifest.skin {
            Some(file) => Some(read(&package.files[file])?),
            None => None,
        };
        let influences = skin
            .as_ref()
            .and_then(|skin| skin["influences"].as_array().map(Vec::as_slice));
        let (whole, first) = joined(&mesh, influences);
        let (mesh, second) = smoothed(&whole);
        if mesh.vertices.len() > MAX_VERTICES {
            return Err(error(format!(
                "with computed normals the mesh has {} vertices of at most {MAX_VERTICES}; use those of the file",
                mesh.vertices.len()
            )));
        }
        let text = obj_of(&mesh)?;
        if let (Some(skin), Some(file)) = (&mut skin, &manifest.skin) {
            let old = skin["influences"].as_array().cloned().unwrap_or_default();
            let of = |vertex: &u32| old.get(first[*vertex as usize] as usize).cloned();
            let new: Option<Vec<Value>> = second.iter().map(of).collect();
            let new = new.ok_or_else(|| error("the skin does not fit its mesh"))?;
            skinned += new.len();
            skin["influences"] = Value::Array(new);
            let bytes = serde_json::to_vec(skin).map_err(|problem| error(problem.to_string()))?;
            package.files.insert(file.clone(), bytes);
        }
        if let Some(file) = &manifest.shapes {
            let mut shapes: MeshShapes = read(&package.files[file])?;
            // Where each old vertex went; normals are those of the faces now.
            let mut places: HashMap<u32, Vec<u32>> = HashMap::new();
            for (new, old) in second.iter().enumerate() {
                let old = first[*old as usize];
                places.entry(old).or_default().push(new as u32);
            }
            for shape in &mut shapes.shapes {
                let moved = shape.vertices.iter().zip(&shape.positions);
                let moved = moved.flat_map(|(at, by)| {
                    let new = places.get(at).into_iter().flatten();
                    new.map(|new| (*new, *by))
                });
                (shape.vertices, shape.positions) = moved.unzip();
                shape.normals = Vec::new();
            }
            let bytes = serde_json::to_vec(&shapes).map_err(|told| error(told.to_string()))?;
            package.files.insert(file.clone(), bytes);
        }
        package.files.insert(manifest.mesh, text);
    }
    package.report.skinned_vertices = skinned;
    Ok(())
}

/// Every length of the model: its vertices, the places of its objects and
/// bones, and the shifts of its clips.
fn scale(package: &mut Package, by: f32) -> Result<()> {
    let by = f64::from(by);
    let stretch = |value: &mut Value| {
        if let Some(number) = value.as_f64() {
            *value = Value::from((number * by) as f32);
        }
    };
    let three = |list: &mut Value| {
        let list = list.as_array_mut().into_iter().flatten().take(3);
        list.for_each(stretch);
    };
    let bones = |list: &mut Value| {
        for bone in list.as_array_mut().into_iter().flatten() {
            three(&mut bone["translation"]);
        }
    };
    let mut changed: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (name, bytes) in &package.files {
        let new = if name.starts_with("mesh-") {
            let mut mesh = decode_mesh(bytes)?;
            for vertex in &mut mesh.vertices {
                vertex.position = vertex.position.map(|v| (f64::from(v) * by) as f32);
            }
            let new = obj_of(&mesh)?;
            decode_mesh(&new)?;
            new
        } else if name == "scene.json" {
            let mut scene: Value = read(bytes)?;
            for node in scene["nodes"].as_array_mut().into_iter().flatten() {
                three(&mut node["transform"]["translation"]);
            }
            write(&scene)?
        } else if name.ends_with(".askin") {
            let mut skin: Value = read(bytes)?;
            for bind in skin["inverse_binds"].as_array_mut().into_iter().flatten() {
                let bind = bind.as_array_mut().into_iter().flatten();
                bind.skip(12).take(3).for_each(stretch);
            }
            serde_json::to_vec(&skin).map_err(|problem| error(problem.to_string()))?
        } else if name.ends_with(".ashapes") {
            let mut shapes: Value = read(bytes)?;
            for shape in shapes["shapes"].as_array_mut().into_iter().flatten() {
                let places = shape["positions"].as_array_mut();
                places.into_iter().flatten().for_each(three);
            }
            serde_json::to_vec(&shapes).map_err(|problem| error(problem.to_string()))?
        } else if name.ends_with(".aanim") {
            let mut clip: Value = read(bytes)?;
            for channel in clip["channels"].as_array_mut().into_iter().flatten() {
                if channel["property"] == "translation" {
                    let values = channel["values"].as_array_mut();
                    values.into_iter().flatten().for_each(three);
                }
            }
            bones(&mut clip["skeleton"]);
            serde_json::to_vec(&clip).map_err(|problem| error(problem.to_string()))?
        } else {
            continue;
        };
        changed.insert(name.clone(), new);
    }
    package.files.extend(changed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn sample(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata")
            .join(name)
    }

    fn json(package: &Package, name: &str) -> Value {
        serde_json::from_slice(&package.files[name]).unwrap()
    }

    fn converted(name: &str, options: ImportOptions) -> Package {
        let file = sample(name);
        let mut package = match name.ends_with(".fbx") {
            true => crate::fbx_import::convert(&file).unwrap(),
            false => crate::gltf_import::convert(&file).unwrap(),
        };
        options.apply(&mut package).unwrap();
        package
    }

    #[test]
    fn a_scale_reaches_every_length_of_a_model() {
        for name in ["fbx/wave.fbx", "gltf/skin.gltf"] {
            let usual = converted(name, ImportOptions::default());
            let wide = ImportOptions {
                scale: 2.0,
                ..Default::default()
            };
            let large = converted(name, wide);
            let far = |package: &Package| {
                let mesh = decode_mesh(&package.files["mesh-0.obj"]).unwrap();
                let places = mesh.vertices.iter().map(|vertex| vertex.position);
                places.flatten().map(f32::abs).fold(0.0, f32::max)
            };
            assert!((far(&large) - far(&usual) * 2.0).abs() < 1e-4, "{name}");
            let double = |old: &Value, new: &Value| {
                let (old, new) = (old.as_f64().unwrap(), new.as_f64().unwrap());
                assert!((old * 2.0 - new).abs() < 1e-4, "{name}: {old} {new}");
            };
            let skins = [&usual, &large].map(|package| json(package, "skin-0.askin"));
            let binds = [0, 1].map(|at| skins[at]["inverse_binds"].as_array().unwrap().clone());
            for (old, new) in binds[0].iter().zip(&binds[1]) {
                (12..15).for_each(|at| double(&old[at], &new[at]));
                assert_eq!(old[0], new[0], "turns stay");
            }
            assert_eq!(skins[0]["influences"], skins[1]["influences"]);
            let scenes = [&usual, &large].map(|package| json(package, "scene.json"));
            let nodes = [0, 1].map(|at| scenes[at]["nodes"].as_array().unwrap().clone());
            for (old, new) in nodes[0].iter().zip(&nodes[1]) {
                let of = |node: &Value| node["transform"]["translation"].clone();
                (0..3).for_each(|axis| double(&of(old)[axis], &of(new)[axis]));
            }
            let triangles = |package: &Package| package.report.triangles;
            assert_eq!(triangles(&usual), triangles(&large));
        }
    }

    #[test]
    fn clips_repeat_as_chosen() {
        for (clips, wanted) in [
            (ClipLoop::Animator, Value::Null),
            (ClipLoop::Repeat, true.into()),
            (ClipLoop::Once, false.into()),
        ] {
            let options = ImportOptions {
                clips,
                ..Default::default()
            };
            let package = converted("fbx/wave.fbx", options);
            assert_eq!(json(&package, "anim-0.aanim")["looping"], wanted);
        }
    }

    #[test]
    fn clips_and_materials_may_stay_out() {
        let bare = ImportOptions {
            animations: false,
            materials: false,
            ..Default::default()
        };
        let package = converted("fbx/wave.fbx", bare);
        assert!(package.report.animations == 0 && !package.files.contains_key("anim-0.aanim"));
        let manifest = json(&package, "material-0.json");
        assert_eq!(manifest["texture"], "white.ppm");
        assert_eq!(manifest["tint"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(manifest["skin"], "skin-0.askin");
        // A file of clips alone has nothing left then.
        let mut only = crate::fbx_import::convert(&sample("fbx/Wave Only.fbx")).unwrap();
        assert!(bare.apply(&mut only).is_err());
        for scale in [0.0, -1.0, f32::NAN, 1e9] {
            let wrong = ImportOptions {
                scale,
                ..Default::default()
            };
            assert!(wrong.validate().is_err(), "{scale}");
        }
    }

    /// A roof of two flat slopes with an edge, and a gentle one without.
    #[test]
    fn computed_normals_are_smooth_but_for_edges() {
        let roof = |height: f32| {
            let v = |x: f32, y: f32, z: f32, side: f32| Vertex {
                position: [x, y, z],
                normal: [side, 0.0, 0.0],
                uv: [0.0; 2],
            };
            let vertices = vec![
                v(-1.0, 0.0, 0.0, -1.0),
                v(-1.0, 0.0, 1.0, -1.0),
                v(0.0, height, 0.0, -1.0),
                v(0.0, height, 1.0, -1.0),
                v(0.0, height, 0.0, 1.0),
                v(0.0, height, 1.0, 1.0),
                v(1.0, 0.0, 0.0, 1.0),
                v(1.0, 0.0, 1.0, 1.0),
            ];
            let indices = vec![0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 5, 7];
            let (whole, _) = joined(&Mesh { vertices, indices }, None);
            smoothed(&whole)
        };
        let (gentle, sources) = roof(0.2);
        assert_eq!(gentle.vertices.len(), 6, "the ridge is one line");
        assert_eq!(sources.len(), 6);
        let ridge = |vertex: &&Vertex| vertex.position[0] == 0.0;
        for vertex in gentle.vertices.iter().filter(ridge) {
            assert!(vertex.normal[1] > 0.999, "{vertex:?}");
        }
        let (steep, _) = roof(2.0);
        assert_eq!(steep.vertices.len(), 8, "the ridge has an edge");
        // Bones stay with their vertices.
        let smooth = ImportOptions {
            normals: Normals::Computed,
            ..Default::default()
        };
        let package = converted("gltf/skin.gltf", smooth);
        let mesh = decode_mesh(&package.files["mesh-0.obj"]).unwrap();
        let skin = json(&package, "skin-0.askin");
        assert_eq!(
            skin["influences"].as_array().unwrap().len(),
            mesh.vertices.len()
        );
        assert_eq!(package.report.skinned_vertices, mesh.vertices.len());
    }
}
