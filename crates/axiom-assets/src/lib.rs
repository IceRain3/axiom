//! CPU-side asset import, validation and shared resource cache.
#![forbid(unsafe_code)]

pub mod builtin;
pub mod cache;
pub mod catalog;
mod import;
pub mod packed;
mod picture;
pub mod shapes;
pub mod surfaces;
pub mod video;

#[cfg(feature = "gltf-import")]
pub mod companions;
#[cfg(feature = "fbx-import")]
pub mod fbx_import;
#[cfg(feature = "gltf-import")]
pub mod gltf_import;
#[cfg(feature = "gltf-import")]
pub mod import_options;

use axiom_core::{Error, Plugin, PluginContext, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use import::{decode_mesh, decode_mesh_noted, decode_texture, picture_size};
pub use picture::Picture;

/// Longest side of a picture that is read: a gigabyte of pixels, as many as
/// graphics cards of today take. A card that takes less gets it smaller
/// ([`Texture::fitted`]).
pub const MAX_TEXTURE_SIDE: u32 = 16_384;
pub const MAX_VERTICES: usize = 250_000;
/// Largest OBJ mesh file (250 000 vertices with full-precision text).
pub const MAX_MESH_BYTES: usize = 48 * 1024 * 1024;
pub const MAX_INDICES: usize = 750_000;
/// Most bytes of decoded models and pictures one store holds: a scene that
/// wants more would take the memory of the whole computer.
pub const MAX_STORE_BYTES: usize = if usize::BITS >= 64 { 8 << 30 } else { 1 << 30 };

#[derive(Debug, Clone, Copy)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

impl Vertex {
    pub fn validate(&self) -> Result<()> {
        if self
            .position
            .iter()
            .chain(&self.normal)
            .chain(&self.uv)
            .any(|value| !value.is_finite() || value.abs() > 1e6)
            || self.normal.iter().map(|value| value * value).sum::<f32>() <= 1e-8
        {
            return Err(Error("invalid mesh vertex".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Mesh {
    /// Validate native geometry before transferring it to a renderer.
    pub fn validate(&self) -> Result<()> {
        if self.vertices.is_empty()
            || self.vertices.len() > MAX_VERTICES
            || self.indices.is_empty()
            || self.indices.len() > MAX_INDICES
            || !self.indices.len().is_multiple_of(3)
            || self
                .indices
                .iter()
                .any(|&index| index as usize >= self.vertices.len())
        {
            return Err(Error("invalid triangle mesh topology or limits".into()));
        }
        for vertex in &self.vertices {
            vertex.validate()?;
        }
        Ok(())
    }

    /// Logical vertex and index bytes, excluding allocation overhead.
    pub fn payload_bytes(&self) -> usize {
        self.vertices
            .len()
            .saturating_mul(std::mem::size_of::<Vertex>())
            .saturating_add(
                self.indices
                    .len()
                    .saturating_mul(std::mem::size_of::<u32>()),
            )
    }
}

#[derive(Debug, Clone)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Texture {
    pub fn white() -> Self {
        Self {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_TEXTURE_SIDE).contains(&self.width)
            || !(1..=MAX_TEXTURE_SIDE).contains(&self.height)
            || self.rgba.len() != (self.width as usize) * (self.height as usize) * 4
        {
            return Err(Error(format!(
                "a picture of {} × {} pixels with {} bytes: sides are 1 to {MAX_TEXTURE_SIDE}, a pixel has four bytes",
                self.width,
                self.height,
                self.rgba.len()
            )));
        }
        Ok(())
    }
}

impl Texture {
    /// The picture with no side longer than `most`; the same one when it
    /// fits.
    pub fn fitted(&self, most: u32) -> std::borrow::Cow<'_, Self> {
        let longest = self.width.max(self.height);
        if longest <= most || self.validate().is_err() {
            return std::borrow::Cow::Borrowed(self);
        }
        let side = |side: u32| {
            let scaled = u64::from(side) * u64::from(most) / u64::from(longest);
            (scaled as u32).max(1)
        };
        let (width, height) = (side(self.width), side(self.height));
        let rgba = import::shrink(self, width, height);
        std::borrow::Cow::Owned(Self {
            width,
            height,
            rgba,
        })
    }
}

/// Optional opaque metallic/roughness material parameters in linear color space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PbrMaterial {
    pub metallic: f32,
    pub roughness: f32,
    #[serde(default)]
    pub emissive: [f32; 3],
}

impl PbrMaterial {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.metallic)
            || !(0.045..=1.0).contains(&self.roughness)
            || self.emissive.iter().any(|v| !(0.0..=16.0).contains(v))
        {
            return Err(Error("invalid PBR material parameters".into()));
        }
        Ok(())
    }
}

/// Tangent-space normal texture, sampled in linear color space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalMap {
    pub texture: String,
    pub strength: f32,
    #[serde(default)]
    pub flip_y: bool,
}

