//! CPU-side asset import, validation and shared resource cache.
#![forbid(unsafe_code)]

pub mod catalog;
mod import;

#[cfg(feature = "gltf-import")]
pub mod gltf_import;

use axiom_core::{Error, Plugin, PluginContext, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use import::{decode_mesh, decode_texture};

pub const MAX_TEXTURE_SIDE: u32 = 2048;
pub const MAX_VERTICES: usize = 250_000;
pub const MAX_INDICES: usize = 750_000;
pub const MAX_ASSETS: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

#[derive(Debug)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

#[derive(Debug)]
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
            return Err(Error("invalid RGBA texture dimensions or data".into()));
        }
        Ok(())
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
}

/// Editable scalar material properties. Texture references remain immutable.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSettings {
    pub tint: [f32; 4],
    pub pbr: Option<PbrMaterial>,
    pub normal_strength: f32,
    pub normal_flip_y: bool,
}

impl Default for MaterialSettings {
    fn default() -> Self {
        Self {
            tint: [1.0; 4],
            pbr: None,
            normal_strength: 0.0,
            normal_flip_y: false,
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
        }
    }

    pub fn validate(&self, has_normal: bool) -> Result<()> {
        if self.tint.iter().any(|v| !(0.0..=1.0).contains(v))
            || !(0.0..=2.0).contains(&self.normal_strength)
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
    pub texture: Texture,
    pub normal_texture: Option<Texture>,
    pub material: Manifest,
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
    fn info(&self, id: u32) -> AssetInfo {
        AssetInfo {
            id,
            vertices: self.mesh.vertices.len(),
            triangles: self.mesh.indices.len() / 3,
            texture_size: [self.texture.width, self.texture.height],
            tint: self.material.tint,
            pbr: self.material.pbr,
            normal_texture_size: self.normal_texture.as_ref().map(|t| [t.width, t.height]),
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
}

impl AssetStore {
    /// Load a manifest relative to a trusted root. All referenced files are root-relative.
    /// No filesystem commands are exposed to the engine's external agent interface.
    pub fn load(&mut self, root: &Path, manifest: &Path) -> Result<u32> {
        let root = root.canonicalize().map_err(import::io_error)?;
        let path = import::resolve(&root, manifest)?;
        let key = (root, path);
        if let Some(id) = self.paths.get(&key) {
            return Ok(*id);
        }
        if self.entries.len() >= MAX_ASSETS {
            return Err(Error("asset cache limit reached".into()));
        }
        let asset = Self::decode(&key.0, &key.1)?;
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
        let path = import::resolve(&root, manifest)?;
        let key = (root, path);
        if let Some(&id) = self.paths.get(&key) {
            let asset = Self::decode(&key.0, &key.1)?;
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
        self.entries
            .remove(&id)
            .ok_or_else(|| Error("unknown asset ID".into()))?;
        self.paths.retain(|_, cached| *cached != id);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn decode(root: &Path, path: &Path) -> Result<Arc<Asset>> {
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
        let mesh = decode_mesh(&import::read(&mesh_path, 8 * 1024 * 1024)?)?;
        let texture = decode_texture(&import::read(&texture_path, 16 * 1024 * 1024)?)?;
        let normal_texture = if let Some(normal) = &material.normal_map {
            normal.validate()?;
            let path = import::resolve(root, Path::new(&normal.texture))?;
            Some(decode_texture(&import::read(&path, 16 * 1024 * 1024)?)?)
        } else {
            None
        };
        Ok(Arc::new(Asset {
            mesh,
            texture,
            normal_texture,
            material,
        }))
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

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets");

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
    fn unload_releases_cache_slot_without_reusing_ids() {
        let mut store = AssetStore::default();
        let root = Path::new(ROOT);
        let path = Path::new("demo.json");
        let id = store.load(root, path).unwrap();
        let held = store.get(id).unwrap();
        store.unload(id).unwrap();
        assert!(store.is_empty());
        assert!(store.get(id).is_err());
        assert!(store.unload(id).is_err());
        assert!(!held.mesh.indices.is_empty());
        for _ in 0..MAX_ASSETS * 2 {
            let fresh = store.load(root, path).unwrap();
            assert!(fresh > id);
            assert_eq!(store.len(), 1);
            store.unload(fresh).unwrap();
        }
        let fresh = store.load(root, path).unwrap();
        assert!(!Arc::ptr_eq(&held, &store.get(fresh).unwrap()));
    }

    #[test]
    fn reload_publishes_only_valid_assets_and_keeps_id() {
        let root = std::env::temp_dir().join(format!(
            "axiom-asset-reload-{}",
            std::process::id()
        ));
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
        assert_eq!([normal.width, normal.height], [64, 64]);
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
