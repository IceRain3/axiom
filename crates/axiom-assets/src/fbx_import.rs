//! Bounded host-side FBX and OBJ conversion (through ufbx) to the same native
//! package as glTF import: scene hierarchy, OBJ meshes with materials and
//! textures, skins (`.askin`) and animation clips (`.aanim`, baked per
//! node). Units become meters and axes right-handed Y-up, so Mixamo
//! characters and Mixamo "without skin" animation files import directly.
use crate::gltf_import::{
    error, node_paths, reencode_png, shape_channel, shape_objects, skeleton_json, smooth_normals,
    split_transform, unique_name, ImportReport, Package, MAX_CLIP_KEYS, MAX_MESH, MAX_OUTPUT,
    MAX_SKIN_JOINTS,
};
use crate::shapes::{MeshShape, MeshShapes, SHAPES_VERSION};
use crate::{
    companions, decode_mesh, import, Manifest, MapNames, NormalMap, PbrMaterial, MAX_VERTICES,
};
use axiom_core::Result;
use axiom_scene::{Document, Node, Scene, MAX_NODES};
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Largest model file (characters with embedded textures).
const MAX_FBX: u64 = 256 * 1024 * 1024;
/// Memory ufbx may use for one file (result and temporary).
const MAX_UFBX_MEMORY: usize = 1024 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

fn matrix(m: &ufbx::Matrix) -> Mat4 {
    Mat4::from_cols_array(&[
        m.m00 as f32,
        m.m10 as f32,
        m.m20 as f32,
        0.0,
        m.m01 as f32,
        m.m11 as f32,
        m.m21 as f32,
        0.0,
        m.m02 as f32,
        m.m12 as f32,
        m.m22 as f32,
        0.0,
        m.m03 as f32,
        m.m13 as f32,
        m.m23 as f32,
        1.0,
    ])
}

fn vec3(v: ufbx::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

/// A number to compare: there is one zero.
fn bits(value: f32) -> u32 {
    (value + 0.0).to_bits()
}

fn quat(q: ufbx::Quat) -> Quat {
    Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32)
}

fn local_matrix(transform: &ufbx::Transform) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        vec3(transform.scale),
        quat(transform.rotation).normalize(),
        vec3(transform.translation),
    )
}

/// A skin file to write: (file, bone typed ids, inverse binds, influences).
type PendingSkin = (
    String,
    Vec<Option<u32>>,
    Vec<[f32; 16]>,
    Vec<([u16; 4], [f32; 4])>,
);

struct Builder<'a> {
    root: &'a Path,
    files: BTreeMap<String, Vec<u8>>,
    document: Document,
    names: BTreeMap<Option<u32>, BTreeSet<String>>,
    /// ufbx node typed id → imported node id.
    imported: BTreeMap<u32, u32>,
    /// ufbx texture element id → generated file (None: unreadable).
    textures: BTreeMap<u32, Option<String>>,
    /// Pictures the materials of an OBJ name, by the names given to ufbx.
    pictures: BTreeMap<String, PathBuf>,
    /// Skins waiting for node paths: (file, bone typed ids, inverse binds,
    /// influences).
    skins: Vec<PendingSkin>,
    meshes: usize,
    skins_made: usize,
    skinned_vertices: usize,
    warnings: BTreeSet<String>,
    triangles: usize,
    output_bytes: usize,
}

/// The shapes of a mesh with names of their own.
fn blend_channels(mesh: &ufbx::Mesh) -> Vec<(String, &ufbx::BlendChannel)> {
    let mut named: Vec<(String, &ufbx::BlendChannel)> = Vec::new();
    for deformer in mesh.blend_deformers.iter() {
        for channel in deformer.channels.iter() {
            let name = channel.element.name.as_ref() as &str;
            // "Face.Smile": the name of its deformer goes before it.
            let name = name.rsplit('.').next().unwrap_or(name);
            let taken = |name: &str| named.iter().any(|(own, _)| own == name);
            let name = unique_name(name, named.len(), taken);
            named.push((name, channel));
        }
    }
    named
}

