//! Bounded host-side FBX conversion (through ufbx) to the same native
//! package as glTF import: scene hierarchy, OBJ meshes with materials and
//! textures, skins (`.askin`) and animation clips (`.aanim`, baked per
//! node). Units become meters and axes right-handed Y-up, so Mixamo
//! characters and Mixamo "without skin" animation files import directly.
use crate::gltf_import::{
    error, node_paths, reencode_png, skeleton_json, smooth_normals, split_transform, ImportReport,
    Package, MAX_CLIP_KEYS, MAX_MESH, MAX_OUTPUT, MAX_SKIN_JOINTS,
};
use crate::{decode_mesh, import, Manifest, NormalMap, PbrMaterial, MAX_ASSETS, MAX_VERTICES};
use axiom_core::Result;
use axiom_scene::{Document, Node, Scene, MAX_NODES};
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

/// Largest FBX file (characters with embedded textures).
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
    /// Skins waiting for node paths: (file, bone typed ids, inverse binds,
    /// influences).
    skins: Vec<PendingSkin>,
    meshes: usize,
    skinned_vertices: usize,
    warnings: BTreeSet<String>,
    triangles: usize,
    output_bytes: usize,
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
            return Err(error("FBX hierarchy is too deep"));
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
            let candidates = [
                texture.relative_filename.to_string(),
                texture
                    .filename
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            ];
            candidates
                .iter()
                .filter(|name| !name.is_empty())
                .find_map(|name| {
                    let name = name.replace('\\', "/");
                    let path = import::resolve(self.root, Path::new(&name)).ok()?;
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
        if self.meshes >= MAX_ASSETS {
            self.warnings.insert(format!(
                "Only the first {MAX_ASSETS} meshes and material parts were imported."
            ));
            return Ok(None);
        }
        let faces: Vec<u32> = match part {
            Some(part) => part.face_indices.to_vec(),
            None => (0..mesh.faces.len() as u32).collect(),
        };
        let mut corners = vec![0u32; mesh.max_face_triangles * 3];
        // Unique corners keyed by (vertex, normal, uv), in first-use order.
        let mut unique: BTreeMap<(u32, u32, u32), u32> = BTreeMap::new();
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
                let key = (
                    mesh.vertex_indices[corner],
                    if mesh.vertex_normal.exists {
                        mesh.vertex_normal.indices[corner]
                    } else {
                        0
                    },
                    if mesh.vertex_uv.exists {
                        mesh.vertex_uv.indices[corner]
                    } else {
                        0
                    },
                );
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
                let metallic = unit(pbr.metalness.value_vec4.x);
                let roughness = if pbr.roughness.has_value {
                    unit(pbr.roughness.value_vec4.x)
                } else {
                    0.6
                };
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
            skin: skin_file,
            sides: Default::default(),
            blend: Default::default(),
            values: Default::default(),
        };
        let path = format!("material-{index}.json");
        self.insert(
            path.clone(),
            serde_json::to_vec_pretty(&manifest).map_err(|e| error(e.to_string()))?,
        )?;
        Ok(Some(path))
    }

    fn write_skins(&mut self, paths: &BTreeMap<u32, String>) -> Result<usize> {
        let pending = std::mem::take(&mut self.skins);
        let count = pending.len();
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
            if channels.is_empty() {
                continue;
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
                "skeleton": skeleton,
            }))
            .map_err(|e| error(e.to_string()))?;
            self.insert(format!("anim-{index}.aanim"), bytes)?;
            written += 1;
        }
        Ok(written)
    }
}

/// Import a host-selected .fbx file (binary or ASCII).
pub fn convert(source: &Path) -> Result<Package> {
    let source = source.canonicalize().map_err(import::io_error)?;
    let root = source
        .parent()
        .ok_or_else(|| error("missing source directory"))?;
    let bytes = import::read(&source, MAX_FBX)?;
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
            node_depth_limit: MAX_DEPTH as u32,
            ..Default::default()
        },
    )
    .map_err(|problem| {
        error(format!(
            "the FBX file could not be read: {}",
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
        skins: Vec::new(),
        skinned_vertices: 0,
        meshes: 0,
        warnings: BTreeSet::new(),
        triangles: 0,
        output_bytes: 0,
    };
    for node in scene.root_node.children.iter() {
        builder.node(node, None, 1)?;
    }
    if scene
        .meshes
        .iter()
        .any(|mesh| !mesh.blend_deformers.is_empty())
    {
        builder
            .warnings
            .insert("Blend shapes are not imported; meshes use their base shape.".into());
    }
    let paths = node_paths(&builder.document);
    let skins = builder.write_skins(&paths)?;
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let animations = builder.write_animations(&scene, &paths, &stem)?;
    if builder.meshes == 0 && animations == 0 {
        return Err(error("the FBX file has no meshes and no animations"));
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
