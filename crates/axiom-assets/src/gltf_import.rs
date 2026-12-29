//! Bounded host-side static glTF/GLB conversion to native Axiom scene bundles.
use crate::shapes::{MeshShape, MeshShapes, SHAPES_VERSION};
use crate::{
    decode_mesh, decode_texture, import, Asset, Blend, Manifest, MapNames, Mesh, NormalMap,
    PbrMaterial, Sides, Texture, Vertex, MAX_INDICES, MAX_VERTICES,
};
use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform, MAX_NODES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use glam::{EulerRot, Mat4, Vec3};
use gltf::accessor::{DataType, Dimensions};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

pub(crate) const MAX_INPUT: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_OUTPUT: usize = 256 * 1024 * 1024;
pub(crate) const MAX_IMAGE: u64 = 16 * 1024 * 1024;
pub(crate) const MAX_MESH: usize = crate::MAX_MESH_BYTES;

pub(crate) fn error(message: impl Into<String>) -> Error {
    Error(message.into())
}

#[derive(Debug, serde::Serialize)]
pub struct ImportReport {
    pub nodes: usize,
    /// Skinned meshes (`skin-*.askin`) and animation clips (`anim-*.aanim`).
    pub skins: usize,
    /// Vertices of the skinned meshes: the processor moves each of them in
    /// every frame, for every object with the model.
    pub skinned_vertices: usize,
    pub animations: usize,
    pub asset_bundles: usize,
    pub triangles: usize,
    pub warnings: Vec<String>,
}

/// A validated conversion, with generated filenames independent of source names.
pub struct Package {
    pub(crate) files: BTreeMap<String, Vec<u8>>,
    pub report: ImportReport,
}

impl Package {
    /// Output must not exist. Source files are never modified. On I/O failure
    /// a partial new directory may remain; existing output is never overwritten.
    pub fn write_new(&self, directory: &Path) -> Result<()> {
        fs::create_dir(directory).map_err(import::io_error)?;
        for (name, bytes) in &self.files {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(directory.join(name))
                .map_err(import::io_error)?;
            file.write_all(bytes).map_err(import::io_error)?;
        }
        Ok(())
    }
}

fn uri_bytes(root: &Path, uri: &str, limit: u64) -> Result<Vec<u8>> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (header, payload) = data
            .split_once(',')
            .ok_or_else(|| error("invalid data URI"))?;
        if !header.ends_with(";base64") || payload.len() as u64 > limit.div_ceil(3) * 4 {
            return Err(error("only bounded base64 data URIs are supported"));
        }
        let bytes = STANDARD.decode(payload).map_err(|e| error(e.to_string()))?;
        if bytes.len() as u64 > limit {
            return Err(error("data URI exceeds byte limit"));
        }
        return Ok(bytes);
    }
    // URIs are percent-encoded (Blender writes spaces as %20). After
    // decoding: no remote URLs, separators other than '/', drive names,
    // queries or fragments; resolve() then refuses '..' and absolute paths.
    let decoded = percent_decode(uri)?;
    if decoded
        .chars()
        .any(|c| matches!(c, ':' | '\\' | '?' | '#' | '\0'))
    {
        return Err(error(
            "unsupported glTF resource URI; use plain relative paths or GLB",
        ));
    }
    import::read(&import::resolve(root, Path::new(&decoded))?, limit)
}

pub(crate) fn percent_decode(uri: &str) -> Result<String> {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes
                .get(index + 1..index + 3)
                .and_then(|pair| std::str::from_utf8(pair).ok())
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| error("invalid percent-encoding in a glTF URI"))?;
            out.push(hex);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| error("glTF URI is not UTF-8"))
}

/// Read a `.gltf` or `.glb`. What a parser says of a file that was cut off or
/// is none at all helps nobody.
fn open(bytes: &[u8]) -> Result<gltf::Gltf> {
    gltf::Gltf::from_slice(bytes).map_err(|problem| {
        let broken = matches!(
            problem,
            gltf::Error::Binary(_) | gltf::Error::Deserialize(_) | gltf::Error::Io(_)
        );
        error(match broken {
            true => format!("the file is damaged or cut off ({problem})"),
            false => problem.to_string(),
        })
    })
}

fn load_buffers(
    root: &Path,
    document: &gltf::Document,
    mut blob: Option<Vec<u8>>,
) -> Result<Vec<Vec<u8>>> {
    let mut total = 0usize;
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        let declared = buffer.length();
        if declared > MAX_INPUT as usize - total {
            return Err(error("glTF buffers exceed total byte limit"));
        }
        let mut bytes = match buffer.source() {
            gltf::buffer::Source::Bin => {
                blob.take().ok_or_else(|| error("missing GLB BIN chunk"))?
            }
            gltf::buffer::Source::Uri(uri) => {
                uri_bytes(root, uri, (MAX_INPUT as usize - total) as u64).map_err(|problem| {
                    error(format!(
                        "the model's data file is missing or unreadable ({}); copy it \
                         next to the .gltf, or export a single .glb",
                        problem.0
                    ))
                })?
            }
        };
        if bytes.len() < declared {
            return Err(error("truncated glTF buffer"));
        }
        bytes.truncate(declared);
        total += bytes.len();
        buffers.push(bytes);
    }
    for view in document.views() {
        let buffer = &buffers[view.buffer().index()];
        if view
            .offset()
            .checked_add(view.length())
            .is_none_or(|end| end > buffer.len())
        {
            return Err(error("glTF buffer view exceeds buffer"));
        }
    }
    Ok(buffers)
}

fn image_bytes(root: &Path, buffers: &[Vec<u8>], image: gltf::Image<'_>) -> Result<Vec<u8>> {
    match image.source() {
        gltf::image::Source::Uri { uri, .. } => uri_bytes(root, uri, MAX_IMAGE),
        gltf::image::Source::View { view, .. } => {
            if view.length() as u64 > MAX_IMAGE {
                return Err(error("glTF image exceeds byte limit"));
            }
            Ok(
                buffers[view.buffer().index()][view.offset()..view.offset() + view.length()]
                    .to_vec(),
            )
        }
    }
}

/// Convert a glTF local transform without silently discarding scale or shear.
pub fn native_transform(node: &gltf::Node<'_>) -> Result<Transform> {
    let source = Mat4::from_cols_array_2d(&node.transform().matrix());
    if !source.is_finite() || source.determinant() <= 0.0 {
        return Err(error(format!(
            "node {} has a singular or mirrored transform",
            node.index()
        )));
    }
    let (scale, rotation, translation) = source.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let native = Transform {
        translation: translation.to_array(),
        rotation: [x, y, z],
        scale: scale.to_array(),
    };
    let reconstructed = native.matrix()?;
    if source
        .to_cols_array()
        .into_iter()
        .zip(reconstructed.to_cols_array())
        .any(|(a, b)| (a - b).abs() > 1e-4 * a.abs().max(1.0))
    {
        return Err(error(format!(
            "node {} has shear; apply scale in Blender",
            node.index()
        )));
    }
    Ok(native)
}

/// Bounded, root-confined source for native importers. Preserves vertex
/// indices rather than passing through OBJ's vertex remapping.
pub struct GltfSource {
    root: PathBuf,
    document: gltf::Document,
    buffers: Vec<Vec<u8>>,
}

impl GltfSource {
    pub fn open(path: &Path) -> Result<Self> {
        let path = path.canonicalize().map_err(import::io_error)?;
        let root = path
            .parent()
            .ok_or_else(|| error("missing source directory"))?
            .to_path_buf();
        let mut gltf = open(&import::read(&path, MAX_INPUT)?)?;
        if gltf.extensions_required().next().is_some() {
            return Err(error("required glTF extensions are not supported"));
        }
        let buffers = load_buffers(&root, &gltf.document, gltf.blob.take())?;
        for accessor in gltf.accessors() {
            if accessor.sparse().is_some() {
                return Err(error("sparse glTF accessors are not supported"));
            }
            let view = accessor
                .view()
                .ok_or_else(|| error("missing glTF accessor view"))?;
            let stride = view.stride().unwrap_or(accessor.size());
            let end = accessor
                .count()
                .checked_sub(1)
                .and_then(|count| count.checked_mul(stride))
                .and_then(|length| length.checked_add(accessor.size()))
                .and_then(|length| length.checked_add(accessor.offset()));
            if stride < accessor.size() || end.is_none_or(|end| end > view.length()) {
                return Err(error("glTF accessor exceeds buffer view"));
            }
        }
        Ok(Self {
            root,
            document: gltf.document,
            buffers,
        })
    }

    pub fn document(&self) -> &gltf::Document {
        &self.document
    }

    pub fn buffers(&self) -> &[Vec<u8>] {
        &self.buffers
    }