impl Builder<'_> {
    fn insert(&mut self, name: String, bytes: Vec<u8>) -> Result<()> {
        if bytes.len() > MAX_OUTPUT - self.output_bytes {
            return Err(error("converted package exceeds total byte limit"));
        }
        self.output_bytes += bytes.len();
        if self.files.insert(name, bytes).is_some() {
            return Err(error("duplicate generated filename"));
        }
        Ok(())
    }

    fn push_node(
        &mut self,
        name: &str,
        parent: Option<u32>,
        transform: axiom_scene::Transform,
        asset: Option<String>,
    ) -> Result<u32> {
        if self.document.nodes.len() >= MAX_NODES {
            return Err(error("converted scene exceeds node limit"));
        }
        let id = self.document.nodes.len() as u32 + 1;
        let base: String = if name.trim().is_empty() {
            format!("Node {id}")
        } else {
            name.replace('/', "_").chars().take(120).collect()
        };
        let taken = self.names.entry(parent).or_default();
        let mut name = base.clone();
        let mut copy = 2;
        while taken.contains(&name) {
            name = format!("{base} ({copy})");
            copy += 1;
        }
        taken.insert(name.clone());
        self.document.nodes.push(Node {
            id,
            name,
            parent,
            transform,
            asset,
        });
        Ok(id)
    }

    fn node(&mut self, node: &ufbx::Node, parent: Option<u32>, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(error(format!(
                "the model has more than {MAX_DEPTH} objects under one another"
            )));
        }
        let local = local_matrix(&node.local_transform);
        if !local.is_finite() {
            self.warnings
                .insert("Nodes with invalid transforms were skipped.".into());
            return Ok(());
        }
        let (transform, residual) = split_transform(&local)?;
        if residual.is_some() && !node.children.is_empty() {
            self.warnings
                .insert("Nonuniform scale on parent nodes is not passed to their children.".into());
        }
        let mut assets = Vec::new();
        if let Some(mesh) = &node.mesh {
            let skinned = !mesh.skin_deformers.is_empty();
            // Skinned vertices are posed by bones; static ones keep the
            // node's geometry offset and any residual scale.
            let bake = if skinned {
                None
            } else {
                let geometry = matrix(&node.geometry_to_node);
                let bake = residual.unwrap_or(Mat4::IDENTITY) * geometry;
                (bake != Mat4::IDENTITY).then_some(bake)
            };
            if mesh.material_parts.is_empty() {
                if let Some(path) = self.mesh(mesh, None, bake)? {
                    assets.push(path);
                }
            }
            for part in mesh.material_parts.iter() {
                if let Some(path) = self.mesh(mesh, Some(part), bake)? {
                    assets.push(path);
                }
            }
        }
        let single = (assets.len() == 1).then(|| assets[0].clone());
        let id = self.push_node(&node.element.name, parent, transform, single)?;
        self.imported.insert(node.element.typed_id, id);
        if assets.len() > 1 {
            for (index, asset) in assets.into_iter().enumerate() {
                self.push_node(
                    &format!("Part {}", index + 1),
                    Some(id),
                    axiom_scene::Transform::default(),
                    Some(asset),
                )?;
            }
        }
        for child in node.children.iter() {
            self.node(child, Some(id), depth + 1)?;
        }
        Ok(())
    }

    /// A texture as a PNG in the package (cached), or a warning.
    fn texture(&mut self, texture: &ufbx::Texture) -> Option<String> {
        let id = texture.element.element_id;
        if let Some(cached) = self.textures.get(&id) {
            return cached.clone();
        }
        let bytes: Result<Vec<u8>> = if !texture.content.is_empty() {
            Ok(texture.content.to_vec())
        } else {
            // External textures are looked for next to the model only.
            let known = self.pictures.get(texture.filename.as_ref() as &str);
            let names = [&texture.relative_filename, &texture.filename];
            known
                .cloned()
                .or_else(|| {
                    let beside = |name: &ufbx::String| companions::beside(self.root, name.as_ref());
                    names.into_iter().find_map(beside)
                })
                .and_then(|name| {
                    let path = import::resolve(self.root, &name).ok()?;
                    import::read(&path, crate::gltf_import::MAX_IMAGE).ok()
                })
                .ok_or_else(|| {
                    error(format!(
                        "texture {} was not found",
                        texture.filename.as_ref() as &str
                    ))
                })
        };
        let file = match bytes.and_then(|bytes| reencode_png(&bytes)) {
            Ok(png) => {
                let name = format!("texture-{}.png", self.textures.len());
                match self.insert(name.clone(), png) {
                    Ok(()) => Some(name),
                    Err(problem) => {
                        self.warnings
                            .insert(format!("Texture not imported: {}", problem.0));
                        None
                    }
                }
            }
            Err(problem) => {
                self.warnings
                    .insert(format!("Texture not imported: {}", problem.0));
                None
            }
        };
        self.textures.insert(id, file.clone());
        file
    }

    /// Convert one material part of a mesh (all faces without parts).
    fn mesh(
        &mut self,
        mesh: &ufbx::Mesh,
        part: Option<&ufbx::MeshPart>,
        bake: Option<Mat4>,
    ) -> Result<Option<String>> {
        let faces: Vec<u32> = match part {
            Some(part) => part.face_indices.to_vec(),
            None => (0..mesh.faces.len() as u32).collect(),
        };
        let mut corners = vec![0u32; mesh.max_face_triangles * 3];
        // Unique corners by vertex, normal and uv, in first-use order. Many
        // files number the normals of all corners apart, so what they are
        // counts, not their numbers. The vertex has the weights of bones.
        let mut unique: HashMap<(u32, [u32; 3], [u32; 2]), u32> = HashMap::new();
        let mut sources: Vec<(u32, usize)> = Vec::new();
        let mut indices = Vec::new();
        for &face in &faces {
            let Some(&face) = mesh.faces.get(face as usize) else {
                continue;
            };
            if face.num_indices < 3 {
                continue;
            }
            let triangles = mesh.triangulate_face(&mut corners, face) as usize;
            for &corner in &corners[..triangles * 3] {
                let corner = corner as usize;
                let mut normal = [0; 3];
                if mesh.vertex_normal.exists {
                    normal = vec3(mesh.vertex_normal[corner]).to_array().map(bits);
                }
                let mut uv = [0; 2];
                if mesh.vertex_uv.exists {
                    let at = mesh.vertex_uv[corner];
                    uv = [at.x as f32, at.y as f32].map(bits);
                }
                let key = (mesh.vertex_indices[corner], normal, uv);
                let next = unique.len() as u32;
                let index = *unique.entry(key).or_insert_with(|| {
                    sources.push((key.0, corner));
                    next
                });
                indices.push(index);
                if sources.len() > MAX_VERTICES {
                    return Err(error(format!(
                        "mesh {} exceeds {MAX_VERTICES} vertices",
                        mesh.element.name.as_ref() as &str
                    )));
                }
            }
        }
        if indices.is_empty() {
            return Ok(None);
        }
        if mesh.reversed_winding {
            for triangle in indices.as_chunks_mut::<3>().0 {
                triangle.swap(1, 2);
            }
        }
        let mut positions: Vec<[f32; 3]> = sources
            .iter()
            .map(|&(_, corner)| vec3(mesh.vertex_position[corner]).to_array())
            .collect();
        let mut normals: Vec<[f32; 3]> = if mesh.vertex_normal.exists {
            sources
                .iter()
                .map(|&(_, corner)| vec3(mesh.vertex_normal[corner]).to_array())
                .collect()
        } else {
            smooth_normals(&positions, &indices)
        };
        let uvs: Vec<[f32; 2]> = sources
            .iter()
            .map(|&(_, corner)| {
                if mesh.vertex_uv.exists {
                    let uv = mesh.vertex_uv[corner];
                    [uv.x as f32, uv.y as f32]
                } else {
                    [0.0, 0.0]
                }
            })
            .collect();
        if let Some(bake) = bake {
            let normal_matrix = bake.inverse().transpose();
            for position in &mut positions {
                *position = bake.transform_point3(Vec3::from(*position)).to_array();
            }
            for normal in &mut normals {
                *normal = normal_matrix
                    .transform_vector3(Vec3::from(*normal))
                    .normalize_or_zero()
                    .to_array();
            }
            if bake.determinant() < 0.0 {
                for triangle in indices.as_chunks_mut::<3>().0 {
                    triangle.swap(1, 2);
                }
            }
        }
        for normal in &mut normals {
            let value = Vec3::from(*normal);
            if !value.is_finite() || value.length_squared() < 1e-12 {
                *normal = [0.0, 1.0, 0.0];
            }
        }
        if positions.iter().flatten().any(|value| !value.is_finite()) {
            return Err(error("mesh has invalid vertex positions"));
        }
        let index = self.meshes;
        self.meshes += 1;
        // Bone influences in the native vertex order (first use).
        let skin_file = match mesh.skin_deformers.first() {
            Some(skin) if skin.clusters.len() > MAX_SKIN_JOINTS => {
                return Err(error(format!(
                    "a skin needs at most {MAX_SKIN_JOINTS} bones; this one has {}",
                    skin.clusters.len()
                )));
            }
            Some(skin) => {
                let influences = sources
                    .iter()
                    .map(|&(vertex, _)| {
                        let mut weights: Vec<(u16, f32)> = skin
                            .vertices
                            .get(vertex as usize)
                            .map(|entry| {
                                let begin = entry.weight_begin as usize;
                                let end = begin + entry.num_weights as usize;
                                skin.weights
                                    .get(begin..end)
                                    .unwrap_or_default()
                                    .iter()
                                    .filter(|weight| {
                                        weight.weight.is_finite() && weight.weight > 0.0
                                    })
                                    .map(|weight| {
                                        (weight.cluster_index as u16, weight.weight as f32)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        weights.sort_by(|a, b| b.1.total_cmp(&a.1));
                        let mut joints = [0u16; 4];
                        let mut values = [0f32; 4];
                        for (slot, (joint, weight)) in weights.into_iter().take(4).enumerate() {
                            joints[slot] = joint;
                            values[slot] = weight;
                        }
                        (joints, values)
                    })
                    .collect();
                let bones = skin
                    .clusters
                    .iter()
                    .map(|cluster| cluster.bone_node.as_ref().map(|bone| bone.element.typed_id))
                    .collect();
                let binds = skin
                    .clusters
                    .iter()
                    .map(|cluster| matrix(&cluster.geometry_to_bone).to_cols_array())
                    .collect();
                let file = format!("skin-{index}.askin");
                self.skins.push((file.clone(), bones, binds, influences));
                Some(file)
            }
            None => None,
        };
        let shapes_file = self.shapes(mesh, &sources, bake, index)?;
        let mut obj = String::new();
        for [x, y, z] in &positions {
            writeln!(obj, "v {x} {y} {z}").expect("String write");
        }
        // FBX and OBJ share the bottom-left UV origin.
        for [u, v] in &uvs {
            writeln!(obj, "vt {u} {v}").expect("String write");
        }
        for [x, y, z] in &normals {
            writeln!(obj, "vn {x} {y} {z}").expect("String write");
        }
        for &[a, b, c] in indices.as_chunks::<3>().0 {
            let (a, b, c) = (a + 1, b + 1, c + 1);
            writeln!(obj, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}").expect("String write");
        }
        if obj.len() > MAX_MESH {
            return Err(error("converted OBJ exceeds native byte limit"));
        }
        decode_mesh(obj.as_bytes())?;
        let mesh_file = format!("mesh-{index}.obj");
        self.insert(mesh_file.clone(), obj.into_bytes())?;
        self.triangles += indices.len() / 3;

        let material = part.and_then(|part| mesh.materials.get(part.index as usize));
        let unit = |value: f64| {
            if value.is_finite() {
                value.clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        };
        let mut maps = MapNames::default();
        let (tint, texture, normal_map, pbr) = match material {
            Some(material) => {
                let pbr = &material.pbr;
                let base = pbr.base_color.value_vec4;
                let factor = if pbr.base_factor.has_value {
                    pbr.base_factor.value_vec4.x
                } else {
                    1.0
                };
                let tint = [
                    unit(base.x * factor),
                    unit(base.y * factor),
                    unit(base.z * factor),
                    if base.w.is_finite() && base.w > 0.0 {
                        unit(base.w)
                    } else {
                        1.0
                    },
                ];
                let base_texture = pbr.base_color.texture.as_ref().or(material
                    .fbx
                    .diffuse_color
                    .texture
                    .as_ref());
                let texture = base_texture.and_then(|texture| self.texture(texture));
                // A texture replaces the colour (FBX keeps a grey default).
                let tint = if texture.is_some() {
                    [1.0, 1.0, 1.0, tint[3]]
                } else {
                    tint
                };
                let normal = pbr
                    .normal_map
                    .texture
                    .as_ref()
                    .or(material.fbx.normal_map.texture.as_ref())
                    .and_then(|texture| self.texture(texture))
                    .map(|texture| NormalMap {
                        texture,
                        strength: 1.0,
                        flip_y: false,
                    });
                let mut map = |own: &ufbx::MaterialMap| {
                    let texture = own.texture.as_ref().filter(|_| own.texture_enabled);
                    texture.and_then(|texture| self.texture(texture))
                };
                maps = MapNames {
                    metallic: map(&pbr.metalness),
                    roughness: map(&pbr.roughness),
                    emissive: map(&pbr.emission_color),
                    occlusion: map(&pbr.ambient_occlusion),
                };
                // A picture replaces the number, which may be 0 beside it.
                let mapped = |map: &Option<String>, number: f32| match map {
                    Some(_) => 1.0,
                    None => number,
                };
                let metallic = mapped(&maps.metallic, unit(pbr.metalness.value_vec4.x));
                let roughness = if pbr.roughness.has_value {
                    unit(pbr.roughness.value_vec4.x)
                } else {
                    0.6
                };
                let roughness = mapped(&maps.roughness, roughness);
                let emissive = [
                    unit(pbr.emission_color.value_vec4.x * pbr.emission_factor.value_vec4.x),
                    unit(pbr.emission_color.value_vec4.y * pbr.emission_factor.value_vec4.x),
                    unit(pbr.emission_color.value_vec4.z * pbr.emission_factor.value_vec4.x),
                ];
                (
                    tint,
                    texture,
                    normal,
                    PbrMaterial {
                        metallic,
                        roughness: roughness.max(0.045),
                        emissive,
                    },
                )
            }
            None => (
                [0.8, 0.8, 0.8, 1.0],
                None,
                None,
                PbrMaterial {
                    metallic: 0.0,
                    roughness: 0.6,
                    emissive: [0.0; 3],
                },
            ),
        };
        pbr.validate()?;
        if let Some(normal) = &normal_map {
            normal.validate()?;
        }
        let texture = match texture {
            Some(texture) => texture,
            None => {
                let white = "white.ppm".to_string();
                if !self.files.contains_key(&white) {
                    self.insert(white.clone(), b"P3\n1 1\n255\n255 255 255\n".to_vec())?;
                }
                white
            }
        };
        let manifest = Manifest {
            mesh: mesh_file,
            texture,
            tint,
            pbr: Some(pbr),
            normal_map,
            maps,
            skin: skin_file,
            shapes: shapes_file,
            sides: Default::default(),
            blend: Default::default(),
            cutoff: crate::CUTOFF,
            values: Default::default(),
        };
        let path = format!("material-{index}.json");
        self.insert(
            path.clone(),
            serde_json::to_vec_pretty(&manifest).map_err(|e| error(e.to_string()))?,
        )?;
        Ok(Some(path))
    }

    /// The shapes of a mesh for the vertices it is written with.
    fn shapes(
        &mut self,
        mesh: &ufbx::Mesh,
        sources: &[(u32, usize)],
        bake: Option<Mat4>,
        index: usize,
    ) -> Result<Option<String>> {
        let bake = bake.unwrap_or(Mat4::IDENTITY);
        let turn = bake.inverse().transpose();
        let mut shapes: Vec<MeshShape> = Vec::new();
        for (name, channel) in blend_channels(mesh) {
            let Some(target) = &channel.target_shape else {
                continue;
            };
            let offsets = target.offset_vertices.iter().enumerate();
            let of: HashMap<u32, usize> = offsets.map(|(at, vertex)| (*vertex, at)).collect();
            let mut shape = MeshShape {
                name,
                weight: (channel.weight as f32).clamp(-10.0, 10.0),
                vertices: Vec::new(),
                positions: Vec::new(),
                normals: Vec::new(),
            };
            for (place, (vertex, _)) in sources.iter().enumerate() {
                let Some(by) = of
                    .get(vertex)
                    .and_then(|at| target.position_offsets.get(*at))
                else {
                    continue;
                };
                let by = bake.transform_vector3(vec3(*by));
                let bent = target.normal_offsets.get(of[vertex]);
                let bent = bent.map_or(Vec3::ZERO, |bent| turn.transform_vector3(vec3(*bent)));
                if by.is_finite() && bent.is_finite() {
                    shape.vertices.push(place as u32);
                    shape.positions.push(by.to_array());
                    shape.normals.push(bent.to_array());
                }
            }
            shapes.push(shape);
        }
        if shapes.is_empty() {
            return Ok(None);
        }
        let file = format!("shapes-{index}.ashapes");
        let shapes = MeshShapes {
            version: SHAPES_VERSION,
            shapes,
        };
        let bytes = serde_json::to_vec(&shapes).map_err(|told| error(told.to_string()))?;
        self.insert(file.clone(), bytes)?;
        Ok(Some(file))
    }

    fn write_skins(&mut self, paths: &BTreeMap<u32, String>) -> Result<usize> {
        let pending = std::mem::take(&mut self.skins);
        let count = pending.len();
        self.skins_made = count;
        self.skinned_vertices = pending.iter().map(|(_, _, _, skin)| skin.len()).sum();
        for (file, bones, binds, influences) in pending {
            let mut joints: Vec<Option<String>> = bones
                .iter()
                .map(|bone| {
                    bone.and_then(|bone| self.imported.get(&bone))
                        .and_then(|id| paths.get(id))
                        .cloned()
                })
                .collect();
            let fallback = joints
                .iter()
                .flatten()
                .next()
                .cloned()
                .ok_or_else(|| error("none of the skin's bones were imported"))?;
            if joints.iter().any(Option::is_none) {
                self.warnings
                    .insert("Some skin bones were not imported and follow another bone.".into());
            }
            let joints: Vec<String> = joints
                .iter_mut()
                .map(|joint| joint.take().unwrap_or_else(|| fallback.clone()))
                .collect();
            if binds.iter().flatten().any(|value| !value.is_finite()) {
                return Err(error("invalid skin bind matrices"));
            }
            let influences: Vec<serde_json::Value> = influences
                .into_iter()
                .map(|(bones, mut weights)| {
                    for (bone, weight) in bones.iter().zip(&mut weights) {
                        if usize::from(*bone) >= joints.len() {
                            *weight = 0.0;
                        }
                    }
                    serde_json::json!({"joints": bones, "weights": weights})
                })
                .collect();
            let bytes = serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "joints": joints,
                "inverse_binds": binds,
                "influences": influences,
            }))
            .map_err(|e| error(e.to_string()))?;
            self.insert(file, bytes)?;
        }
        Ok(count)
    }

    /// Bake every animation stack into a clip of per-node channels.
    fn write_animations(
        &mut self,
        scene: &ufbx::Scene,
        paths: &BTreeMap<u32, String>,
        stem: &str,
    ) -> Result<usize> {
        let skeleton = skeleton_json(&self.document);
        let mut names = BTreeSet::new();
        let mut written = 0;
        for (index, stack) in scene.anim_stacks.iter().enumerate() {
            let baked = match ufbx::bake_anim(
                scene,
                &stack.anim,
                ufbx::BakeOpts {
                    key_reduction_enabled: true,
                    key_reduction_rotation: true,
                    ..Default::default()
                },
            ) {
                Ok(baked) => baked,
                Err(problem) => {
                    self.warnings.insert(format!(
                        "Animation {} was not imported: {}",
                        stack.element.name.as_ref() as &str,
                        problem.description.as_ref() as &str
                    ));
                    continue;
                }
            };
            let start = baked.playback_time_begin;
            let mut channels = Vec::new();
            let mut keys = 0usize;
            let mut duration = 0f32;
            for node in baked.nodes.iter() {
                let Some(path) = self
                    .imported
                    .get(&node.typed_id)
                    .and_then(|id| paths.get(id))
                else {
                    continue;
                };
                let Some(source) = scene.nodes.get(node.typed_id as usize) else {
                    continue;
                };
                let rest = &source.local_transform;
                let mut channel = |property: &str,
                                   constant: bool,
                                   samples: Vec<(f64, [f32; 4])>,
                                   rest: [f32; 4]| {
                    // A constant channel at the rest value changes nothing.
                    if constant
                        && samples.first().is_some_and(|(_, value)| {
                            value.iter().zip(rest).all(|(a, b)| (a - b).abs() < 1e-5)
                        })
                    {
                        return;
                    }
                    let (mut times, mut values) = (Vec::new(), Vec::new());
                    for (time, value) in samples {
                        let time = (time - start) as f32;
                        if !time.is_finite()
                            || value.iter().any(|v| !v.is_finite() || v.abs() > 1e6)
                            || times.last().is_some_and(|last| time <= *last)
                        {
                            continue;
                        }
                        times.push(time.max(0.0));
                        values.push(value);
                    }
                    let Some(&last) = times.last() else {
                        return;
                    };
                    duration = duration.max(last);
                    keys += times.len();
                    channels.push(serde_json::json!({
                        "path": path,
                        "property": property,
                        "times": times,
                        "values": values,
                    }));
                };
                let point = |v: ufbx::Vec3| [v.x as f32, v.y as f32, v.z as f32, 0.0];
                channel(
                    "translation",
                    node.constant_translation,
                    node.translation_keys
                        .iter()
                        .map(|key| (key.time, point(key.value)))
                        .collect(),
                    point(rest.translation),
                );
                channel(
                    "rotation",
                    node.constant_rotation,
                    node.rotation_keys
                        .iter()
                        .map(|key| (key.time, quat(key.value).normalize().to_array()))
                        .collect(),
                    quat(rest.rotation).normalize().to_array(),
                );
                channel(
                    "scale",
                    node.constant_scale,
                    node.scale_keys
                        .iter()
                        .map(|key| (key.time, point(key.value)))
                        .collect(),
                    point(rest.scale),
                );
            }
            let mut values = Vec::new();
            for node in scene.nodes.iter() {
                let Some(mesh) = &node.mesh else {
                    continue;
                };
                let Some(id) = self.imported.get(&node.element.typed_id) else {
                    continue;
                };
                for (name, channel) in blend_channels(mesh) {
                    let mut elements = baked.elements.iter();
                    let id_of = channel.element.element_id;
                    let element = elements.find(|own| own.element_id == id_of);
                    let mut props = element.into_iter().flat_map(|own| own.props.iter());
                    let Some(prop) = props.find(|own| own.name.as_ref() as &str == "DeformPercent")
                    else {
                        continue;
                    };
                    let times = prop.keys.iter().map(|key| (key.time - start) as f32);
                    let times: Vec<f32> = times.collect();
                    let weights = prop.keys.iter().map(|key| key.value.x as f32 / 100.0);
                    let weights: Vec<f32> = weights.collect();
                    let objects = shape_objects(&self.document, *id);
                    let paths: Vec<&String> =
                        objects.iter().filter_map(|id| paths.get(id)).collect();
                    shape_channel(&mut values, &paths, &name, false, (&times, &weights));
                    duration = times.iter().copied().fold(duration, f32::max);
                }
            }
            // Exporters give takes generic names (Mixamo: "mixamo.com");
            // then the file name says what the animation is.
            let take = stack.element.name.as_ref() as &str;
            let take = take.rsplit('|').next().unwrap_or(take).trim();
            let generic = take.is_empty()
                || take.eq_ignore_ascii_case("mixamo.com")
                || take.to_ascii_lowercase().starts_with("take 0")
                || take.eq_ignore_ascii_case("default take")
                || take.eq_ignore_ascii_case("unreal take");
            let base: String = if !generic {
                take.chars().take(100).collect()
            } else if !stem.trim().is_empty() {
                stem.chars().take(100).collect()
            } else {
                format!("Animation {}", index + 1)
            };
            if channels.is_empty() && values.is_empty() {
                // Nothing moves. Of a character it is a pose to hold, such
                // as the T-pose; of a thing an empty take of its exporter.
                // Mixamo adds a nameless empty one to its own.
                if generic || self.skins_made == 0 && self.meshes > 0 {
                    continue;
                }
                for (node, path) in scene.nodes.iter().filter_map(|node| {
                    let id = self.imported.get(&node.element.typed_id)?;
                    Some((node, paths.get(id)?))
                }) {
                    let rest = &node.local_transform;
                    let turn = quat(rest.rotation).normalize().to_array();
                    let place = vec3(rest.translation).extend(0.0).to_array();
                    for (property, value) in [("translation", place), ("rotation", turn)] {
                        channels.push(serde_json::json!({
                            "path": path,
                            "property": property,
                            "times": [0.0],
                            "values": [value],
                        }));
                    }
                }
                if channels.is_empty() {
                    continue;
                }
                keys = channels.len();
            }
            if keys > MAX_CLIP_KEYS || duration > 3600.0 {
                self.warnings.insert(format!(
                    "Animation \"{base}\" is too long ({keys} keys) and was skipped."
                ));
                continue;
            }
            let mut name = base.clone();
            let mut copy = 2;
            while !names.insert(name.clone()) {
                name = format!("{base} ({copy})");
                copy += 1;
            }
            let duration = (baked.playback_duration as f32).max(duration);
            let bytes = serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "name": name,
                "duration": if duration.is_finite() { duration.min(3600.0) } else { 0.0 },
                "channels": channels,
                "values": values,
                "skeleton": skeleton,
            }))
            .map_err(|e| error(e.to_string()))?;
            self.insert(format!("anim-{index}.aanim"), bytes)?;
            written += 1;
        }
        Ok(written)
    }
}

