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
    // No remote URLs, encoded separators, drive names or URI query fragments.
    if uri
        .chars()
        .any(|c| matches!(c, ':' | '\\' | '%' | '?' | '#' | '\0'))
    {
        return Err(error(
            "unsupported glTF resource URI; use plain relative paths or GLB",
        ));
    }
    import::read(&import::resolve(root, Path::new(uri))?, limit)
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
                uri_bytes(root, uri, (MAX_INPUT as usize - total) as u64)?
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
    primitives: BTreeMap<(usize, usize), String>,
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

    fn node(&mut self, node: gltf::Node<'_>, parent: Option<u32>, depth: usize) -> Result<()> {
        if depth > 32 || !self.seen.insert(node.index()) {
            return Err(error(
                "glTF node graph exceeds depth limit or repeats a node",
            ));
        }
        if node.skin().is_some() || node.weights().is_some() {
            return Err(error("skinned or morph-weighted nodes are unsupported"));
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
        let transform = native_transform(&node)?;
        let mut assets = Vec::new();
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                let key = (mesh.index(), primitive.index());
                let path = if let Some(path) = self.primitives.get(&key) {
                    path.clone()
                } else {
                    if self.primitives.len() >= MAX_ASSETS {
                        return Err(error("more than 16 distinct mesh/material primitives"));
                    }
                    let path = self.primitive(primitive, self.primitives.len())?;
                    self.primitives.insert(key, path.clone());
                    path
                };
                assets.push(path);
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
        for child in node.children() {
            self.node(child, Some(id), depth + 1)?;
        }
        Ok(())
    }

    fn primitive(&mut self, primitive: gltf::Primitive<'_>, index: usize) -> Result<String> {
        if primitive.mode() != gltf::mesh::Mode::Triangles
            || primitive.morph_targets().next().is_some()
        {
            return Err(error("only static triangle primitives are supported"));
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
            return Err(error("only opaque materials are supported"));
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
        let base = pbr.base_color_texture();
        let normal = material.normal_texture();
        if base.as_ref().is_some_and(|t| t.tex_coord() != 0)
            || normal.as_ref().is_some_and(|t| t.tex_coord() != 0)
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
            .ok_or_else(|| error("missing NORMAL; export vertex normals"))?
            .collect();
        let uv: Vec<_> = if let Some(uv) = reader.read_tex_coords(0) {
            uv.into_f32().collect()
        } else if base.is_some() || normal.is_some() {
            return Err(error("textured primitive is missing TEXCOORD_0"));
        } else {
            vec![[0.0; 2]; positions.len()]
        };
        let indices: Vec<u32> = reader.read_indices().map_or_else(
            || (0..positions.len() as u32).collect(),
            |i| i.into_u32().collect(),
        );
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
            || normals
                .iter()
                .any(|n| Vec3::from_array(*n).length_squared() < 1e-8)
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
        let texture = if let Some(base) = base {
            self.image(format!("base-{index}.png"), base.texture().source())?
        } else {
            let white = "white.ppm".to_string();
            if !self.files.contains_key(&white) {
                self.insert(white.clone(), b"P3\n1 1\n255\n255 255 255\n".to_vec())?;
            }
            white
        };
        let normal_map = if let Some(normal) = normal {
            let settings = NormalMap {
                texture: self.image(format!("normal-{index}.png"), normal.texture().source())?,
                strength: normal.scale(),
                flip_y: false,
            };
            settings.validate()?;
            Some(settings)
        } else {
            None
        };
        let roughness = pbr.roughness_factor();
        if roughness < 0.045 {
            self.warnings
                .insert("Roughness below 0.045 clamped to Axiom minimum.".into());
        }
        let pbr_values = PbrMaterial {
            metallic: pbr.metallic_factor(),
            roughness: roughness.max(0.045),
            emissive: material.emissive_factor(),
        };
        pbr_values.validate()?;
        let tint = pbr.base_color_factor();
        if tint.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(error("invalid glTF base color factor"));
        }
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
        Ok(path)
    }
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
    if gltf.extensions_required().next().is_some() {
        return Err(error("required glTF extensions are not supported"));
    }
    if gltf.animations().next().is_some() || gltf.skins().next().is_some() {
        return Err(error(
            "animations and skins are not supported in static import",
        ));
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
        warnings: BTreeSet::new(),
        triangles: 0,
        output_bytes: 0,
    };
    for extension in gltf.extensions_used() {
        builder
            .warnings
            .insert(format!("Optional glTF extension ignored: {extension}"));
    }
    for node in scene.nodes() {
        builder.node(node, None, 1)?;
    }
    if builder.primitives.is_empty() {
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
            asset_bundles: builder.primitives.len(),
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
        let rejected = convert(&bad);
        fs::remove_dir_all(&target).unwrap();
        assert_eq!(result.unwrap().report.asset_bundles, 2);
        assert!(rejected.is_err());
    }

    #[test]
    fn rejects_remote_and_escaping_resources() {
        for uri in [
            "https://example.com/a.bin",
            "../Cargo.toml",
            "%2e%2e/a",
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