    /// Decode one opaque triangle primitive directly into native buffers.
    /// The caller imports its skin data separately using the same indices.
    pub fn primitive_asset(&self, primitive: gltf::Primitive<'_>) -> Result<Asset> {
        if primitive.mode() != gltf::mesh::Mode::Triangles
            || primitive.morph_targets().next().is_some()
            || primitive
                .attributes()
                .any(|(_, accessor)| accessor.count() > MAX_VERTICES)
            || primitive
                .indices()
                .is_some_and(|accessor| accessor.count() > MAX_INDICES)
        {
            return Err(error("unsupported glTF primitive or geometry limit"));
        }
        let material = primitive.material();
        let pbr = material.pbr_metallic_roughness();
        if material.alpha_mode() != gltf::material::AlphaMode::Opaque
            || material.double_sided()
            || pbr.metallic_roughness_texture().is_some()
            || material.occlusion_texture().is_some()
            || material.emissive_texture().is_some()
        {
            return Err(error("unsupported glTF material for native skin"));
        }
        let base = pbr.base_color_texture();
        let normal = material.normal_texture();
        if base.as_ref().is_some_and(|info| info.tex_coord() != 0)
            || normal.as_ref().is_some_and(|info| info.tex_coord() != 0)
        {
            return Err(error("only TEXCOORD_0 textures are supported"));
        }
        let reader = primitive.reader(|buffer| self.buffers.get(buffer.index()).map(Vec::as_slice));
        let positions: Vec<_> = reader
            .read_positions()
            .ok_or_else(|| error("missing POSITION"))?
            .collect();
        let normals: Vec<_> = reader
            .read_normals()
            .ok_or_else(|| error("missing NORMAL"))?
            .collect();
        let uv: Vec<_> = if let Some(uv) = reader.read_tex_coords(0) {
            uv.into_f32().collect()
        } else if base.is_some() || normal.is_some() {
            return Err(error("textured primitive requires TEXCOORD_0"));
        } else {
            vec![[0.0; 2]; positions.len()]
        };
        let indices: Vec<_> = reader.read_indices().map_or_else(
            || (0..positions.len() as u32).collect(),
            |indices| indices.into_u32().collect(),
        );
        if positions.is_empty()
            || normals.len() != positions.len()
            || uv.len() != positions.len()
            || indices.is_empty()
            || indices.len() > MAX_INDICES
            || !indices.len().is_multiple_of(3)
            || indices
                .iter()
                .any(|&index| index as usize >= positions.len())
            || positions
                .iter()
                .flatten()
                .chain(normals.iter().flatten())
                .chain(uv.iter().flatten())
                .any(|value| !value.is_finite() || value.abs() > 1e6)
            || normals
                .iter()
                .any(|normal| Vec3::from_array(*normal).length_squared() < 1e-8)
        {
            return Err(error("invalid glTF geometry"));
        }
        let mesh = Mesh {
            vertices: positions
                .into_iter()
                .zip(normals)
                .zip(uv)
                .map(|((position, normal), uv)| Vertex {
                    position,
                    normal,
                    uv,
                })
                .collect(),
            indices,
        };
        let texture = if let Some(base) = base {
            decode_texture(&image_bytes(
                &self.root,
                &self.buffers,
                base.texture().source(),
            )?)?
        } else {
            Texture::white()
        };
        let (normal_texture, normal_map) = if let Some(normal) = normal {
            let texture = decode_texture(&image_bytes(
                &self.root,
                &self.buffers,
                normal.texture().source(),
            )?)?;
            let settings = NormalMap {
                texture: "<imported>".into(),
                strength: normal.scale(),
                flip_y: false,
            };
            settings.validate()?;
            (Some(texture), Some(settings))
        } else {
            (None, None)
        };
        let pbr = PbrMaterial {
            metallic: pbr.metallic_factor(),
            roughness: pbr.roughness_factor().max(0.045),
            emissive: material.emissive_factor(),
        };
        pbr.validate()?;
        let tint = material.pbr_metallic_roughness().base_color_factor();
        if tint.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err(error("invalid glTF base color factor"));
        }
        let asset = Asset {
            mesh,
            texture: texture.into(),
            normal_texture: normal_texture.map(Into::into),
            maps: Default::default(),
            material: Manifest {
                mesh: "<imported>".into(),
                texture: "<imported>".into(),
                tint,
                pbr: Some(pbr),
                normal_map,
                maps: Default::default(),
                skin: None,
                shapes: None,
                sides: Default::default(),
                blend: Default::default(),
                cutoff: crate::CUTOFF,
                values: Default::default(),
            },
        };
        asset.validate()?;
        Ok(asset)
    }
}

/// (mesh, primitive, node whose residual is baked in, skin).
type PrimitiveKey = (usize, usize, Option<usize>, Option<usize>);
/// A skin file to write: (file, glTF skin, per-vertex joints and weights).
type PendingSkin = (String, usize, Vec<([u16; 4], [f32; 4])>);