impl NormalMap {
    pub fn validate(&self) -> Result<()> {
        if self.texture.is_empty() || !(0.0..=2.0).contains(&self.strength) {
            return Err(Error("invalid normal map settings".into()));
        }
        Ok(())
    }
}

/// A file under the asset root by relative path (no `..`, no absolute or
/// escaping paths), canonicalized.
pub fn resolve_file(root: &Path, path: &Path) -> Result<PathBuf> {
    let root = root.canonicalize().map_err(import::io_error)?;
    import::resolve(&root, path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub mesh: String,
    pub texture: String,
    pub tint: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pbr: Option<PbrMaterial>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_map: Option<NormalMap>,
    /// Further pictures of the material.
    #[serde(default, skip_serializing_if = "MapNames::is_empty")]
    pub maps: MapNames,
    /// Skin (`.askin`) deforming this mesh with a model's bones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    /// Shapes (`.ashapes`) it can be given: a smile, a blink.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shapes: Option<String>,
    #[serde(default, skip_serializing_if = "Sides::is_front")]
    pub sides: Sides,
    #[serde(default, skip_serializing_if = "Blend::is_opaque")]
    pub blend: Blend,
    /// See [`Blend::Cutout`].
    #[serde(default = "cutoff", skip_serializing_if = "is_cutoff")]
    pub cutoff: f32,
    /// Numbers for a shader of the project (`material.values`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub values: [f32; 4],
}

/// Pictures of a PBR material besides its colour and its normals: paths
/// under the asset root.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MapNames {
    /// How metallic, by its red; one picture for this and the roughness has
    /// them in blue and green, as glTF does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metallic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<String>,
    /// The colour of its own light, times the material's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emissive: Option<String>,
    /// How much of the light from all around gets there, by its red.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occlusion: Option<String>,
}

impl MapNames {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn iter(&self) -> impl Iterator<Item = &String> {
        let all = [
            &self.metallic,
            &self.roughness,
            &self.emissive,
            &self.occlusion,
        ];
        all.into_iter().flatten()
    }

    /// The pictures, each as `read` gives it.
    pub fn read(&self, mut read: impl FnMut(&str) -> Result<Arc<Picture>>) -> Result<Maps> {
        let mut one = |name: &Option<String>| name.as_deref().map(&mut read).transpose();
        let metallic = one(&self.metallic)?;
        let roughness = match self.roughness == self.metallic {
            true => metallic.clone(),
            false => one(&self.roughness)?,
        };
        Ok(Maps {
            metallic,
            roughness,
            emissive: one(&self.emissive)?,
            occlusion: one(&self.occlusion)?,
        })
    }
}

/// The pictures of [`MapNames`].
#[derive(Debug, Default, Clone)]
pub struct Maps {
    pub metallic: Option<Arc<Picture>>,
    pub roughness: Option<Arc<Picture>>,
    pub emissive: Option<Arc<Picture>>,
    pub occlusion: Option<Arc<Picture>>,
}

impl Maps {
    /// One picture has how metallic and how rough it is.
    pub fn packed(&self) -> bool {
        let both = self.metallic.as_ref().zip(self.roughness.as_ref());
        both.is_some_and(|(metallic, roughness)| Arc::ptr_eq(metallic, roughness))
    }

    /// All there are, and whether they are colours.
    pub fn iter(&self) -> impl Iterator<Item = (&Arc<Picture>, bool)> {
        let all = [
            (&self.metallic, false),
            (&self.roughness, false),
            (&self.emissive, true),
            (&self.occlusion, false),
        ];
        let all = all.into_iter();
        all.filter_map(|(picture, colors)| Some((picture.as_ref()?, colors)))
    }
}

impl Manifest {
    /// Whether every object that shows the mesh has vertices of its own.
    pub fn deforms(&self) -> bool {
        self.skin.is_some() || self.shapes.is_some()
    }
}