/// The materials of an OBJ as one text for ufbx, which itself reads no files:
/// pictures get names of our own, as theirs may have spaces and options.
fn obj_materials(root: &Path, obj: &[u8], warnings: &mut BTreeSet<String>) -> ObjMaterials {
    let mut out = ObjMaterials::default();
    let files = companions::materials_of(root, &String::from_utf8_lossy(obj));
    for name in files.missing {
        warnings.insert(format!(
            "The materials {name} were not found beside the model; it has a plain one."
        ));
    }
    for file in files.found {
        let Ok(bytes) = import::read(&root.join(&file), companions::MAX_MTL) else {
            warnings.insert(format!("{} could not be read.", file.display()));
            continue;
        };
        let within = file.parent().map(Path::to_owned).unwrap_or_default();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let words = line.trim().split_once(char::is_whitespace);
            let picture = words.filter(|(key, _)| companions::is_picture(key));
            let Some((key, value)) = picture else {
                out.text += line;
                out.text += "\n";
                continue;
            };
            match companions::picture_of(&root.join(&within), value) {
                Ok(picture) => {
                    let name = format!("picture{}", out.pictures.len());
                    out.text += &format!("{key} {name}\n");
                    out.pictures.insert(name, within.join(picture));
                }
                Err(name) => {
                    warnings.insert(format!("Texture not imported: {name} was not found"));
                }
            }
        }
    }
    out
}