struct Builder<'a> {
    root: &'a Path,
    buffers: Vec<Vec<u8>>,
    files: BTreeMap<String, Vec<u8>>,
    document: Document,
    seen: BTreeSet<usize>,
    /// (mesh, primitive, node whose nonuniform scale is baked in) → path;
    /// `None` primitives map to nothing (skipped).
    primitives: BTreeMap<PrimitiveKey, Option<String>>,
    /// glTF node index → imported node id.
    imported: BTreeMap<usize, u32>,
    /// Names used under each parent: node paths must be unique.
    names: BTreeMap<Option<u32>, BTreeSet<String>>,
    /// Skins waiting for node paths: (file, glTF skin, influences).
    skins: Vec<PendingSkin>,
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

    fn image(&mut self, name: String, source: gltf::Image<'_>) -> Result<String> {
        let bytes = image_bytes(self.root, &self.buffers, source)?;
        let png = reencode_png(&bytes)?;
        self.insert(name.clone(), png)?;
        Ok(name)
    }

    /// [`Self::image`], or a warning (and no texture) when the file is
    /// missing or cannot be decoded.
    /// The file of a further picture of a material, by its UV set. One may be
    /// several maps and belong to several meshes: it is written once.
    fn map(&mut self, picture: Option<(u32, gltf::Image<'_>)>, mapped: bool) -> Option<String> {
        let (set, source) = picture?;
        if set != 0 || !mapped {
            self.warnings
                .insert("Textures on a second UV set (TEXCOORD_1) are not imported.".into());
            return None;
        }
        let name = format!("map-{}.png", source.index());
        match self.files.contains_key(&name) {
            true => Some(name),
            false => self.optional_image(name, source),
        }
    }

    fn optional_image(&mut self, name: String, source: gltf::Image<'_>) -> Option<String> {
        match self.image(name, source) {
            Ok(name) => Some(name),
            Err(problem) => {
                self.warnings
                    .insert(format!("Texture not imported: {}", problem.0));
                None
            }
        }
    }

    fn push_node(
        &mut self,
        name: String,
        parent: Option<u32>,
        transform: Transform,
        asset: Option<String>,
    ) -> Result<u32> {
        if self.document.nodes.len() >= MAX_NODES {
            return Err(error("converted scene exceeds node limit"));
        }
        let id = self.document.nodes.len() as u32 + 1;
        // Bones are found by path ("Armature/Hips"), so names under one
        // parent are made unique and never contain '/'.
        let base: String = name.replace('/', "_").chars().take(120).collect();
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

    /// `carry` is the part of the parent's transform a native transform
    /// cannot hold (nonuniform scale, shear, mirroring); it is applied to
    /// this node and baked into its meshes when it cannot be passed on.
    fn node(
        &mut self,
        node: gltf::Node<'_>,
        parent: Option<u32>,
        depth: usize,
        carry: Mat4,
    ) -> Result<()> {
        if depth > 32 || !self.seen.insert(node.index()) {
            return Err(error(
                "glTF node graph exceeds depth limit or repeats a node",
            ));
        }
        if node.camera().is_some() {
            self.warnings
                .insert("Source cameras are not imported.".into());
        }
        let name = node
            .name()
            .filter(|name| !name.trim().is_empty())
            .map_or_else(
                || format!("Node {}", node.index()),
                |name| name.chars().take(128).collect(),
            );
        let local = carry * Mat4::from_cols_array_2d(&node.transform().matrix());
        if !local.is_finite() || local.determinant().abs() < 1e-12 {
            self.warnings
                .insert("Nodes with a degenerate (zero-scale) transform are skipped.".into());
            return Ok(());
        }
        let (transform, residual) = split_transform(&local)?;
        if residual.is_some() {
            self.warnings.insert(
                "Nonuniform scale, shear or mirroring was baked into mesh vertices.".into(),
            );
        }
        let mut assets = Vec::new();
        // A skinned mesh is posed by its bones; its node transform and any
        // residual are not part of its vertices.
        let skin = node.skin().map(|skin| skin.index());
        let bake = if skin.is_some() { None } else { residual };
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let key = (
                    mesh.index(),
                    primitive.index(),
                    bake.map(|_| node.index()),
                    skin,
                );
                let path = if let Some(path) = self.primitives.get(&key) {
                    path.clone()
                } else {
                    let named = shape_names(&mesh);
                    let at = self.primitives.len();
                    let converted = self.primitive(primitive, at, bake, (skin, &named))?;
                    self.primitives.insert(key, converted.clone());
                    converted
                };
                assets.extend(path);
            }
        }
        let single = if assets.len() == 1 {
            assets.pop()
        } else {
            None
        };
        let id = self.push_node(name, parent, transform, single)?;
        self.imported.insert(node.index(), id);
        for (index, asset) in assets.into_iter().enumerate() {
            self.push_node(
                format!("Primitive {}", index + 1),
                Some(id),
                Transform::default(),
                Some(asset),
            )?;
        }
        let carry = residual.unwrap_or(Mat4::IDENTITY);
        for child in node.children() {
            self.node(child, Some(id), depth + 1, carry)?;
        }
        Ok(())
    }

    /// Convert one primitive, with `bake` (a residual node transform)
    /// applied to its vertices. Points and lines are skipped (`None`).
    /// With `skin`, its bone influences are kept for a skin file.
    fn primitive<'a>(
        &mut self,
        primitive: gltf::Primitive<'a>,
        index: usize,
        bake: Option<Mat4>,
        (skin, named): (Option<usize>, &[(String, f32)]),
    ) -> Result<Option<String>> {
        use gltf::mesh::Mode;
        let mode = primitive.mode();
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            self.warnings
                .insert("Point and line primitives are not imported.".into());
            return Ok(None);
        }
        for (_, accessor) in primitive.attributes() {
            if accessor.count() > MAX_VERTICES || accessor.sparse().is_some() {
                return Err(error("vertex accessor exceeds limits or is sparse"));
            }
        }
        if primitive
            .indices()
            .is_some_and(|a| a.count() > MAX_INDICES || a.sparse().is_some())
        {
            return Err(error("index accessor exceeds limits or is sparse"));
        }
        if primitive.get(&gltf::Semantic::Colors(0)).is_some() {
            self.warnings
                .insert("Vertex colors are not imported.".into());
        }
        if primitive.get(&gltf::Semantic::Tangents).is_some() {
            self.warnings
                .insert("Tangents use Axiom derivative frames instead of source tangents.".into());
        }
        let material = primitive.material();
        let sides = match material.double_sided() {
            true => Sides::Both,
            false => Sides::Front,
        };
        let blend = match material.alpha_mode() {
            gltf::material::AlphaMode::Opaque => Blend::Opaque,
            gltf::material::AlphaMode::Mask => Blend::Cutout,
            gltf::material::AlphaMode::Blend => Blend::Alpha,
        };
        let cutoff = material.alpha_cutoff().unwrap_or(crate::CUTOFF);
        let cutoff = if cutoff.is_finite() {
            cutoff.clamp(0.0, 1.0)
        } else {
            crate::CUTOFF
        };
        let pbr = material.pbr_metallic_roughness();
        let mut base = pbr.base_color_texture();
        let mut normal = material.normal_texture();
        if base.as_ref().is_some_and(|t| t.tex_coord() != 0)
            || normal.as_ref().is_some_and(|t| t.tex_coord() != 0)
        {
            self.warnings
                .insert("Textures on a second UV set (TEXCOORD_1) are not imported.".into());
            base = base.filter(|t| t.tex_coord() == 0);
            normal = normal.filter(|t| t.tex_coord() == 0);
        }
        let reader = primitive.reader(|buffer| self.buffers.get(buffer.index()).map(Vec::as_slice));
        let positions: Vec<_> = reader
            .read_positions()
            .ok_or_else(|| error("missing POSITION"))?
            .collect();
        let mapped = reader.read_tex_coords(0).is_some();
        let uv: Vec<_> = if let Some(uv) = reader.read_tex_coords(0) {
            uv.into_f32().collect()
        } else {
            if base.is_some() || normal.is_some() {
                self.warnings
                    .insert("Textures of primitives without UVs are not imported.".into());
                base = None;
                normal = None;
            }
            vec![[0.0; 2]; positions.len()]
        };
        let raw: Vec<u32> = reader.read_indices().map_or_else(
            || (0..positions.len() as u32).collect(),
            |i| i.into_u32().collect(),
        );
        let mut indices = triangle_list(mode, &raw);
        let normals: Vec<[f32; 3]> = match reader.read_normals() {
            Some(normals) => normals.collect(),
            None => {
                self.warnings
                    .insert("Missing vertex normals were computed (smooth).".into());
                smooth_normals(&positions, &indices)
            }
        };
        let (mut positions, mut normals) = (positions, normals);
        if let Some(bake) = bake {
            let normal_matrix = bake.inverse().transpose();
            for position in &mut positions {
                *position = bake
                    .transform_point3(Vec3::from_array(*position))
                    .to_array();
            }
            for normal in &mut normals {
                let turned = normal_matrix
                    .transform_vector3(Vec3::from_array(*normal))
                    .normalize_or_zero();
                *normal = if turned == Vec3::ZERO {
                    [0.0, 1.0, 0.0]
                } else {
                    turned.to_array()
                };
            }
            // Mirroring flips winding.
            if bake.determinant() < 0.0 {
                for triangle in indices.as_chunks_mut::<3>().0 {
                    triangle.swap(1, 2);
                }
            }
        }
        // Degenerate source normals get a usable direction.
        for normal in &mut normals {
            if Vec3::from_array(*normal).length_squared() < 1e-8 {
                *normal = [0.0, 1.0, 0.0];
            }
        }
        if positions.is_empty()
            || normals.len() != positions.len()
            || uv.len() != positions.len()
            || indices.is_empty()
            || indices.len() > MAX_INDICES
            || !indices.len().is_multiple_of(3)
            || indices.iter().any(|&i| i as usize >= positions.len())
        {
            return Err(error("invalid glTF primitive attributes or indices"));
        }
        if positions
            .iter()
            .flatten()
            .chain(normals.iter().flatten())
            .chain(uv.iter().flatten())
            .any(|v| !v.is_finite() || v.abs() > 1e6)
        {
            return Err(error("invalid glTF vertex data"));
        }
        // Influences in the order the native mesh will have its vertices:
        // first use in the index list (unused vertices are dropped).
        let bones_valid = shaped(
            primitive.get(&gltf::Semantic::Joints(0)),
            Dimensions::Vec4,
            &[DataType::U8, DataType::U16],
        ) && shaped(
            primitive.get(&gltf::Semantic::Weights(0)),
            Dimensions::Vec4,
            &[DataType::F32, DataType::U8, DataType::U16],
        );
        let influences = match skin {
            Some(_) if !bones_valid => {
                self.warnings
                    .insert("Skinned primitives with malformed bone data are static.".into());
                None
            }
            Some(_) => match (reader.read_joints(0), reader.read_weights(0)) {
                (Some(joints), Some(weights)) => {
                    let joints: Vec<[u16; 4]> = joints.into_u16().collect();
                    let weights: Vec<[f32; 4]> = weights.into_f32().collect();
                    if joints.len() == positions.len() && weights.len() == positions.len() {
                        let mut seen = vec![false; positions.len()];
                        let mut order = Vec::new();
                        for &vertex in &indices {
                            let vertex = vertex as usize;
                            if !seen[vertex] {
                                seen[vertex] = true;
                                order.push((joints[vertex], weights[vertex]));
                            }
                        }
                        Some(order)
                    } else {
                        self.warnings.insert(
                            "Skinned primitives with mismatched bone data are static.".into(),
                        );
                        None
                    }
                }
                _ => {
                    self.warnings
                        .insert("Skinned primitives without JOINTS_0/WEIGHTS_0 are static.".into());
                    None
                }
            },
            None => None,
        };
        let shapes = self.shapes(&primitive, named, positions.len(), &indices, bake);
        // Native OBJ importer flips V; invert here to preserve glTF's UV origin.
        let mut obj = String::new();
        for [x, y, z] in positions {
            writeln!(obj, "v {x} {y} {z}").expect("String write");
        }
        for [x, y] in uv {
            writeln!(obj, "vt {x} {}", 1.0 - y).expect("String write");
        }
        for [x, y, z] in normals {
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
        let mesh = format!("mesh-{index}.obj");
        self.insert(mesh.clone(), obj.into_bytes())?;
        self.triangles += indices.len() / 3;
        // A missing or unreadable texture is reported, not fatal.
        let base = match base {
            Some(base) => self.optional_image(format!("base-{index}.png"), base.texture().source()),
            None => None,
        };
        let texture = match base {
            Some(name) => name,
            None => {
                let white = "white.ppm".to_string();
                if !self.files.contains_key(&white) {
                    self.insert(white.clone(), b"P3\n1 1\n255\n255 255 255\n".to_vec())?;
                }
                white
            }
        };
        let normal_texture = match normal.as_ref() {
            Some(normal) => {
                self.optional_image(format!("normal-{index}.png"), normal.texture().source())
            }
            None => None,
        };
        let normal_map = match (normal, normal_texture) {
            (Some(normal), Some(texture)) => {
                let settings = NormalMap {
                    texture,
                    strength: normal.scale(),
                    flip_y: false,
                };
                settings.validate()?;
                Some(settings)
            }
            _ => None,
        };
        let info = |own: gltf::texture::Info<'a>| (own.tex_coord(), own.texture().source());
        let both = self.map(pbr.metallic_roughness_texture().map(info), mapped);
        let occlusion = material.occlusion_texture();
        let occlusion = occlusion.map(|own| (own.tex_coord(), own.texture().source()));
        let maps = MapNames {
            metallic: both.clone(),
            roughness: both,
            emissive: self.map(material.emissive_texture().map(info), mapped),
            occlusion: self.map(occlusion, mapped),
        };
        let roughness = pbr.roughness_factor();
        if roughness < 0.045 {
            self.warnings
                .insert("Roughness below 0.045 clamped to Axiom minimum.".into());
        }
        let unit = |value: f32| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let pbr_values = PbrMaterial {
            metallic: unit(pbr.metallic_factor()),
            roughness: unit(roughness).max(0.045),
            emissive: material.emissive_factor().map(unit),
        };
        pbr_values.validate()?;
        let tint = pbr.base_color_factor().map(|value| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                1.0
            }
        });
        let skin_file = match (skin, influences) {
            (Some(skin), Some(influences)) => {
                let file = format!("skin-{index}.askin");
                self.skins.push((file.clone(), skin, influences));
                Some(file)
            }
            _ => None,
        };
        let shapes_file = self.write_shapes(index, shapes)?;
        let manifest = Manifest {
            mesh,
            texture,
            tint,
            shapes: shapes_file,
            pbr: Some(pbr_values),
            normal_map,
            maps,
            skin: skin_file,
            sides,
            blend,
            cutoff,
            values: Default::default(),
        };
        let path = format!("material-{index}.json");
        self.insert(
            path.clone(),
            serde_json::to_vec_pretty(&manifest).map_err(|e| error(e.to_string()))?,
        )?;
        Ok(Some(path))
    }
}