fn is_zero(values: &[f32; 4]) -> bool {
    *values == [0.0; 4]
}

/// How a surface covers what is behind it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    /// Whatever its alpha is.
    #[default]
    Opaque,
    /// By its alpha: glass, water, ghosts. Drawn after the opaque ones,
    /// far ones first, and without a shadow.
    Alpha,
    /// There where its alpha is at least the `cutoff`, else not at all:
    /// leaves, grass, fences. Drawn and shadowed like the opaque ones.
    Cutout,
}

/// The alpha a [`Blend::Cutout`] needs to be seen, if nothing is said.
pub const CUTOFF: f32 = 0.5;

pub(crate) fn cutoff() -> f32 {
    CUTOFF
}

pub(crate) fn is_cutoff(value: &f32) -> bool {
    *value == CUTOFF
}

impl Blend {
    pub fn is_opaque(&self) -> bool {
        *self == Self::Opaque
    }
}

/// Which sides of its triangles a material shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sides {
    /// Seen from behind there is nothing: right for closed shapes.
    #[default]
    Front,
    /// Sheets, leaves, cloth. The back is lit by itself.
    Both,
}

impl Sides {
    pub fn is_front(&self) -> bool {
        *self == Self::Front
    }
}

/// Editable scalar material properties. Texture references remain immutable.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSettings {
    pub tint: [f32; 4],
    pub pbr: Option<PbrMaterial>,
    pub normal_strength: f32,
    pub normal_flip_y: bool,
    #[serde(default, skip_serializing_if = "Sides::is_front")]
    pub sides: Sides,
    #[serde(default, skip_serializing_if = "Blend::is_opaque")]
    pub blend: Blend,
    /// See [`Blend::Cutout`].
    #[serde(default = "cutoff", skip_serializing_if = "is_cutoff")]
    pub cutoff: f32,
    /// Numbers for a shader of the project (`material.values`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub values: [f32; 4],
    /// How often the pictures are there across and down, and how far they
    /// are shifted, in pictures.
    #[serde(default = "once", skip_serializing_if = "is_once")]
    pub tiling: [f32; 2],
    #[serde(default, skip_serializing_if = "is_unmoved")]
    pub offset: [f32; 2],
    /// How matte the surface is made, 0 to 1: at 1 all of it is as rough as
    /// can be, whatever its number and picture say.
    #[serde(default, skip_serializing_if = "is_nothing")]
    pub matte: f32,
}

pub(crate) fn once() -> [f32; 2] {
    [1.0; 2]
}

pub(crate) fn is_once(tiling: &[f32; 2]) -> bool {
    *tiling == once()
}

pub(crate) fn is_nothing(value: &f32) -> bool {
    *value == 0.0
}

pub(crate) fn is_unmoved(offset: &[f32; 2]) -> bool {
    *offset == [0.0; 2]
}

impl Default for MaterialSettings {
    fn default() -> Self {
        Self {
            tint: [1.0; 4],
            pbr: None,
            normal_strength: 0.0,
            normal_flip_y: false,
            sides: Sides::Front,
            blend: Blend::Opaque,
            cutoff: CUTOFF,
            values: [0.0; 4],
            tiling: once(),
            offset: [0.0; 2],
            matte: 0.0,
        }
    }
}

impl MaterialSettings {
    pub fn from_manifest(manifest: &Manifest) -> Self {
        Self {
            tint: manifest.tint,
            pbr: manifest.pbr,
            normal_strength: manifest.normal_map.as_ref().map_or(0.0, |m| m.strength),
            normal_flip_y: manifest.normal_map.as_ref().is_some_and(|m| m.flip_y),
            sides: manifest.sides,
            blend: manifest.blend,
            cutoff: manifest.cutoff,
            values: manifest.values,
            tiling: once(),
            offset: [0.0; 2],
            matte: 0.0,
        }
    }

