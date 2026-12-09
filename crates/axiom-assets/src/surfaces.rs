//! Mesh-independent, named surface materials shared by editor and player.
use super::{import, Asset, MaterialSettings, Mesh, NormalMap, PbrMaterial, Texture, MAX_ASSETS};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceShader {
    #[default]
    Standard,
    Legacy,
    Unlit,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceMaterial {
    pub shader: SurfaceShader,
    pub custom_shader: Option<String>,
    pub albedo: Option<String>,
    pub normal: Option<String>,
    pub metallic_map: Option<String>,
    pub roughness_map: Option<String>,
    pub tint: [f32; 4],
    pub pbr: PbrMaterial,
    pub normal_strength: f32,
    pub normal_flip_y: bool,
}

impl Default for SurfaceMaterial {
    fn default() -> Self {
        Self {
            shader: SurfaceShader::Standard,
            custom_shader: None,
            albedo: None,
            normal: None,
            metallic_map: None,
            roughness_map: None,
            tint: [1.0; 4],
            pbr: PbrMaterial {
                metallic: 0.0,
                roughness: 0.5,
                emissive: [0.0; 3],
            },
            normal_strength: 1.0,
            normal_flip_y: false,
        }
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 80
        || name.trim() != name
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return Err(Error("invalid material name".into()));
    }
    Ok(())
}

pub fn validate_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Error(
            "material resource must be a relative asset path".into(),
        ));
    }
    Ok(())
}

pub fn resource_path(root: &Path, path: &str) -> Result<std::path::PathBuf> {
    validate_path(path)?;
    let root = root.canonicalize().map_err(import::io_error)?;
    import::resolve(&root, Path::new(path))
}

fn read_texture(root: &Path, path: &str) -> Result<Texture> {
    let path = resource_path(root, path)?;
    super::decode_texture(&import::read(&path, 16 * 1024 * 1024)?)
}

pub struct SurfaceTextures {
    pub albedo: Texture,
    pub normal: Option<Texture>,
    pub metallic: Option<Texture>,
    pub roughness: Option<Texture>,
}

impl SurfaceMaterial {
    pub fn settings(&self) -> MaterialSettings {
        MaterialSettings {
            tint: self.tint,
            pbr: matches!(self.shader, SurfaceShader::Standard | SurfaceShader::Custom)
                .then_some(self.pbr),
            normal_strength: if self.normal.is_some() {
                self.normal_strength
            } else {
                0.0
            },
            normal_flip_y: self.normal.is_some() && self.normal_flip_y,
        }
    }

    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        [
            &self.albedo,
            &self.normal,
            &self.metallic_map,
            &self.roughness_map,
            &self.custom_shader,
        ]
        .into_iter()
        .filter_map(|path| path.as_deref())
    }

    pub fn validate(&self) -> Result<()> {
        self.pbr.validate()?;
        if !(0.0..=2.0).contains(&self.normal_strength) {
            return Err(Error("invalid material normal strength".into()));
        }
        self.settings().validate(self.normal.is_some())?;
        if (self.shader == SurfaceShader::Custom) != self.custom_shader.is_some() {
            return Err(Error("custom shader requires a WGSL resource".into()));
        }
        for path in self.dependencies() {
            validate_path(path)?;
        }
        if self
            .custom_shader
            .as_ref()
            .is_some_and(|path| !path.ends_with(".wgsl"))
        {
            return Err(Error("expected a .wgsl shader extension".into()));
        }
        Ok(())
    }

    pub fn load_textures(&self, root: &Path) -> Result<SurfaceTextures> {
        self.validate()?;
        let read = |path: &Option<String>| {
            path.as_deref()
                .map(|path| read_texture(root, path))
                .transpose()
        };
        Ok(SurfaceTextures {
            albedo: read(&self.albedo)?.unwrap_or_else(Texture::white),
            normal: read(&self.normal)?,
            metallic: read(&self.metallic_map)?,
            roughness: read(&self.roughness_map)?,
        })
    }

    /// Keep the mesh unchanged; replace only its appearance for this batch.
    pub fn resolve(&self, root: &Path, mesh_asset: &Asset) -> Result<ResolvedSurface> {
        let textures = self.load_textures(root)?;
        let settings = self.settings();
        let asset = Asset {
            mesh: Mesh {
                vertices: mesh_asset.mesh.vertices.clone(),
                indices: mesh_asset.mesh.indices.clone(),
            },
            texture: textures.albedo,
            normal_texture: textures.normal,
            material: super::Manifest {
                mesh: mesh_asset.material.mesh.clone(),
                texture: self
                    .albedo
                    .clone()
                    .unwrap_or_else(|| "builtin-white".into()),
                tint: settings.tint,
                pbr: settings.pbr,
                normal_map: self.normal.as_ref().map(|texture| NormalMap {
                    texture: texture.clone(),
                    strength: self.normal_strength,
                    flip_y: self.normal_flip_y,
                }),
            },
        };
        asset.validate()?;
        Ok(ResolvedSurface {
            asset,
            metallic: textures.metallic,
            roughness: textures.roughness,
        })
    }
}

pub struct ResolvedSurface {
    pub asset: Asset,
    pub metallic: Option<Texture>,
    pub roughness: Option<Texture>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialLibrary {
    pub materials: BTreeMap<String, SurfaceMaterial>,
    pub assignments: BTreeMap<u32, String>,
}

impl MaterialLibrary {
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty() && self.assignments.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        if self.materials.len() > MAX_ASSETS || self.assignments.len() > 4096 {
            return Err(Error("material library limit exceeded".into()));
        }
        for (name, material) in &self.materials {
            validate_name(name)?;
            material.validate()?;
        }
        if self
            .assignments
            .values()
            .any(|name| !self.materials.contains_key(name))
        {
            return Err(Error("unknown assigned material".into()));
        }
        Ok(())
    }

    pub fn for_node(&self, node: u32) -> Option<&SurfaceMaterial> {
        self.materials.get(self.assignments.get(&node)?)
    }

    // NUL is excluded from all authored asset paths and material names.
    pub fn key<'a>(&self, path: &'a str, node: u32) -> Cow<'a, str> {
        match self.assignments.get(&node) {
            Some(name) => Cow::Owned(format!("{path}\0{name}")),
            None => Cow::Borrowed(path),
        }
    }

    pub fn validate_batches<'a>(
        &self,
        base: usize,
        nodes: impl Iterator<Item = (u32, &'a str)>,
    ) -> Result<()> {
        let variants: BTreeSet<_> = nodes
            .filter(|(id, _)| self.assignments.contains_key(id))
            .map(|(id, path)| self.key(path, id).into_owned())
            .collect();
        if base + variants.len() > MAX_ASSETS {
            return Err(Error("mesh/material batch limit exceeded".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_replaces_appearance_not_geometry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let base = super::super::builtin::Primitive::Cube.asset().unwrap();
        let material = SurfaceMaterial {
            tint: [0.3, 0.4, 0.5, 1.0],
            metallic_map: Some("textures/checker.ppm".into()),
            ..Default::default()
        };
        let resolved = material.resolve(&root, &base).unwrap();
        assert_eq!(resolved.asset.mesh.indices, base.mesh.indices);
        assert_eq!(resolved.asset.mesh.vertices.len(), base.mesh.vertices.len());
        assert_eq!(resolved.asset.material.tint, material.tint);
        assert!(resolved.metallic.is_some());
        assert!(resolved.roughness.is_none());
        assert!(validate_path("../bad.ppm").is_err());
    }
}