/// Whether the reader can take the ways of a shape from an accessor; most
/// exporters write only the vertices that move (sparse).
fn shape_accessor(accessor: &gltf::Accessor<'_>) -> bool {
    let within = |view: gltf::buffer::View<'_>, offset: usize, count: usize, size: usize| {
        let stride = view.stride().unwrap_or(size);
        let last = count
            .checked_sub(1)
            .and_then(|last| last.checked_mul(stride));
        let end = last.and_then(|last| last.checked_add(offset + size));
        stride >= size && end.is_some_and(|end| end <= view.length())
    };
    let sparse = accessor.sparse().is_none_or(|sparse| {
        use gltf::accessor::sparse::IndexType;
        let (indices, values, count) = (sparse.indices(), sparse.values(), sparse.count());
        let size = match indices.index_type() {
            IndexType::U8 => 1,
            IndexType::U16 => 2,
            IndexType::U32 => 4,
        };
        count <= accessor.count()
            && within(indices.view(), indices.offset(), count, size)
            && within(values.view(), values.offset(), count, 12)
    });
    let base = accessor
        .view()
        .is_none_or(|view| within(view, accessor.offset(), accessor.count(), 12));
    accessor.dimensions() == Dimensions::Vec3
        && accessor.data_type() == DataType::F32
        && accessor.count() <= MAX_VERTICES
        && sparse
        && base
}

/// The names of the shapes of a mesh and how much of each it has at first.
fn shape_names(mesh: &gltf::Mesh<'_>) -> Vec<(String, f32)> {
    let extras = mesh.extras().as_ref();
    let extras = extras.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.get()).ok());
    let named = extras.as_ref().map(|extras| &extras["targetNames"]);
    let named = named.and_then(|named| named.as_array()).cloned();
    let named = named.unwrap_or_default();
    let count = mesh.primitives().map(|own| own.morph_targets().count());
    let weights = mesh.weights().unwrap_or_default();
    let mut names: Vec<(String, f32)> = Vec::new();
    for at in 0..count.max().unwrap_or(0) {
        let own = named.get(at).and_then(|name| name.as_str()).unwrap_or("");
        let weight = weights.get(at).copied().filter(|weight| weight.is_finite());
        names.push((
            unique_name(own, at, |name| names.iter().any(|(own, _)| own == name)),
            weight.unwrap_or(0.0),
        ));
    }
    names
}

/// A name of a shape nobody has yet.
pub(crate) fn unique_name(name: &str, at: usize, taken: impl Fn(&str) -> bool) -> String {
    let base: String = match name.trim() {
        "" => format!("Shape {}", at + 1),
        name => name.chars().take(100).collect(),
    };
    let more = (2..).map(|copy| format!("{base} ({copy})"));
    let mut names = std::iter::once(base.clone()).chain(more);
    names.find(|name| !taken(name)).unwrap_or(base)
}

impl Builder<'_> {
    /// The shapes of a primitive, by the vertices the native mesh will have.
    fn shapes(
        &mut self,
        primitive: &gltf::Primitive<'_>,
        named: &[(String, f32)],
        count: usize,
        indices: &[u32],
        bake: Option<Mat4>,
    ) -> Vec<MeshShape> {
        let vectors = |accessor: Option<gltf::Accessor<'_>>| {
            let whole = accessor.as_ref().is_none_or(|own| own.count() == count);
            whole && accessor.is_none_or(|own| shape_accessor(&own))
        };
        let mut targets = primitive.morph_targets();
        if !targets.all(|own| vectors(own.positions()) && vectors(own.normals())) {
            self.warnings
                .insert("Malformed morph targets were skipped.".into());
            return Vec::new();
        }
        let mut place = vec![u32::MAX; count];
        let mut next = 0;
        for vertex in indices {
            let place = &mut place[*vertex as usize];
            if *place == u32::MAX {
                *place = next;
                next += 1;
            }
        }
        let bake = bake.unwrap_or(Mat4::IDENTITY);
        let turn = bake.inverse().transpose();
        let reader = primitive.reader(|buffer| self.buffers.get(buffer.index()).map(Vec::as_slice));
        let targets = reader.read_morph_targets().zip(named);
        targets
            .map(|((positions, normals, _), (name, weight))| {
                let mut shape = MeshShape {
                    name: name.clone(),
                    weight: *weight,
                    vertices: Vec::new(),
                    positions: Vec::new(),
                    normals: Vec::new(),
                };
                let positions = positions.map(|own| own.collect::<Vec<_>>());
                let normals = normals.map(|own| own.collect::<Vec<_>>());
                for (vertex, place) in place.iter().enumerate() {
                    let of = |list: &Option<Vec<[f32; 3]>>| {
                        let value = list.as_ref().and_then(|list| list.get(vertex));
                        value.map_or(Vec3::ZERO, |value| Vec3::from_array(*value))
                    };
                    let (by, bent) = (of(&positions), of(&normals));
                    let still = by.length_squared() < 1e-14 && bent.length_squared() < 1e-10;
                    if *place == u32::MAX || still || !by.is_finite() || !bent.is_finite() {
                        continue;
                    }
                    shape.vertices.push(*place);
                    shape.positions.push(bake.transform_vector3(by).to_array());
                    if normals.is_some() {
                        shape.normals.push(turn.transform_vector3(bent).to_array());
                    }
                }
                shape
            })
            .collect()
    }

    fn write_shapes(&mut self, index: usize, shapes: Vec<MeshShape>) -> Result<Option<String>> {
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
}

/// Decode an image with the native dimension/allocation limits and
/// re-encode it as PNG.
pub(crate) fn reencode_png(bytes: &[u8]) -> Result<Vec<u8>> {
    let texture = decode_texture(bytes)?;
    let mut png = Vec::new();
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &texture.rgba,
            texture.width,
            texture.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| error(e.to_string()))?;
    if png.len() as u64 > MAX_IMAGE {
        return Err(error("converted image exceeds native byte limit"));
    }
    Ok(png)
}