    pub fn validate(&self, has_normal: bool) -> Result<()> {
        if self.tint.iter().any(|v| !(0.0..=1.0).contains(v))
            || !(0.0..=2.0).contains(&self.normal_strength)
            || self.values.iter().any(|value| !value.is_finite())
            || (self.tiling.iter().chain(&self.offset))
                .any(|value| !(-10_000.0..=10_000.0).contains(value))
            || !(0.0..=1.0).contains(&self.cutoff)
            || !(0.0..=1.0).contains(&self.matte)
            || (!has_normal && (self.normal_strength != 0.0 || self.normal_flip_y))
        {
            return Err(Error(
                "invalid material settings or missing normal texture".into(),
            ));
        }
        if let Some(pbr) = self.pbr {
            pbr.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Asset {
    pub mesh: Mesh,
    pub texture: Arc<Picture>,
    pub normal_texture: Option<Arc<Picture>>,
    pub maps: Maps,
    pub material: Manifest,
}

static NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Something wrong with a file that was put right.
fn note(text: String) {
    let mut notes = NOTES.lock().unwrap_or_else(|held| held.into_inner());
    // Nobody may be asking.
    if notes.len() < 256 && !notes.contains(&text) {
        notes.push(text);
    }
}

/// What was wrong with the files read since the last call and was put right,
/// for hosts to tell.
pub fn take_notes() -> Vec<String> {
    let mut notes = NOTES.lock().unwrap_or_else(|held| held.into_inner());
    std::mem::take(&mut notes)
}

#[derive(Debug, Serialize)]
pub struct AssetInfo {
    pub id: u32,
    pub vertices: usize,
    pub triangles: usize,
    pub texture_size: [u32; 2],
    pub tint: [f32; 4],
    pub pbr: Option<PbrMaterial>,
    pub normal_texture_size: Option<[u32; 2]>,
    pub normal_strength: Option<f32>,
    pub normal_flip_y: Option<bool>,
}

impl Asset {
    /// Validate both imported and directly constructed native bundles.
    pub fn validate(&self) -> Result<()> {
        self.mesh.validate()?;
        self.texture.validate()?;
        if let Some(texture) = &self.normal_texture {
            texture.validate()?;
        }
        for (picture, _) in self.maps.iter() {
            picture.validate()?;
        }
        if let Some(normal) = &self.material.normal_map {
            normal.validate()?;
            if self.normal_texture.is_none() {
                return Err(Error("manifest normal map has no decoded texture".into()));
            }
        }
        MaterialSettings::from_manifest(&self.material).validate(self.normal_texture.is_some())
    }

    pub fn pictures(&self) -> impl Iterator<Item = &Arc<Picture>> {
        let maps = self.maps.iter().map(|(picture, _)| picture);
        std::iter::once(&self.texture)
            .chain(&self.normal_texture)
            .chain(maps)
    }

    /// Logical decoded payload; excludes paths, metadata and allocator overhead.
    pub fn payload_bytes(&self) -> usize {
        self.mesh
            .payload_bytes()
            .saturating_add(self.texture.payload_bytes())
            .saturating_add(
                self.normal_texture
                    .as_ref()
                    .map_or(0, |texture| texture.payload_bytes()),
            )
            .saturating_add(
                self.maps
                    .iter()
                    .map(|(texture, _)| texture.payload_bytes())
                    .sum(),
            )
    }

    fn info(&self, id: u32) -> AssetInfo {
        AssetInfo {
            id,
            vertices: self.mesh.vertices.len(),
            triangles: self.mesh.indices.len() / 3,
            texture_size: self.texture.size(),
            tint: self.material.tint,
            pbr: self.material.pbr,
            normal_texture_size: self.normal_texture.as_ref().map(|t| t.size()),
            normal_strength: self.material.normal_map.as_ref().map(|m| m.strength),
            normal_flip_y: self.material.normal_map.as_ref().map(|m| m.flip_y),
        }
    }
}

/// Host-owned cache. IDs are local to this cache and never recycled.
#[derive(Default)]
pub struct AssetStore {
    paths: BTreeMap<(PathBuf, PathBuf), u32>,
    entries: BTreeMap<u32, Arc<Asset>>,
    next_id: u32,
    bytes: usize,
    /// How many assets have a picture: it counts once.
    pictures: BTreeMap<u64, usize>,
    /// Less than [`MAX_STORE_BYTES`], for tests.
    #[cfg(test)]
    room: Option<usize>,
}

impl AssetStore {
    /// Load a manifest relative to a trusted root. All referenced files are root-relative.
    /// No filesystem commands are exposed to the engine's external agent interface.
    pub fn load(&mut self, root: &Path, manifest: &Path) -> Result<u32> {
        let root = root.canonicalize().map_err(import::io_error)?;
        let path = if manifest.starts_with(builtin::PREFIX) {
            if builtin::Primitive::from_path(manifest).is_none() {
                return Err(Error("unknown built-in asset".into()));
            }
            root.join(manifest)
        } else {
            import::resolve(&root, manifest)?
        };
        let key = (root, path);
        if let Some(id) = self.paths.get(&key) {
            return Ok(*id);
        }
        let asset = Self::decode(&key.0, &key.1)?;
        self.make_room(None, &asset, manifest)?;
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error("asset IDs exhausted".into()))?;
        self.entries.insert(id, asset);
        self.paths.insert(key, id);
        self.next_id = id;
        Ok(id)
    }

    /// Replace a cached bundle only after successful decoding. Existing Arc
    /// readers retain their immutable old bundle. Uncached paths load normally.
    pub fn reload(&mut self, root: &Path, manifest: &Path) -> Result<u32> {
        let root = root.canonicalize().map_err(import::io_error)?;
        let path = if manifest.starts_with(builtin::PREFIX) {
            if builtin::Primitive::from_path(manifest).is_none() {
                return Err(Error("unknown built-in asset".into()));
            }
            root.join(manifest)
        } else {
            import::resolve(&root, manifest)?
        };
        let key = (root, path);
        if let Some(&id) = self.paths.get(&key) {
            let asset = Self::decode(&key.0, &key.1)?;
            let old = self.entries.get(&id).cloned();
            self.make_room(old.as_deref(), &asset, manifest)?;
            self.entries.insert(id, asset);
            Ok(id)
        } else {
            // The original relative path is still resolved against this root.
            self.load(&key.0, manifest)
        }
    }

    /// Remove cache ownership and its path mapping. Outstanding Arc readers
    /// remain valid; a later load gets a new ID, never the removed one.
    pub fn unload(&mut self, id: u32) -> Result<()> {
        let gone = self
            .entries
            .remove(&id)
            .ok_or_else(|| Error("unknown asset ID".into()))?;
        self.count_out(&gone);
        self.paths.retain(|_, cached| *cached != id);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Payload of current cache-owned bundles only; outstanding old Arc
    /// readers are not tracked and may keep additional allocations alive.
    pub fn resident_payload_bytes(&self) -> usize {
        self.bytes
    }

    /// Bytes an asset adds to those of the store.
    fn weight(&self, asset: &Asset) -> usize {
        let new = asset
            .pictures()
            .filter(|p| !self.pictures.contains_key(&p.id()));
        let new: BTreeMap<u64, usize> = new.map(|p| (p.id(), p.payload_bytes())).collect();
        asset.mesh.payload_bytes() + new.values().sum::<usize>()
    }

    fn count_in(&mut self, asset: &Asset) {
        self.bytes += self.weight(asset);
        for picture in asset.pictures() {
            *self.pictures.entry(picture.id()).or_default() += 1;
        }
    }

    fn count_out(&mut self, asset: &Asset) {
        for picture in asset.pictures() {
            if let Some(count) = self.pictures.get_mut(&picture.id()) {
                *count -= 1;
                if *count == 0 {
                    self.pictures.remove(&picture.id());
                }
            }
        }
        self.bytes -= self.weight(asset);
    }

    /// Count an asset in, in the place of `old`.
    fn make_room(&mut self, old: Option<&Asset>, asset: &Asset, path: &Path) -> Result<()> {
        let most = MAX_STORE_BYTES;
        #[cfg(test)]
        let most = self.room.unwrap_or(most);
        if let Some(old) = old {
            self.count_out(old);
        }
        let bytes = self.bytes.saturating_add(self.weight(asset));
        if bytes > most {
            if let Some(old) = old {
                self.count_in(old);
            }
            let mib = |bytes: usize| bytes.div_ceil(1 << 20);
            return Err(Error(format!(
                "{} is not loaded: the models and pictures of the scene would take {} MiB of at most {}; use smaller pictures or fewer of them at once",
                path.display(),
                mib(bytes),
                mib(most)
            )));
        }
        self.count_in(asset);
        Ok(())
    }

    fn decode(root: &Path, path: &Path) -> Result<Arc<Asset>> {
        if let Ok(relative) = path.strip_prefix(root) {
            if relative.starts_with(builtin::PREFIX) {
                let primitive = builtin::Primitive::from_path(relative)
                    .ok_or_else(|| Error("unknown built-in asset".into()))?;
                return Ok(Arc::new(primitive.asset()?));
            }
        }
        static SHARED: std::sync::LazyLock<cache::SharedFiles<Asset>> =
            std::sync::LazyLock::new(Default::default);
        SHARED.get(path, || {
            let material: Manifest = serde_json::from_slice(&import::read(path, 16_384)?)
                .map_err(|error| Error(error.to_string()))?;
            if material.tint.iter().any(|v| !(0.0..=1.0).contains(v)) {
                return Err(Error("invalid material tint".into()));
            }
            if let Some(pbr) = material.pbr {
                pbr.validate()?;
            }
            let mesh_path = import::resolve(root, Path::new(&material.mesh))?;
            let texture_path = import::resolve(root, Path::new(&material.texture))?;
            let named = |error: Error| Error(format!("{}: {}", material.mesh, error.0));
            let bytes = import::read(&mesh_path, MAX_MESH_BYTES as u64).map_err(named)?;
            let (mesh, notes) = decode_mesh_noted(&bytes).map_err(named)?;
            for text in notes {
                note(format!("{}: {text}", material.mesh));
            }
            let texture = Picture::read(&texture_path)?;
            let mut files = vec![mesh_path, texture_path];
            let normal_texture = if let Some(normal) = &material.normal_map {
                normal.validate()?;
                let path = import::resolve(root, Path::new(&normal.texture))?;
                let picture = Picture::read(&path)?;
                files.push(path);
                Some(picture)
            } else {
                None
            };
            let maps = material.maps.read(|name| {
                let path = import::resolve(root, Path::new(name))?;
                let picture = Picture::read(&path)?;
                files.push(path);
                Ok(picture)
            })?;
            let asset = Asset {
                mesh,
                texture,
                normal_texture,
                maps,
                material,
            };
            asset.validate()?;
            Ok((asset, files))
        })
    }

    pub fn get(&self, id: u32) -> Result<Arc<Asset>> {
        self.entries
            .get(&id)
            .cloned()
            .ok_or_else(|| Error("unknown asset ID".into()))
    }

    pub fn list(&self) -> Vec<AssetInfo> {
        self.entries
            .iter()
            .map(|(&id, asset)| asset.info(id))
            .collect()
    }
}

pub struct AssetPlugin;

impl Plugin for AssetPlugin {
    fn name(&self) -> &'static str {
        "assets"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(AssetStore::default())?;
        context.read_command(
            "list",
            "List loaded asset metadata without exposing filesystem paths.",
            json!({"type": "object", "additionalProperties": false}),
            json!({"type": "array", "items": {"type": "object",
                "required": ["id", "vertices", "triangles", "texture_size", "tint"]}}),
            |services, input: Value| {
                if !input.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(Error("expected an empty object".into()));
                }
                let store = services
                    .get::<AssetStore>()
                    .ok_or_else(|| Error("missing asset store".into()))?;
                Ok(json!(store.list()))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata");

    #[test]
    fn manifest_import_and_cache() {
        let mut store = AssetStore::default();
        let id = store.load(Path::new(ROOT), Path::new("demo.json")).unwrap();
        assert_eq!(
            store
                .load(Path::new(ROOT), Path::new("./demo.json"))
                .unwrap(),
            id
        );
        assert!(Arc::ptr_eq(
            &store.get(id).unwrap(),
            &store.get(id).unwrap()
        ));
        let info = &store.list()[0];
        assert!(info.triangles > 0);
        assert!(info.pbr.is_none());
        assert!(info.normal_texture_size.is_none());
        assert_eq!(info.texture_size, [8, 8]);
        assert!(store
            .load(Path::new(ROOT), Path::new("../Cargo.toml"))
            .is_err());
        assert_eq!(store.list().len(), 1);
    }

    #[test]
    fn native_bundle_validation_rejects_bad_geometry_and_textures() {
        let mut asset = Asset {
            mesh: Mesh {
                vertices: vec![
                    Vertex {
                        position: [0.0; 3],
                        normal: [0.0, 1.0, 0.0],
                        uv: [0.0; 2]
                    };
                    3
                ],
                indices: vec![0, 1, 2],
            },
            texture: Picture::white(),
            normal_texture: None,
            maps: Default::default(),
            material: Manifest {
                mesh: "native".into(),
                texture: "native".into(),
                tint: [1.0; 4],
                pbr: None,
                normal_map: None,
                maps: Default::default(),
                skin: None,
                shapes: None,
                sides: Default::default(),
                blend: Default::default(),
                cutoff: CUTOFF,
                values: Default::default(),
            },
        };
        assert!(asset.validate().is_ok());
        assert_eq!(asset.payload_bytes(), 3 * 32 + 3 * 4 + 4);
        asset.mesh.indices.push(0);
        assert!(asset.validate().is_err());
        asset.mesh.indices.pop();
        asset.mesh.vertices[0].uv[0] = f32::NAN;
        assert!(asset.validate().is_err());
        asset.mesh.vertices[0].uv[0] = 0.0;
        asset.mesh.vertices[0].normal = [0.0; 3];
        assert!(asset.validate().is_err());
        asset.mesh.vertices[0].normal = [0.0, 1.0, 0.0];
        asset.texture = Texture {
            rgba: vec![255; 3],
            ..Texture::white()
        }
        .into();
        assert!(asset.validate().is_err());
        asset.texture = Picture::white();
        asset.material.normal_map = Some(NormalMap {
            texture: "normal".into(),
            strength: 0.0,
            flip_y: false,
        });
        assert!(asset.validate().is_err());
        asset.normal_texture = Some(Picture::white());
        assert!(asset.validate().is_ok());
    }

    #[test]
    fn unload_releases_cache_slot_without_reusing_ids() {
        let mut store = AssetStore::default();
        let root = Path::new(ROOT);
        let path = Path::new("demo.json");
        let id = store.load(root, path).unwrap();
        let held = store.get(id).unwrap();
        assert_eq!(store.resident_payload_bytes(), held.payload_bytes());
        store.unload(id).unwrap();
        assert_eq!(store.resident_payload_bytes(), 0);
        assert!(held.payload_bytes() > 0);
        assert!(store.is_empty());
        assert!(store.get(id).is_err());
        assert!(store.unload(id).is_err());
        assert!(!held.mesh.indices.is_empty());
        for _ in 0..300 {
            let fresh = store.load(root, path).unwrap();
            assert!(fresh > id);
            assert_eq!(store.len(), 1);
            store.unload(fresh).unwrap();
        }
        let fresh = store.load(root, path).unwrap();
        // Whoever still has it spares the store from reading it again.
        assert!(Arc::ptr_eq(&held, &store.get(fresh).unwrap()));
    }

    /// Memory is what ends, not the number of things in it.
    #[test]
    fn a_store_holds_as_many_assets_as_there_is_room_for() {
        let folder = std::env::temp_dir().join(format!("axiom-many-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for path in ["models", "textures"] {
            std::fs::create_dir_all(folder.join(path)).unwrap();
        }
        for path in ["models/pyramid.obj", "textures/checker.ppm"] {
            std::fs::copy(Path::new(ROOT).join(path), folder.join(path)).unwrap();
        }
        let manifest = std::fs::read(Path::new(ROOT).join("demo.json")).unwrap();
        let mut store = AssetStore::default();
        for number in 0..500 {
            let name = format!("{number}.json");
            std::fs::write(folder.join(&name), &manifest).unwrap();
            store.load(&folder, Path::new(&name)).unwrap();
        }
        assert_eq!(store.len(), 500);
        // They all show one picture, which counts once.
        let first = store.entries.values().next().unwrap();
        let counted = 500 * first.mesh.payload_bytes() + first.texture.payload_bytes();
        assert_eq!(store.resident_payload_bytes(), counted);
        store.room = Some(counted);
        std::fs::write(folder.join("more.json"), &manifest).unwrap();
        let error = store.load(&folder, Path::new("more.json")).unwrap_err().0;
        assert!(
            error.contains("more.json") && error.contains("MiB"),
            "{error}"
        );
        // The same again takes no more, and room comes back.
        store.reload(&folder, Path::new("7.json")).unwrap();
        let id = store.load(&folder, Path::new("8.json")).unwrap();
        store.unload(id).unwrap();
        store.load(&folder, Path::new("more.json")).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reload_publishes_only_valid_assets_and_keeps_id() {
        let root = std::env::temp_dir().join(format!("axiom-asset-reload-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("models")).unwrap();
        std::fs::create_dir(root.join("textures")).unwrap();
        for path in ["demo.json", "models/pyramid.obj", "textures/checker.ppm"] {
            std::fs::copy(Path::new(ROOT).join(path), root.join(path)).unwrap();
        }
        let path = Path::new("demo.json");
        let mut store = AssetStore::default();
        let id = store.load(&root, path).unwrap();
        let old = store.get(id).unwrap();
        std::fs::write(root.join(path), b"invalid").unwrap();
        assert!(store.reload(&root, path).is_err());
        assert!(Arc::ptr_eq(&old, &store.get(id).unwrap()));
        let mut manifest = old.material.clone();
        manifest.tint = [0.2, 0.3, 0.4, 1.0];
        std::fs::write(root.join(path), serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert_eq!(store.reload(&root, path).unwrap(), id);
        assert_eq!(store.load(&root, path).unwrap(), id);
        assert_eq!(store.get(id).unwrap().material.tint, manifest.tint);
        assert_ne!(old.material.tint, manifest.tint);
        assert_eq!(store.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pbr_material_validation_and_import() {
        let mut store = AssetStore::default();
        let id = store
            .load(Path::new(ROOT), Path::new("materials/pbr-0-0.json"))
            .unwrap();
        let asset = store.get(id).unwrap();
        let pbr = asset.material.pbr.unwrap();
        assert_eq!(pbr.metallic, 0.0);
        assert_eq!(pbr.roughness, 0.1);
        assert!(asset.mesh.indices.len() > 1000);
        assert!(PbrMaterial {
            roughness: 0.0,
            ..pbr
        }
        .validate()
        .is_err());
        assert!(PbrMaterial {
            metallic: f32::NAN,
            ..pbr
        }
        .validate()
        .is_err());
        assert!(PbrMaterial {
            emissive: [17.0, 0.0, 0.0],
            ..pbr
        }
        .validate()
        .is_err());
    }

    #[test]
    fn imports_normal_map_and_reports_metadata() {
        let mut store = AssetStore::default();
        let id = store
            .load(Path::new(ROOT), Path::new("materials/normal-tile.json"))
            .unwrap();
        let asset = store.get(id).unwrap();
        let normal = asset.normal_texture.as_ref().unwrap();
        assert_eq!(normal.size(), [64, 64]);
        assert_eq!(asset.mesh.indices.len(), 6);
        assert_eq!(store.list()[0].normal_strength, Some(1.0));
        assert_eq!(store.list()[0].normal_texture_size, Some([64, 64]));
        assert_eq!(store.list()[0].normal_flip_y, Some(false));
    }

    #[test]
    fn rejects_invalid_normal_map_parameters() {
        let settings = NormalMap {
            texture: "textures/tile-normal.ppm".into(),
            strength: 1.0,
            flip_y: false,
        };
        assert!(settings.validate().is_ok());
        assert!(NormalMap {
            strength: f32::NAN,
            ..settings.clone()
        }
        .validate()
        .is_err());
        assert!(NormalMap {
            strength: 2.1,
            ..settings.clone()
        }
        .validate()
        .is_err());
        assert!(NormalMap {
            texture: String::new(),
            ..settings
        }
        .validate()
        .is_err());
    }

    #[test]
    fn scalar_material_settings_validate_texture_availability() {
        let settings = MaterialSettings::default();
        assert!(settings.validate(false).is_ok());
        let mapped = MaterialSettings {
            normal_strength: 1.0,
            ..settings
        };
        assert!(mapped.validate(true).is_ok());
        assert!(mapped.validate(false).is_err());
        assert!(MaterialSettings {
            tint: [2.0; 4],
            ..settings
        }
        .validate(true)
        .is_err());
        assert!(MaterialSettings {
            pbr: Some(PbrMaterial {
                metallic: 0.5,
                roughness: 0.0,
                emissive: [0.0; 3]
            }),
            ..settings
        }
        .validate(true)
        .is_err());
    }

    #[test]
    fn reflected_metadata() {
        let mut engine = Engine::new();
        engine.add(AssetPlugin).unwrap();
        let store = engine.services_mut().get_mut::<AssetStore>().unwrap();
        store.load(Path::new(ROOT), Path::new("demo.json")).unwrap();
        let metadata = engine.invoke("assets.list", json!({})).unwrap();
        assert_eq!(metadata[0]["texture_size"], json!([8, 8]));
        assert!(metadata[0].get("mesh").is_none());
    }
}