#[derive(Default)]
struct ObjMaterials {
    text: String,
    pictures: BTreeMap<String, PathBuf>,
}

/// Import a host-selected .fbx (binary or ASCII) or .obj file.
pub fn convert(source: &Path) -> Result<Package> {
    let source = source.canonicalize().map_err(import::io_error)?;
    let root = source
        .parent()
        .ok_or_else(|| error("missing source directory"))?;
    let bytes = import::read(&source, MAX_FBX)?;
    let mut warnings = BTreeSet::new();
    let obj = source
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("obj"));
    let materials = match obj {
        true => obj_materials(root, &bytes, &mut warnings),
        false => ObjMaterials::default(),
    };
    let limits = || ufbx::AllocatorOpts {
        memory_limit: MAX_UFBX_MEMORY,
        ..Default::default()
    };
    let scene = ufbx::load_memory(
        &bytes,
        ufbx::LoadOpts {
            temp_allocator: limits(),
            result_allocator: limits(),
            target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
            target_unit_meters: 1.0,
            space_conversion: ufbx::SpaceConversion::ModifyGeometry,
            geometry_transform_handling: ufbx::GeometryTransformHandling::HelperNodes,
            generate_missing_normals: true,
            clean_skin_weights: true,
            // Textures are read by the importer, only next to the model.
            load_external_files: false,
            obj_mtl_data: materials.text.as_bytes().into(),
            file_format: match obj {
                true => ufbx::FileFormat::Obj,
                false => ufbx::FileFormat::Unknown,
            },
            node_depth_limit: MAX_DEPTH as u32,
            ..Default::default()
        },
    )
    .map_err(|problem| {
        error(format!(
            "the model could not be read: {}",
            problem.description.as_ref() as &str
        ))
    })?;
    let mut builder = Builder {
        root,
        files: BTreeMap::new(),
        document: Document::default(),
        names: BTreeMap::new(),
        imported: BTreeMap::new(),
        textures: BTreeMap::new(),
        pictures: materials.pictures,
        skins: Vec::new(),
        skinned_vertices: 0,
        skins_made: 0,
        meshes: 0,
        warnings,
        triangles: 0,
        output_bytes: 0,
    };
    for node in scene.root_node.children.iter() {
        builder.node(node, None, 1)?;
    }
    let paths = node_paths(&builder.document);
    let skins = builder.write_skins(&paths)?;
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let animations = builder.write_animations(&scene, &paths, &stem)?;
    if builder.meshes == 0 && animations == 0 {
        return Err(error("the model has no meshes and no animations"));
    }
    let document = std::mem::take(&mut builder.document);
    let scene = Scene::new(document)?;
    let nodes = scene.document().nodes.len();
    let bytes = scene.to_json()?;
    builder.insert("scene.json".into(), bytes)?;
    Ok(Package {
        report: ImportReport {
            nodes,
            skins,
            skinned_vertices: builder.skinned_vertices,
            animations,
            asset_bundles: builder.meshes,
            triangles: builder.triangles,
            warnings: builder.warnings.into_iter().collect(),
        },
        files: builder.files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_mesh;

    fn sample(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fbx")
            .join(name)
    }

    fn json(package: &Package, name: &str) -> serde_json::Value {
        serde_json::from_slice(&package.files[name]).unwrap()
    }

    #[test]
    fn converts_skinned_animated_fbx_in_meters() {
        let package = convert(&sample("wave.fbx")).unwrap();
        let report = &package.report;
        assert_eq!(
            (
                report.skins,
                report.animations,
                report.asset_bundles,
                report.triangles
            ),
            (1, 1, 1, 1)
        );
        let manifest: Manifest = serde_json::from_slice(&package.files["material-0.json"]).unwrap();
        assert_eq!(manifest.skin.as_deref(), Some("skin-0.askin"));
        assert!((manifest.tint[0] - 0.8).abs() < 1e-3, "{:?}", manifest.tint);
        let mesh = decode_mesh(&package.files["mesh-0.obj"]).unwrap();
        // Centimeters become meters.
        let far = mesh
            .vertices
            .iter()
            .map(|vertex| vertex.position[0])
            .fold(0.0f32, f32::max);
        assert!((far - 2.0).abs() < 1e-4, "{far}");
        let skin = json(&package, "skin-0.askin");
        assert_eq!(
            skin["joints"],
            serde_json::json!(["mixamorig:Root", "mixamorig:Root/mixamorig:Joint"])
        );
        assert_eq!(
            skin["influences"].as_array().unwrap().len(),
            mesh.vertices.len()
        );
        assert!((skin["inverse_binds"][1][12].as_f64().unwrap() + 1.0).abs() < 1e-5);
        // "mixamo.com" takes are named after the file.
        let clip = json(&package, "anim-0.aanim");
        assert_eq!(clip["name"], "wave");
        assert!((clip["duration"].as_f64().unwrap() - 1.0).abs() < 1e-4);
        let channel = &clip["channels"][0];
        assert_eq!(channel["path"], "mixamorig:Root/mixamorig:Joint");
        assert_eq!(channel["property"], "rotation");
        let last = channel["values"].as_array().unwrap().last().unwrap();
        assert!((last[2].as_f64().unwrap() - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        assert_eq!(clip["skeleton"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn shapes_come_with_an_fbx() {
        let text = std::fs::read_to_string(sample("wave.fbx")).unwrap();
        // Git gives it other line ends on Windows.
        let text = text.replace("\r\n", "\n");
        let objects = "	Geometry: 7000, \"Geometry::Smile\", \"Shape\" {
		Version: 100
		Indexes: *1 {
			a: 2
		}
		Vertices: *3 {
			a: 0,50,0
		}
		Normals: *3 {
			a: 0,0,0
		}
	}
	Deformer: 7100, \"Deformer::Face\", \"BlendShape\" {
		Version: 100
	}
	Deformer: 7200, \"SubDeformer::Face.Smile\", \"BlendShapeChannel\" {
		Version: 100
		DeformPercent: 25
		FullWeights: *1 {
			a: 100
		}
	}
	AnimationCurveNode: 7300, \"AnimCurveNode::DeformPercent\", \"\" {
		Properties70:  {
			P: \"d|DeformPercent\", \"Number\", \"\", \"A\",0
		}
	}
	AnimationCurve: 7400, \"AnimCurve::\", \"\" {
		Default: 0
		KeyVer: 4008
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,100
		}
		KeyAttrFlags: *1 {
			a: 24836
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,0,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
}
Connections:  {
	C: \"OO\",7100,1000
	C: \"OO\",7200,7100
	C: \"OO\",7000,7200
	C: \"OO\",7300,6100
	C: \"OP\",7300,7200, \"DeformPercent\"
	C: \"OP\",7400,7300, \"d|DeformPercent\"
";
        let at = text
            .find("}\nConnections:  {\n")
            .or_else(|| text.find("}\n\nConnections:"));
        let at = at.unwrap();
        let rest = &text[at..];
        let after = rest.find("{\n").unwrap() + 2;
        let text = format!("{}{objects}{}", &text[..at], &rest[after..]);
        let file = std::env::temp_dir().join(format!("axiom-shapes-{}.fbx", std::process::id()));
        std::fs::write(&file, text).unwrap();
        let package = convert(&file);
        std::fs::remove_file(&file).unwrap();
        let package = package.unwrap();
        let manifest: Manifest = serde_json::from_slice(&package.files["material-0.json"]).unwrap();
        assert!(manifest.skin.is_some());
        let shapes: MeshShapes =
            serde_json::from_slice(&package.files[&manifest.shapes.unwrap()]).unwrap();
        let shape = &shapes.shapes[0];
        assert_eq!((shape.name.as_str(), shape.weight), ("Smile", 0.25));
        let mesh = decode_mesh(&package.files["mesh-0.obj"]).unwrap();
        assert_eq!(shape.vertices.len(), 1);
        let place = mesh.vertices[shape.vertices[0] as usize].position;
        assert!((place[0] - 2.0).abs() < 1e-4, "{place:?}");
        // Half a meter, not fifty.
        assert!((shape.positions[0][1] - 0.5).abs() < 1e-4, "{shape:?}");
        let clip = json(&package, "anim-0.aanim");
        let value = &clip["values"][0];
        assert_eq!(value["property"], serde_json::json!({"shape": "Smile"}));
        let last = value["values"].as_array().unwrap().last().unwrap();
        assert!((last[0].as_f64().unwrap() - 1.0).abs() < 1e-4, "{value}");
    }

    #[test]
    fn animation_only_files_import_as_clips_and_bad_files_fail() {
        let package = convert(&sample("Wave Only.fbx")).unwrap();
        assert_eq!(
            (package.report.animations, package.report.asset_bundles),
            (1, 0)
        );
        assert_eq!(json(&package, "anim-0.aanim")["name"], "Wave Only");
        assert!(!package.files.keys().any(|name| name.starts_with("mesh-")));
        let directory = std::env::temp_dir().join(format!("axiom-fbx-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let garbage = directory.join("garbage.fbx");
        std::fs::write(&garbage, b"Kaydara FBX Binary  \0\x1a\0broken").unwrap();
        let empty = directory.join("empty.fbx");
        std::fs::write(
            &empty,
            "; FBX 7.4.0 project file\nFBXHeaderExtension:  {\n\tFBXVersion: 7400\n}\n",
        )
        .unwrap();
        let results = [convert(&garbage).is_err(), convert(&empty).is_err()];
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(results, [true, true]);
    }

    /// A box from 0 to 1, 2 and 3 metres, with a picture whose name has a
    /// space, in a folder of its own.
    #[test]
    fn converts_an_obj_with_its_materials() {
        let folder = std::env::temp_dir().join(format!("axiom-obj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("tex")).unwrap();
        let mut obj = String::from("mtllib box.mtl\no Box\n");
        for z in [0, 3] {
            for [x, y] in [[0, 0], [1, 0], [1, 2], [0, 2]] {
                obj += &format!("v {x} {y} {z}\n");
            }
        }
        obj += "vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl wood\n";
        for face in [
            "1 4 3 2", "5 6 7 8", "1 2 6 5", "2 3 7 6", "3 4 8 7", "4 1 5 8",
        ] {
            let corners = face.split(' ').enumerate();
            let corners: Vec<_> = corners.map(|(at, v)| format!("{v}/{}", at + 1)).collect();
            obj += &format!("f {}\n", corners.join(" "));
        }
        let mtl = "newmtl wood\nKd 0.5 0.5 0.5\nmap_Kd -s 1 1 1 tex\\old wood.ppm\n\
                   map_Ks lost.png\n";
        std::fs::write(folder.join("box.obj"), &obj).unwrap();
        std::fs::write(folder.join("box.mtl"), mtl).unwrap();
        std::fs::write(folder.join("tex/old wood.ppm"), "P3\n1 1\n255\n200 90 10\n").unwrap();
        let package = convert(&folder.join("box.obj")).unwrap();
        assert_eq!(package.report.triangles, 12);
        let mesh = decode_mesh(&package.files["mesh-0.obj"]).unwrap();
        let ends = |end: fn(f32, f32) -> f32, from: f32| {
            let places = mesh.vertices.iter().map(|vertex| vertex.position);
            places.fold([from; 3], |out, at| {
                std::array::from_fn(|i| end(out[i], at[i]))
            })
        };
        assert_eq!(ends(f32::min, 9.0), [0.0; 3]);
        assert_eq!(ends(f32::max, -9.0), [1.0, 2.0, 3.0]);
        // Faces look outwards: nothing is mirrored.
        for face in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = face.map(|at| Vec3::from(mesh.vertices[at as usize].position));
            let normal = (b - a).cross(c - a);
            let out = (a + b + c) / 3.0 - Vec3::new(0.5, 1.0, 1.5);
            assert!(normal.dot(out) > 0.0);
            let told = Vec3::from(mesh.vertices[face[0] as usize].normal);
            assert!(told.dot(normal) > 0.0);
        }
        let manifest = json(&package, "material-0.json");
        assert_eq!(manifest["texture"], "texture-0.png");
        assert!(package.files.contains_key("texture-0.png"));
        let told = package.report.warnings.join("\n");
        assert!(told.contains("lost.png was not found"), "{told}");
        // Without its materials it is imported all the same.
        std::fs::remove_file(folder.join("box.mtl")).unwrap();
        let package = convert(&folder.join("box.obj")).unwrap();
        assert_eq!(json(&package, "material-0.json")["texture"], "white.ppm");
        assert!(package.report.warnings.join("\n").contains("box.mtl"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// An empty take of a character is a pose to hold; of a thing it is
    /// nothing.
    #[test]
    fn a_pose_without_movement_is_a_clip_of_a_character() {
        let text = std::fs::read_to_string(sample("wave.fbx")).unwrap();
        assert!(text.contains("a: 0,90"));
        let folder = std::env::temp_dir().join(format!("axiom-tpose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let pose = text
            .replace("a: 0,90", "a: 0,0")
            .replace("mixamo.com", "T-Pose");
        std::fs::write(folder.join("hero.fbx"), &pose).unwrap();
        let package = convert(&folder.join("hero.fbx")).unwrap();
        assert_eq!(package.report.animations, 1);
        let clip = json(&package, "anim-0.aanim");
        assert_eq!(clip["name"], "T-Pose");
        let channels = clip["channels"].as_array().unwrap();
        assert!(channels
            .iter()
            .any(|channel| channel["path"] == "mixamorig:Root/mixamorig:Joint"));
        assert!(channels
            .iter()
            .all(|channel| channel["times"] == serde_json::json!([0.0])));
        // The same without its skin.
        let still = pose.replace("Deformer::", "Nothing::");
        let still = still.replace("\"Skin\"", "\"None\"");
        std::fs::write(folder.join("crate.fbx"), still).unwrap();
        if let Ok(package) = convert(&folder.join("crate.fbx")) {
            assert_eq!((package.report.skins, package.report.animations), (0, 0));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Corners that look the same are one vertex, however their normals and
    /// places in the picture are numbered; a hard edge and a seam stay.
    #[test]
    fn corners_are_joined_by_what_they_are() {
        let folder = std::env::temp_dir().join(format!("axiom-corners-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let count = |normals: [&str; 6], places: [&str; 6]| {
            let mut obj = String::from("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\n");
            normals.iter().for_each(|n| obj += &format!("vn {n}\n"));
            places.iter().for_each(|uv| obj += &format!("vt {uv}\n"));
            obj += "f 1/1/1 2/2/2 3/3/3\nf 1/4/4 3/5/5 4/6/6\n";
            std::fs::write(folder.join("quad.obj"), obj).unwrap();
            let package = convert(&folder.join("quad.obj")).unwrap();
            assert_eq!(package.report.triangles, 2);
            decode_mesh(&package.files["mesh-0.obj"])
                .unwrap()
                .vertices
                .len()
        };
        let up = ["0 0 1", "0 0 1", "0 0 1", "-0 0 1", "0 -0 1", "0 0 1"];
        let flat = ["0 0", "1 0", "1 1", "-0 0", "1 1", "0 1"];
        assert_eq!(count(up, flat), 4);
        let edge = ["0 0 1", "0 0 1", "0 0 1", "1 0 0", "1 0 0", "1 0 0"];
        assert_eq!(count(edge, flat), 6);
        let seam = ["0 0", "1 0", "1 1", "0.5 0", "1 1", "0 1"];
        assert_eq!(count(up, seam), 5);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A real-world file outside the repository: AXIOM_FBX_SAMPLE=path.
    #[test]
    fn converts_a_sample_from_the_environment() {
        let Some(path) = std::env::var_os("AXIOM_FBX_SAMPLE") else {
            return;
        };
        let package = convert(Path::new(&path)).unwrap();
        println!("{}", serde_json::to_string_pretty(&package.report).unwrap());
        for (name, bytes) in &package.files {
            println!("{name} {}", bytes.len());
        }
        let out = std::env::temp_dir().join("axiom-fbx-sample");
        let _ = std::fs::remove_dir_all(&out);
        package.write_new(&out).unwrap();
    }
}