/// A native transform (per-axis scale) for `local`, and the remainder it
/// cannot hold — shear or mirroring — to bake into meshes (`None` when
/// exact).
pub(crate) fn split_transform(local: &Mat4) -> Result<(Transform, Option<Mat4>)> {
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let uniform = Transform {
        translation: translation.to_array(),
        rotation: [x, y, z],
        scale: scale.to_array(),
    };
    if scale.min_element() > 0.0 {
        if let Ok(matrix) = uniform.matrix() {
            let exact = local
                .to_cols_array()
                .into_iter()
                .zip(matrix.to_cols_array())
                .all(|(a, b)| (a - b).abs() <= 1e-4 * a.abs().max(1.0));
            if exact {
                return Ok((uniform, None));
            }
        }
    }
    let native = Transform {
        scale: [1.0; 3],
        ..uniform
    };
    let residual = native.matrix()?.inverse() * *local;
    Ok((native, Some(residual)))
}

/// Triangle list indices for triangle lists, strips and fans.
fn triangle_list(mode: gltf::mesh::Mode, raw: &[u32]) -> Vec<u32> {
    use gltf::mesh::Mode;
    match mode {
        Mode::TriangleStrip => (2..raw.len())
            .flat_map(|i| {
                if i % 2 == 0 {
                    [raw[i - 2], raw[i - 1], raw[i]]
                } else {
                    [raw[i - 1], raw[i - 2], raw[i]]
                }
            })
            .collect(),
        Mode::TriangleFan => (2..raw.len())
            .flat_map(|i| [raw[0], raw[i - 1], raw[i]])
            .collect(),
        _ => raw.to_vec(),
    }
}

/// Area-weighted vertex normals for meshes exported without them.
pub(crate) fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| i as usize);
        if a.max(b).max(c) >= positions.len() {
            continue;
        }
        let [pa, pb, pc] = [a, b, c].map(|i| Vec3::from_array(positions[i]));
        let face = (pb - pa).cross(pc - pa);
        for i in [a, b, c] {
            normals[i] += face;
        }
    }
    normals
        .into_iter()
        .map(|normal| normal.try_normalize().unwrap_or(Vec3::Y).to_array())
        .collect()
}

/// The objects made of one node with a mesh: itself, or its parts.
pub(crate) fn shape_objects(document: &Document, id: u32) -> Vec<u32> {
    let own = |node: &&axiom_scene::Node| {
        node.asset.is_some() && (node.id == id || node.parent == Some(id))
    };
    document
        .nodes
        .iter()
        .filter(own)
        .map(|node| node.id)
        .collect()
}

/// Weights of a shape over time as channels of a clip, for each object that
/// has it.
pub(crate) fn shape_channel(
    values: &mut Vec<serde_json::Value>,
    paths: &[&String],
    shape: &str,
    step: bool,
    (times, weights): (&[f32], &[f32]),
) {
    let (mut kept, mut keys) = (Vec::<f32>::new(), Vec::new());
    for (time, weight) in times.iter().zip(weights) {
        let time = time.max(0.0);
        let sound = time.is_finite() && weight.is_finite() && weight.abs() <= 1e3;
        if sound && kept.last().is_none_or(|last| time > *last) {
            kept.push(time);
            keys.push([*weight, 0.0, 0.0, 0.0]);
        }
    }
    if keys.is_empty() {
        return;
    }
    for path in paths {
        values.push(serde_json::json!({
            "path": path,
            "property": {"shape": shape},
            "interpolation": if step { "step" } else { "linear" },
            "times": kept,
            "values": keys,
        }));
    }
}

/// Path of every imported node from the model root ("Armature/Hips").
pub(crate) fn node_paths(document: &Document) -> BTreeMap<u32, String> {
    let mut paths: BTreeMap<u32, String> = BTreeMap::new();
    // Parents are pushed before their children.
    for node in &document.nodes {
        let path = match node.parent.and_then(|parent| paths.get(&parent)) {
            Some(parent) => format!("{parent}/{}", node.name),
            None => node.name.clone(),
        };
        paths.insert(node.id, path);
    }
    paths
}

/// The imported hierarchy's rest pose for clip files (`skeleton`): parents
/// first, as a scene document lists them.
pub(crate) fn skeleton_json(document: &Document) -> Vec<serde_json::Value> {
    let paths = node_paths(document);
    let index: BTreeMap<u32, usize> = document
        .nodes
        .iter()
        .enumerate()
        .map(|(position, node)| (node.id, position))
        .collect();
    document
        .nodes
        .iter()
        .map(|node| {
            let (scale, rotation, translation) = node
                .transform
                .matrix()
                .unwrap_or(Mat4::IDENTITY)
                .to_scale_rotation_translation();
            let mut bone = serde_json::json!({
                "path": paths.get(&node.id).cloned().unwrap_or_default(),
                "translation": translation.to_array(),
                "rotation": rotation.to_array(),
                "scale": scale.to_array(),
            });
            if let Some(parent) = node.parent.and_then(|parent| index.get(&parent)) {
                bone["parent"] = serde_json::json!(parent);
            }
            bone
        })
        .collect()
}

/// An accessor of the given shape and one of the component types, without
/// sparse storage (the glTF reader panics on mismatches).
fn shaped(
    accessor: Option<gltf::Accessor<'_>>,
    dimensions: gltf::accessor::Dimensions,
    types: &[gltf::accessor::DataType],
) -> bool {
    accessor.is_some_and(|accessor| {
        accessor.dimensions() == dimensions
            && types.contains(&accessor.data_type())
            && accessor.sparse().is_none()
            && accessor.count() <= MAX_VERTICES * 4
    })
}

/// Most bones in one skin and keys in one clip (see `axiom_animation::model`).
pub(crate) const MAX_SKIN_JOINTS: usize = 256;
pub(crate) const MAX_CLIP_KEYS: usize = 400_000;

/// Write the `.askin` files of skinned primitives: joint paths, inverse
/// bind matrices and per-vertex influences. Returns how many were written.
fn write_skins(
    builder: &mut Builder<'_>,
    gltf: &gltf::Document,
    paths: &BTreeMap<u32, String>,
) -> Result<usize> {
    let pending = std::mem::take(&mut builder.skins);
    let count = pending.len();
    builder.skinned_vertices = pending.iter().map(|(_, _, skin)| skin.len()).sum();
    for (file, index, influences) in pending {
        let skin = gltf
            .skins()
            .nth(index)
            .ok_or_else(|| error("missing glTF skin"))?;
        let mut joints: Vec<Option<String>> = skin
            .joints()
            .map(|joint| {
                builder
                    .imported
                    .get(&joint.index())
                    .and_then(|id| paths.get(id))
                    .cloned()
            })
            .collect();
        if joints.is_empty() || joints.len() > MAX_SKIN_JOINTS {
            return Err(error(format!(
                "a skin needs 1..{MAX_SKIN_JOINTS} bones; this one has {}",
                joints.len()
            )));
        }
        // A bone that was not imported (zero scale) follows the first one.
        let fallback = joints
            .iter()
            .flatten()
            .next()
            .cloned()
            .ok_or_else(|| error("none of the skin's bones were imported"))?;
        if joints.iter().any(Option::is_none) {
            builder
                .warnings
                .insert("Some skin bones were not imported and follow another bone.".into());
        }
        let joints: Vec<String> = joints
            .iter_mut()
            .map(|joint| joint.take().unwrap_or_else(|| fallback.clone()))
            .collect();
        if skin
            .inverse_bind_matrices()
            .is_some_and(|accessor| !shaped(Some(accessor), Dimensions::Mat4, &[DataType::F32]))
        {
            return Err(error("invalid skin inverse bind matrices"));
        }
        let reader = skin.reader(|buffer| builder.buffers.get(buffer.index()).map(Vec::as_slice));
        let inverse_binds: Vec<[f32; 16]> = match reader.read_inverse_bind_matrices() {
            Some(matrices) => matrices
                .map(|matrix| Mat4::from_cols_array_2d(&matrix).to_cols_array())
                .collect(),
            None => vec![Mat4::IDENTITY.to_cols_array(); joints.len()],
        };
        if inverse_binds.len() != joints.len()
            || inverse_binds
                .iter()
                .flatten()
                .any(|value| !value.is_finite())
        {
            return Err(error("invalid skin inverse bind matrices"));
        }
        let influences: Vec<serde_json::Value> = influences
            .into_iter()
            .map(|(bones, mut weights)| {
                for (bone, weight) in bones.iter().zip(&mut weights) {
                    if usize::from(*bone) >= joints.len() || !weight.is_finite() || *weight < 0.0 {
                        *weight = 0.0;
                    }
                }
                serde_json::json!({"joints": bones, "weights": weights})
            })
            .collect();
        let bytes = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "joints": joints,
            "inverse_binds": inverse_binds,
            "influences": influences,
        }))
        .map_err(|e| error(e.to_string()))?;
        builder.insert(file, bytes)?;
    }
    Ok(count)
}

