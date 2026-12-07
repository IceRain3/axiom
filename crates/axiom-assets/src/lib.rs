//! CPU-side asset import, validation and shared resource cache.
#![forbid(unsafe_code)]

mod import;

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
const MAX_ASSETS: usize = 16;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub mesh: String,
    pub texture: String,
    pub tint: [f32; 4],
}

#[derive(Debug)]
pub struct Asset {
    pub mesh: Mesh,
    pub texture: Texture,
    pub material: Manifest,
}

#[derive(Debug, Serialize)]
pub struct AssetInfo {
    pub id: u32,
    pub vertices: usize,
    pub triangles: usize,
    pub texture_size: [u32; 2],
    pub tint: [f32; 4],
}

impl Asset {
    fn info(&self, id: u32) -> AssetInfo {
        AssetInfo {
            id,
            vertices: self.mesh.vertices.len(),
            triangles: self.mesh.indices.len() / 3,
            texture_size: [self.texture.width, self.texture.height],
            tint: self.material.tint,
        }
    }
}

/// Host-owned cache. IDs are local to this cache and never recycled.
#[derive(Default)]
pub struct AssetStore {
    paths: BTreeMap<PathBuf, u32>,
    entries: BTreeMap<u32, Arc<Asset>>,
    next_id: u32,
}

impl AssetStore {
    /// Load a manifest relative to a trusted root. All referenced files are root-relative.
    /// No filesystem commands are exposed to the engine's external agent interface.
    pub fn load(&mut self, root: &Path, manifest: &Path) -> Result<u32> {
        let root = root.canonicalize().map_err(import::io_error)?;
        let path = import::resolve(&root, manifest)?;
        if let Some(id) = self.paths.get(&path) {
            return Ok(*id);
        }
        if self.entries.len() >= MAX_ASSETS {
            return Err(Error("asset cache limit reached".into()));
        }
        let material: Manifest = serde_json::from_slice(&import::read(&path, 16_384)?)
            .map_err(|error| Error(error.to_string()))?;
        if material.tint.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(Error("invalid material tint".into()));
        }
        let mesh_path = import::resolve(&root, Path::new(&material.mesh))?;
        let texture_path = import::resolve(&root, Path::new(&material.texture))?;
        let mesh = decode_mesh(&import::read(&mesh_path, 8 * 1024 * 1024)?)?;
        let texture = decode_texture(&import::read(&texture_path, 16 * 1024 * 1024)?)?;
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error("asset IDs exhausted".into()))?;
        self.entries.insert(
            id,
            Arc::new(Asset {
                mesh,
                texture,
                material,
            }),
        );
        self.paths.insert(path, id);
        self.next_id = id;
        Ok(id)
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
        context.command(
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
        assert_eq!(info.texture_size, [8, 8]);
        assert!(store
            .load(Path::new(ROOT), Path::new("../Cargo.toml"))
            .is_err());
        assert_eq!(store.list().len(), 1);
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
