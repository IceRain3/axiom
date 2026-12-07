//! Host-owned appearance sidecar; no source asset or scene mutation.
use axiom_assets::MaterialSettings;
use axiom_core::{Error, Result};
use axiom_render::lighting::LightRig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

const MAX_BYTES: u64 = 65536;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Appearance {
    pub version: u32,
    pub materials: BTreeMap<String, MaterialSettings>,
    pub lighting: LightRig,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            version: 1,
            materials: BTreeMap::new(),
            lighting: LightRig::default(),
        }
    }
}

impl Appearance {
    pub fn validate(&self, assets: &BTreeMap<String, bool>) -> Result<()> {
        if self.version != 1 || self.materials.len() > 16 {
            return Err(Error("invalid appearance version or material limit".into()));
        }
        self.lighting.validate()?;
        for (path, settings) in &self.materials {
            let has_normal = assets
                .get(path)
                .ok_or_else(|| Error(format!("appearance references unknown asset: {path}")))?;
            settings.validate(*has_normal)?;
        }
        Ok(())
    }

    pub fn from_json(bytes: &[u8], assets: &BTreeMap<String, bool>) -> Result<Self> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("appearance exceeds byte limit".into()));
        }
        let appearance: Self =
            serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        appearance.validate(assets)?;
        Ok(appearance)
    }

    pub fn load(path: &Path, assets: &BTreeMap<String, bool>) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|e| Error(e.to_string()))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error(e.to_string()))?;
        Self::from_json(&bytes, assets)
    }

    pub fn save_new(&self, path: &Path, assets: &BTreeMap<String, bool>) -> Result<()> {
        self.validate(assets)?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| Error(e.to_string()))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error("appearance exceeds byte limit".into()));
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| Error(e.to_string()))?
            .write_all(&bytes)
            .map_err(|e| Error(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_roundtrip_and_rejects_unknown_assets() {
        let assets = BTreeMap::from([("demo.json".into(), false)]);
        let mut appearance = Appearance::default();
        appearance.materials.insert(
            "demo.json".into(),
            MaterialSettings {
                tint: [0.2, 0.4, 0.8, 1.0],
                ..Default::default()
            },
        );
        let bytes = serde_json::to_vec(&appearance).unwrap();
        assert_eq!(Appearance::from_json(&bytes, &assets).unwrap(), appearance);
        assert!(Appearance::from_json(&bytes, &BTreeMap::new()).is_err());
        appearance
            .materials
            .get_mut("demo.json")
            .unwrap()
            .normal_strength = 1.0;
        assert!(appearance.validate(&assets).is_err());
    }

    #[test]
    fn appearance_rejects_invalid_light_and_version() {
        let assets = BTreeMap::new();
        let mut appearance = Appearance {
            version: 2,
            ..Default::default()
        };
        assert!(appearance.validate(&assets).is_err());
        appearance.version = 1;
        appearance.lighting.directional.direction = [0.0; 3];
        assert!(appearance.validate(&assets).is_err());
    }
}