/// Write each glTF animation as `anim-{n}.aanim`: per-node translation,
/// rotation and scale channels addressed by node path. Returns the count.
fn write_animations(
    builder: &mut Builder<'_>,
    gltf: &gltf::Document,
    paths: &BTreeMap<u32, String>,
) -> Result<usize> {
    use gltf::animation::{util::ReadOutputs, Interpolation};
    let skeleton = skeleton_json(&builder.document);
    let mut names = BTreeSet::new();
    let mut written = 0;
    for (index, animation) in gltf.animations().enumerate() {
        let base: String = animation
            .name()
            .filter(|name| !name.trim().is_empty())
            .map_or_else(
                || format!("Animation {}", index + 1),
                |name| name.chars().take(100).collect(),
            );
        let mut name = base.clone();
        let mut copy = 2;
        while !names.insert(name.clone()) {
            name = format!("{base} ({copy})");
            copy += 1;
        }
        let mut channels = Vec::new();
        let mut values = Vec::new();
        let mut duration = 0.0f32;
        let mut keys = 0usize;
        for channel in animation.channels() {
            let Some(path) = builder
                .imported
                .get(&channel.target().node().index())
                .and_then(|id| paths.get(id))
            else {
                continue;
            };
            // The reader panics on mismatched accessor shapes.
            let sampler = channel.sampler();
            let output = match channel.target().property() {
                gltf::animation::Property::Translation | gltf::animation::Property::Scale => {
                    shaped(Some(sampler.output()), Dimensions::Vec3, &[DataType::F32])
                }
                gltf::animation::Property::Rotation => shaped(
                    Some(sampler.output()),
                    Dimensions::Vec4,
                    &[
                        DataType::F32,
                        DataType::I8,
                        DataType::U8,
                        DataType::I16,
                        DataType::U16,
                    ],
                ),
                gltf::animation::Property::MorphTargetWeights => true,
            };
            if !output || !shaped(Some(sampler.input()), Dimensions::Scalar, &[DataType::F32]) {
                builder
                    .warnings
                    .insert("Malformed animation channels were skipped.".into());
                continue;
            }
            let reader =
                channel.reader(|buffer| builder.buffers.get(buffer.index()).map(Vec::as_slice));
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            let (property, turned): (&str, Vec<[f32; 4]>) = match reader.read_outputs() {
                Some(ReadOutputs::Translations(values)) => (
                    "translation",
                    values.map(|[x, y, z]| [x, y, z, 0.0]).collect(),
                ),
                Some(ReadOutputs::Rotations(values)) => ("rotation", values.into_f32().collect()),
                Some(ReadOutputs::Scales(values)) => {
                    ("scale", values.map(|[x, y, z]| [x, y, z, 0.0]).collect())
                }
                Some(ReadOutputs::MorphTargetWeights(weights)) => {
                    let node = channel.target().node();
                    let names = node.mesh().map(|mesh| shape_names(&mesh));
                    let names = names.unwrap_or_default();
                    let cubic = channel.sampler().interpolation() == Interpolation::CubicSpline;
                    let weights: Vec<f32> = weights.into_f32().collect();
                    let all = if cubic { names.len() * 3 } else { names.len() };
                    if names.is_empty() || weights.len() != times.len() * all {
                        builder
                            .warnings
                            .insert("Malformed animation channels were skipped.".into());
                        continue;
                    }
                    let skip = if cubic { names.len() } else { 0 };
                    let at = |key: usize, shape: usize| weights[key * all + skip + shape];
                    let keys_of = names.iter().enumerate().map(|(shape, (name, _))| {
                        let keys = (0..times.len()).map(|key| at(key, shape)).collect();
                        (name.clone(), keys)
                    });
                    let step = channel.sampler().interpolation() == Interpolation::Step;
                    let objects = shape_objects(&builder.document, builder.imported[&node.index()]);
                    let paths = objects.iter().filter_map(|id| paths.get(id));
                    let paths: Vec<&String> = paths.collect();
                    for (name, keys) in keys_of.collect::<Vec<(String, Vec<f32>)>>() {
                        shape_channel(&mut values, &paths, &name, step, (&times, &keys));
                    }
                    duration = times.iter().copied().fold(duration, f32::max);
                    continue;
                }
                None => continue,
            };
            let interpolation = channel.sampler().interpolation();
            // Cubic splines store (in-tangent, value, out-tangent) per key;
            // the values are kept and interpolated linearly.
            let turned: Vec<[f32; 4]> = if interpolation == Interpolation::CubicSpline {
                turned.as_chunks::<3>().0.iter().map(|key| key[1]).collect()
            } else {
                turned
            };
            if turned.len() != times.len() {
                builder
                    .warnings
                    .insert("Malformed animation channels were skipped.".into());
                continue;
            }
            let (mut kept_times, mut kept_values) = (Vec::new(), Vec::new());
            for (time, value) in times.into_iter().zip(turned) {
                if !time.is_finite() {
                    continue;
                }
                let time = time.max(0.0);
                if value.iter().any(|v| !v.is_finite() || v.abs() > 1e6)
                    || (property == "rotation" && value.iter().map(|v| v * v).sum::<f32>() < 1e-8)
                    || kept_times.last().is_some_and(|last| time <= *last)
                {
                    continue;
                }
                kept_times.push(time);
                kept_values.push(value);
            }
            let Some(&last) = kept_times.last() else {
                continue;
            };
            duration = duration.max(last);
            keys += kept_times.len();
            channels.push(serde_json::json!({
                "path": path,
                "property": property,
                "interpolation": if interpolation == Interpolation::Step { "step" } else { "linear" },
                "times": kept_times,
                "values": kept_values,
            }));
        }
        if channels.is_empty() && values.is_empty() {
            builder.warnings.insert(format!(
                "Animation \"{name}\" has no usable channels and was skipped."
            ));
            continue;
        }
        if keys > MAX_CLIP_KEYS || duration > 3600.0 {
            builder.warnings.insert(format!(
                "Animation \"{name}\" is too long ({keys} keys) and was skipped."
            ));
            continue;
        }
        let bytes = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "name": name,
            "duration": duration,
            "channels": channels,
            "values": values,
            "skeleton": skeleton,
        }))
        .map_err(|e| error(e.to_string()))?;
        builder.insert(format!("anim-{index}.aanim"), bytes)?;
        written += 1;
    }
    Ok(written)
}

