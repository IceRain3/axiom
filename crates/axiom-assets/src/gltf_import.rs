//! Bounded host-side static glTF/GLB conversion to native Axiom scene bundles.
use crate::{
    decode_mesh, decode_texture, import, Asset, Manifest, Mesh, NormalMap, PbrMaterial, Texture,
    Vertex, MAX_ASSETS, MAX_INDICES, MAX_VERTICES,
};
use axiom_core::{Error, Result};
use axiom_scene::{Document, Node, Scene, Transform, MAX_NODES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use glam::{EulerRot, Mat4, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const MAX_INPUT: u64 = 64 * 1024 * 1024;
const MAX_OUTPUT: usize = 64 * 1024 * 1024;
const MAX_IMAGE: u64 = 16 * 1024 * 1024;
const MAX_MESH: usize = 8 * 1024 * 1024;

fn error(message: impl Into<String>) -> Error {
    Error(message.into())
}

#[derive(Debug, serde::Serialize)]
pub struct ImportReport {
    pub nodes: usize,
    pub asset_bundles: usize,
    pub triangles: usize,
    pub warnings: Vec<String>,
}

/// A validated conversion, with generated filenames independent of source names.
pub struct Package {
    files: BTreeMap<String, Vec<u8>>,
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

fn percent_decode(uri: &str) -> Result<String> {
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
        scale: scale.x,
    };
    let reconstructed = native.matrix()?;
    if source
        .to_cols_array()
        .into_iter()
        .zip(reconstructed.to_cols_array())
        .any(|(a, b)| (a - b).abs() > 1e-4 * a.abs().max(1.0))
    {
        return Err(error(format!(
            "node {} has nonuniform scale or shear; apply scale in Blender",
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
        let mut gltf = gltf::Gltf::from_slice(&import::read(&path, MAX_INPUT)?)
            .map_err(|error| Error(error.to_string()))?;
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
            texture,
            normal_texture,
            material: Manifest {
                mesh: "<imported>".into(),
                texture: "<imported>".into(),
                tint,
                pbr: Some(pbr),
                normal_map,
            },
        };
        asset.validate()?;
        Ok(asset)
    }
}

struct Builder<'a> {
    root: &'a Path,
    buffers: Vec<Vec<u8>>,
    files: BTreeMap<String, Vec<u8>>,
    document: Document,
    seen: BTreeSet<usize>,
    /// (mesh, primitive, node whose nonuniform scale is baked in) → path;
    /// `None` primitives map to nothing (skipped).
    primitives: BTreeMap<(usize, usize, Option<usize>), Option<String>>,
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
        // Decode with existing dimension/allocation limits before re-encoding.
        let texture = decode_texture(&bytes)?;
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
        self.insert(name.clone(), png)?;
        Ok(name)
    }

    /// [`Self::image`], or a warning (and no texture) when the file is
    /// missing or cannot be decoded.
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
        if node.skin().is_some() {
            self.warnings
                .insert("Skinned meshes are imported in their bind pose, without bones.".into());
        }
        if node.weights().is_some() {
            self.warnings
                .insert("Morph targets are not imported; base shapes are used.".into());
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
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let key = (
                    mesh.index(),
                    primitive.index(),
                    residual.map(|_| node.index()),
                );
                let path = if let Some(path) = self.primitives.get(&key) {
                    path.clone()
                } else {
                    let converted = self.primitive(primitive, self.primitives.len(), residual)?;
                    if converted.is_some()
                        && self.primitives.values().flatten().count() >= MAX_ASSETS
                    {
                        return Err(error(format!(
                            "more than {MAX_ASSETS} distinct mesh/material primitives"
                        )));
                    }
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
    fn primitive(
        &mut self,
        primitive: gltf::Primitive<'_>,
        index: usize,
        bake: Option<Mat4>,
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
        if primitive.morph_targets().next().is_some() {
            self.warnings
                .insert("Morph targets are not imported; base shapes are used.".into());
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
        if material.alpha_mode() != gltf::material::AlphaMode::Opaque {
            self.warnings
                .insert("Transparent and alpha-cutout materials are imported as opaque.".into());
        }
        if material.double_sided() {
            self.warnings
                .insert("Double-sided materials render with back-face culling.".into());
        }
        let pbr = material.pbr_metallic_roughness();
        if pbr.metallic_roughness_texture().is_some()
            || material.occlusion_texture().is_some()
            || material.emissive_texture().is_some()
        {
            self.warnings.insert("Metallic/roughness, occlusion and emissive texture channels are not imported; scalar factors are retained.".into());
        }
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
                for triangle in indices.chunks_exact_mut(3) {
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
        let manifest = Manifest {
            mesh,
            texture,
            tint,
            pbr: Some(pbr_values),
            normal_map,
        };
        let path = format!("material-{index}.json");
        self.insert(
            path.clone(),
            serde_json::to_vec_pretty(&manifest).map_err(|e| error(e.to_string()))?,
        )?;
        Ok(Some(path))
    }
}

/// A native transform (uniform scale) for `local`, and the remainder it
/// cannot hold — nonuniform scale, shear or mirroring — to bake into
/// meshes (`None` when exact).
fn split_transform(local: &Mat4) -> Result<(Transform, Option<Mat4>)> {
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let uniform = Transform {
        translation: translation.to_array(),
        rotation: [x, y, z],
        scale: scale.x,
    };
    if scale.x > 0.0 {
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
        scale: 1.0,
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
fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for triangle in indices.chunks_exact(3) {
        let [a, b, c] = [triangle[0], triangle[1], triangle[2]].map(|i| i as usize);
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

/// Import the default (or first) scene from a host-selected .gltf or .glb file.
/// All external resources must resolve inside its parent directory.
pub fn convert(source: &Path) -> Result<Package> {
    let source = source.canonicalize().map_err(import::io_error)?;
    let root = source
        .parent()
        .ok_or_else(|| error("missing source directory"))?;
    let mut gltf = gltf::Gltf::from_slice(&import::read(&source, MAX_INPUT)?)
        .map_err(|e| error(e.to_string()))?;
    let required: Vec<&str> = gltf.extensions_required().collect();
    if !required.is_empty() {
        return Err(error(format!(
            "the file requires glTF extensions that are not supported: {} \
             (re-export without compression, e.g. from Blender)",
            required.join(", ")
        )));
    }
    let mut warnings = BTreeSet::new();
    if gltf.animations().next().is_some() {
        warnings.insert("Animations are not imported; the model is static.".to_string());
    }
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
    if builder.primitives.values().flatten().next().is_none() {
        return Err(error(
            "selected glTF scene has no supported mesh primitives",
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

    const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gltf/demo.gltf");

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
            assert_eq!([asset.texture.width, asset.texture.height], [2, 2]);
            Ok(())
        })();
        fs::remove_dir_all(&target).unwrap();
        result.unwrap();
    }

    #[test]
    fn converts_glb_and_rejects_nonuniform_scale() {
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
        // Nonuniform scale is baked into a separate copy of the mesh.
        let baked = baked.unwrap();
        assert_eq!(baked.report.asset_bundles, 3);
        assert!(baked.report.warnings.iter().any(|w| w.contains("baked")));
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
        fs::remove_dir_all(&target).unwrap();
        let package = result.unwrap();
        let warnings = package.report.warnings.join("\n");
        for needle in ["Animations", "opaque", "normals were computed", "baked"] {
            assert!(warnings.contains(needle), "{needle}: {warnings}");
        }
        let skinned = convert(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/gltf/skin.gltf"
        )))
        .unwrap();
        assert!(skinned
            .report
            .warnings
            .iter()
            .any(|warning| warning.contains("bind pose")));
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