/// Import the default (or first) scene from a host-selected .gltf or .glb file.
/// All external resources must resolve inside its parent directory.
pub fn convert(source: &Path) -> Result<Package> {
    let source = source.canonicalize().map_err(import::io_error)?;
    let root = source
        .parent()
        .ok_or_else(|| error("missing source directory"))?;
    let mut gltf = open(&import::read(&source, MAX_INPUT)?)?;
    let required: Vec<&str> = gltf.extensions_required().collect();
    if !required.is_empty() {
        return Err(error(format!(
            "the file requires glTF extensions that are not supported: {} \
             (re-export without compression, e.g. from Blender)",
            required.join(", ")
        )));
    }
    let warnings = BTreeSet::new();
    let blob = gltf.blob.take();
    let buffers = load_buffers(root, &gltf.document, blob)?;
    let scene = gltf
        .default_scene()
        .or_else(|| gltf.scenes().next())
        .ok_or_else(|| error("glTF has no scene"))?;
    let mut builder = Builder {
        root,
        buffers,
        files: BTreeMap::new(),
        document: Document::default(),
        seen: BTreeSet::new(),
        primitives: BTreeMap::new(),
        imported: BTreeMap::new(),
        names: BTreeMap::new(),
        skins: Vec::new(),
        skinned_vertices: 0,
        warnings,
        triangles: 0,
        output_bytes: 0,
    };
    for extension in gltf.extensions_used() {
        builder
            .warnings
            .insert(format!("Optional glTF extension ignored: {extension}"));
    }
    for node in scene.nodes() {
        builder.node(node, None, 1, Mat4::IDENTITY)?;
    }
    let paths = node_paths(&builder.document);
    let skins = write_skins(&mut builder, &gltf, &paths)?;
    let animations = write_animations(&mut builder, &gltf, &paths)?;
    // Animation-only files (Mixamo "without skin") import as clips.
    if builder.primitives.values().flatten().next().is_none() && animations == 0 {
        return Err(error(
            "the glTF scene has no supported meshes and no animations",
        ));
    }
    let scene = Scene::new(std::mem::take(&mut builder.document))?;
    let nodes = scene.document().nodes.len();
    let bytes = scene.to_json()?;
    Scene::from_json(&bytes)?;
    builder.insert("scene.json".into(), bytes)?;
    Ok(Package {
        report: ImportReport {
            nodes,
            skins,
            skinned_vertices: builder.skinned_vertices,
            animations,
            asset_bundles: builder.primitives.values().flatten().count(),
            triangles: builder.triangles,
            warnings: builder.warnings.into_iter().collect(),
        },
        files: builder.files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssetStore;

    /// A square whose vertices are named out of order, with two shapes, and a
    /// clip that brings the first in; the node mirrors it.
    pub(crate) fn face(folder: &Path) -> PathBuf {
        let mut bytes: Vec<u8> = Vec::new();
        let mut views = Vec::new();
        let mut add = |part: Vec<u8>| {
            views.push(serde_json::json!({"buffer": 0, "byteOffset": bytes.len(), "byteLength": part.len()}));
            bytes.extend(part);
        };
        let floats = |list: &[f32]| {
            list.iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let square = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0];
        add(floats(&square));
        add([2u32, 0, 1, 2, 1, 3]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect());
        // The first shape lifts vertex 3, the second moves vertex 0 aside.
        add(floats(&[
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0,
        ]));
        add(floats(&[0.25, 0.0, 0.0]));
        add(floats(&[0.0, 1.0]));
        add(floats(&[0.0, 0.5, 1.0, 0.5]));
        add(vec![0; 4]);
        let vec3 = |view: u32| {
            serde_json::json!({"bufferView": view, "componentType": 5126, "count": 4, "type": "VEC3",
                "min": [-1, -1, -1], "max": [1, 1, 1]})
        };
        let line = |view: u32, count: u32| {
            serde_json::json!({"bufferView": view, "componentType": 5126, "count": count, "type": "SCALAR",
                "min": [0.0], "max": [1.0]})
        };
        let uri = format!(
            "data:application/octet-stream;base64,{}",
            STANDARD.encode(&bytes)
        );
        // As Blender writes it: only the vertices that move.
        let rare = serde_json::json!({"componentType": 5126, "count": 4, "type": "VEC3",
            "min": [-1, -1, -1], "max": [1, 1, 1], "sparse": {"count": 1,
                "indices": {"bufferView": 6, "componentType": 5125}, "values": {"bufferView": 3}}});
        let document = serde_json::json!({ "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Face", "mesh": 0, "scale": [-1.0, 1.0, 1.0]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1,
                    "targets": [{"POSITION": 2}, {"POSITION": 3}]}],
                "weights": [0.0, 0.5], "extras": {"targetNames": ["Smile", "Smile"]}}],
            "animations": [{"name": "Grin", "samplers": [{"input": 4, "output": 5}],
                "channels": [{"sampler": 0, "target": {"node": 0, "path": "weights"}}]}],
            "accessors": [vec3(0), {"bufferView": 1, "componentType": 5125, "count": 6, "type": "SCALAR"},
                vec3(2), rare, line(4, 2), line(5, 4)],
            "bufferViews": views,
            "buffers": [{"byteLength": bytes.len(), "uri": uri}],
        });
        let file = folder.join("face.gltf");
        fs::write(&file, document.to_string()).unwrap();
        file
    }

    #[test]
    fn shapes_and_their_clips_come_with_a_model() {
        let folder = std::env::temp_dir().join(format!("axiom-shapes-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut package = convert(&face(&folder)).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        let manifest: Manifest = serde_json::from_slice(&package.files["material-0.json"]).unwrap();
        assert!(manifest.skin.is_none() && manifest.deforms());
        let file = manifest.shapes.unwrap();
        let shapes = |package: &Package| -> MeshShapes {
            serde_json::from_slice(&package.files[&file]).unwrap()
        };
        let mesh = crate::decode_mesh(&package.files[&manifest.mesh]).unwrap();
        let own = shapes(&package);
        own.validate(mesh.vertices.len()).unwrap();
        let names: Vec<_> = own.shapes.iter().map(|own| own.name.as_str()).collect();
        assert_eq!(names, ["Smile", "Smile (2)"]);
        assert_eq!((own.shapes[0].weight, own.shapes[1].weight), (0.0, 0.5));
        // They move the vertices they are of, mirrored as they are.
        let moved = |package: &Package, at: usize| {
            let mesh = crate::decode_mesh(&package.files[&manifest.mesh]).unwrap();
            let shape = &shapes(package).shapes[at];
            let places = shape
                .vertices
                .iter()
                .map(|at| mesh.vertices[*at as usize].position);
            (places.collect::<Vec<_>>(), shape.positions.clone())
        };
        let lifted = (vec![[-1.0, 1.0, 0.0]], vec![[0.0, 0.5, 0.0]]);
        assert_eq!(moved(&package, 0), lifted);
        assert_eq!(
            moved(&package, 1),
            (vec![[0.0; 3]], vec![[-0.25, 0.0, 0.0]])
        );
        let clip: serde_json::Value =
            serde_json::from_slice(&package.files["anim-0.aanim"]).unwrap();
        assert_eq!(
            clip["values"][0]["property"],
            serde_json::json!({"shape": "Smile"})
        );
        assert_eq!(clip["values"][0]["path"], "Face");
        assert_eq!(clip["values"][0]["values"][1][0], 1.0);
        assert_eq!(clip["duration"], 1.0);
        assert!(!package
            .report
            .warnings
            .iter()
            .any(|told| told.contains("orph")));
        // The options of an import reach them too.
        let options = crate::import_options::ImportOptions {
            scale: 2.0,
            normals: crate::import_options::Normals::Computed,
            ..Default::default()
        };
        options.apply(&mut package).unwrap();
        let (places, ways) = moved(&package, 0);
        assert!(!places.is_empty() && places.iter().all(|at| *at == [-2.0, 2.0, 0.0]));
        assert!(ways.iter().all(|way| *way == [0.0, 1.0, 0.0]));
        // A file that does not fit its mesh is refused.
        assert!(own.validate(2).is_err());
    }

    const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gltf/demo.gltf");

    /// Pictures for metal and roughness, its own light and the corners come
    /// along; one that is two maps is one file, and the manifest reads back.
    #[test]
    fn further_pictures_of_materials_are_imported() {
        let folder = std::env::temp_dir().join(format!("axiom-maps-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut source: serde_json::Value =
            serde_json::from_slice(&fs::read(DEMO).unwrap()).unwrap();
        let first = source["images"][0].clone();
        source["images"].as_array_mut().unwrap().push(first);
        let from = Path::new(DEMO).parent().unwrap();
        for list in ["images", "buffers"] {
            for entry in source[list].as_array().unwrap() {
                let uri = entry["uri"].as_str().unwrap_or("data:");
                if !uri.starts_with("data:") {
                    fs::copy(from.join(uri), folder.join(uri)).unwrap();
                }
            }
        }
        let textures = source["textures"].as_array_mut().unwrap();
        let (packed, glow) = (textures.len(), textures.len() + 1);
        let last = source["images"].as_array().unwrap().len() - 1;
        let textures = source["textures"].as_array_mut().unwrap();
        textures.push(serde_json::json!({ "source": last }));
        textures.push(serde_json::json!({ "source": 0 }));
        for material in source["materials"].as_array_mut().unwrap() {
            material["pbrMetallicRoughness"]["metallicRoughnessTexture"] =
                serde_json::json!({ "index": packed });
            material["occlusionTexture"] = serde_json::json!({ "index": packed });
            material["emissiveTexture"] = serde_json::json!({ "index": glow });
        }
        let file = folder.join("maps.gltf");
        fs::write(&file, source.to_string()).unwrap();
        let package = convert(&file).unwrap();
        let read =
            |name: &str| -> Manifest { serde_json::from_slice(&package.files[name]).unwrap() };
        let maps = read("material-0.json").maps;
        let name = Some(format!("map-{last}.png"));
        assert_eq!((&maps.metallic, &maps.roughness), (&name, &name));
        assert_eq!(
            (&maps.occlusion, &maps.emissive),
            (&name, &Some("map-0.png".into()))
        );
        assert!(!format!("{:?}", package.report).contains("channels are not imported"));
        let target = folder.join("out");
        package.write_new(&target).unwrap();
        let mut store = AssetStore::default();
        let id = store.load(&target, Path::new("material-0.json")).unwrap();
        let asset = store.get(id).unwrap();
        assert!(asset.maps.packed() && asset.pictures().count() >= 4);
        let files = crate::cache::asset_files(&target, "material-0.json").unwrap();
        assert!(files.iter().any(|file| file.ends_with("map-0.png")));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn converts_hierarchy_materials_and_native_assets() {
        let package = convert(Path::new(DEMO)).unwrap();
        assert_eq!(package.report.nodes, 4);
        assert_eq!(package.report.asset_bundles, 2);
        assert_eq!(package.report.triangles, 24);
        let scene = Scene::from_json(&package.files["scene.json"]).unwrap();
        assert_eq!(scene.document().nodes[1].parent, Some(1));
        assert_eq!(scene.document().nodes[2].parent, Some(1));
        assert_eq!(scene.document().nodes[3].parent, Some(1));
        assert_eq!(
            scene.document().nodes[1].asset,
            scene.document().nodes[3].asset
        );
        let target = std::env::temp_dir().join(format!("axiom-gltf-test-{}", std::process::id()));
        package.write_new(&target).unwrap();
        let result = (|| -> Result<()> {
            assert!(package.write_new(&target).is_err());
            let mut store = AssetStore::default();
            let id = store.load(&target, Path::new("material-0.json"))?;
            let asset = store.get(id)?;
            assert_eq!(asset.mesh.indices.len(), 36);
            assert!(asset.material.pbr.is_some());
            assert_eq!(asset.texture.size(), [2, 2]);
            Ok(())
        })();
        fs::remove_dir_all(&target).unwrap();
        result.unwrap();
    }

    #[test]
    fn converts_glb_and_keeps_nonuniform_scale() {
        let raw = fs::read(DEMO).unwrap();
        let mut doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let uri = doc["buffers"][0]["uri"].as_str().unwrap();
        let mut bin = uri_bytes(Path::new("."), uri, MAX_INPUT).unwrap();
        doc["buffers"][0].as_object_mut().unwrap().remove("uri");
        let mut json = serde_json::to_vec(&doc).unwrap();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let mut glb = b"glTF".to_vec();
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        let target = std::env::temp_dir().join(format!("axiom-glb-test-{}", std::process::id()));
        fs::create_dir(&target).unwrap();
        let path = target.join("demo.glb");
        fs::write(&path, glb).unwrap();
        let result = convert(&path);
        let mut doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        doc["nodes"][1]["scale"] = serde_json::json!([1, 2, 1]);
        let bad = target.join("bad.gltf");
        fs::write(&bad, serde_json::to_vec(&doc).unwrap()).unwrap();
        let baked = convert(&bad);
        fs::remove_dir_all(&target).unwrap();
        assert_eq!(result.unwrap().report.asset_bundles, 2);
        // A per-axis scale is kept on the node, not baked into a mesh copy.
        let kept = baked.unwrap();
        assert_eq!(kept.report.asset_bundles, 2);
        assert!(!kept.report.warnings.iter().any(|w| w.contains("baked")));
    }

    #[test]
    fn imports_animated_skinned_and_partial_files_statically() {
        let raw = fs::read(DEMO).unwrap();
        let mut doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        // An animation, a mirrored node, a transparent material and a
        // primitive without normals: imported with warnings.
        doc["animations"] = serde_json::json!([{
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}],
            "samplers": [{"input": 0, "output": 0}]
        }]);
        doc["nodes"][2]["scale"] = serde_json::json!([-1, 1, 1]);
        if let Some(materials) = doc["materials"].as_array_mut() {
            materials[0]["alphaMode"] = serde_json::json!("BLEND");
        }
        doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("NORMAL");
        let target =
            std::env::temp_dir().join(format!("axiom-gltf-lenient-{}", std::process::id()));
        fs::create_dir_all(&target).unwrap();
        let path = target.join("model.gltf");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let result = convert(&path);
        let mut required = doc.clone();
        required["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"]);
        required["extensionsUsed"] = serde_json::json!(["KHR_draco_mesh_compression"]);
        fs::write(&path, serde_json::to_vec(&required).unwrap()).unwrap();
        let draco = convert(&path);
        // A file that broke off, a GLB without its end, and no model at all.
        let whole = serde_json::to_vec(&doc).unwrap();
        fs::write(&path, &whole[..whole.len() / 2]).unwrap();
        let mut broken = vec![convert(&path)];
        let glb = target.join("Broken.glb");
        for bytes in [
            &b"glTF\x02\0\0\0\xff\0\0\0\x40\0\0\0JSON{"[..],
            b"glTF",
            b"hello",
        ] {
            fs::write(&glb, bytes).unwrap();
            broken.push(convert(&glb));
        }
        // Leaves: seen from both sides, with holes; the cutoff is its own.
        doc["materials"][1]["alphaMode"] = serde_json::json!("MASK");
        doc["materials"][1]["alphaCutoff"] = serde_json::json!(0.3);
        doc["materials"][1]["doubleSided"] = serde_json::json!(true);
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let leaves = convert(&path).unwrap();
        fs::remove_dir_all(&target).unwrap();
        for broken in broken {
            let error = broken.map(|_| ()).unwrap_err();
            assert!(error.0.contains("damaged or cut off"), "{error}");
        }
        let material = |package: &Package, at: usize| -> Manifest {
            let name = format!("material-{at}.json");
            serde_json::from_slice(&package.files[&name]).unwrap()
        };
        let looks = [0, 1].map(|at| {
            let material = material(&leaves, at);
            (material.blend, material.sides, material.cutoff)
        });
        assert_eq!(looks[0], (Blend::Alpha, Sides::Front, 0.5));
        assert_eq!(looks[1], (Blend::Cutout, Sides::Both, 0.3));
        let package = result.unwrap();
        let warnings = package.report.warnings.join("\n");
        for needle in ["Malformed animation", "normals were computed", "baked"] {
            assert!(warnings.contains(needle), "{needle}: {warnings}");
        }
        let skinned = convert(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/gltf/skin.gltf"
        )))
        .unwrap();
        // Bones and the clip are imported: a skin file with one influence
        // per native vertex and a clip addressed by node path.
        assert_eq!((skinned.report.skins, skinned.report.animations), (1, 1));
        let skin: serde_json::Value =
            serde_json::from_slice(&skinned.files["skin-0.askin"]).unwrap();
        assert_eq!(
            skinned.report.skinned_vertices,
            skin["influences"].as_array().unwrap().len()
        );
        let manifest: Manifest = serde_json::from_slice(&skinned.files["material-0.json"]).unwrap();
        assert_eq!(manifest.skin.as_deref(), Some("skin-0.askin"));
        let mesh = decode_mesh(&skinned.files["mesh-0.obj"]).unwrap();
        let skin: serde_json::Value =
            serde_json::from_slice(&skinned.files["skin-0.askin"]).unwrap();
        assert_eq!(skin["joints"], serde_json::json!(["Root", "Root/Joint"]));
        assert_eq!(
            skin["influences"].as_array().unwrap().len(),
            mesh.vertices.len()
        );
        let clip: serde_json::Value =
            serde_json::from_slice(&skinned.files["anim-0.aanim"]).unwrap();
        assert_eq!(clip["name"], "Bend");
        assert_eq!(clip["channels"][0]["path"], "Root/Joint");
        assert_eq!(clip["channels"][0]["property"], "rotation");
        let message = draco.err().unwrap().0;
        assert!(message.contains("KHR_draco_mesh_compression"), "{message}");
    }

    #[test]
    fn external_files_in_subfolders_and_missing_ones() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let raw = fs::read(DEMO).unwrap();
        let mut doc: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let target =
            std::env::temp_dir().join(format!("axiom-gltf-external-{}", std::process::id()));
        fs::create_dir_all(target.join("textures")).unwrap();
        // The texture and buffer as files, the texture in a subfolder
        // (Sketchfab layout: scene.gltf, scene.bin, textures/…).
        let image = doc["images"][0]["uri"].as_str().unwrap().to_owned();
        let png = STANDARD.decode(image.split_once(',').unwrap().1).unwrap();
        let buffer = doc["buffers"][0]["uri"].as_str().unwrap().to_owned();
        let bin = STANDARD.decode(buffer.split_once(',').unwrap().1).unwrap();
        fs::write(target.join("scene.bin"), bin).unwrap();
        doc["buffers"][0]["uri"] = serde_json::json!("scene.bin");
        doc["images"][0]["uri"] = serde_json::json!("textures/base%20color.png");
        let path = target.join("scene.gltf");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let missing_texture = convert(&path);
        fs::write(target.join("textures/base color.png"), png).unwrap();
        let complete = convert(&path);
        fs::remove_file(target.join("scene.bin")).unwrap();
        let missing_bin = convert(&path);
        fs::remove_dir_all(&target).unwrap();
        let warnings = missing_texture.unwrap().report.warnings.join("\n");
        assert!(
            warnings.contains("Texture not imported")
                && warnings.contains("textures/base color.png"),
            "{warnings}"
        );
        let complete = complete.unwrap();
        assert!(
            !complete
                .report
                .warnings
                .iter()
                .any(|w| w.contains("Texture")),
            "{:?}",
            complete.report.warnings
        );
        let message = missing_bin.err().unwrap().0;
        assert!(
            message.contains("scene.bin") && message.contains(".glb"),
            "{message}"
        );
    }

    #[test]
    fn rejects_remote_and_escaping_resources() {
        for uri in [
            "https://example.com/a.bin",
            "../Cargo.toml",
            "%2e%2e/a",
            "a%2Fb%5C..%5Cc",
            "%zz.bin",
            "C:\\file.bin",
            "data:application/octet-stream,abc",
        ] {
            assert!(uri_bytes(Path::new("."), uri, 16).is_err());
        }
        assert!(uri_bytes(
            Path::new("."),
            "data:application/octet-stream;base64,AAAA",
            1
        )
        .is_err());
    }
}
