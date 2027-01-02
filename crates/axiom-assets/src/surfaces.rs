//! Mesh-independent, named surface materials shared by editor and player.
use super::{import, Asset, Blend, MaterialSettings, Mesh, NormalMap, PbrMaterial, Picture, Sides};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path};
use std::sync::Arc;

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
    /// The colour of its own light, times `pbr.emissive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_map: Option<String>,
    /// How much of the light from all around gets there, by its red.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_map: Option<String>,
    pub tint: [f32; 4],
    pub pbr: PbrMaterial,
    pub normal_strength: f32,
    pub normal_flip_y: bool,
    #[serde(default, skip_serializing_if = "Sides::is_front")]
    pub sides: Sides,
    #[serde(default, skip_serializing_if = "Blend::is_opaque")]
    pub blend: Blend,
    /// See [`Blend::Cutout`].
    #[serde(default = "super::cutoff", skip_serializing_if = "super::is_cutoff")]
    pub cutoff: f32,
    /// Numbers for a custom shader (`material.values`).
    #[serde(default, skip_serializing_if = "super::is_zero")]
    pub values: [f32; 4],
    /// How often the pictures are there across and down, and how far they
    /// are shifted, in pictures.
    #[serde(default = "super::once", skip_serializing_if = "super::is_once")]
    pub tiling: [f32; 2],
    #[serde(default, skip_serializing_if = "super::is_unmoved")]
    pub offset: [f32; 2],
    /// How matte the surface is made, 0 to 1: at 1 all of it is as rough as
    /// can be, whatever its number and picture say.
    #[serde(default, skip_serializing_if = "super::is_nothing")]
    pub matte: f32,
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
            emissive_map: None,
            occlusion_map: None,
            tint: [1.0; 4],
            pbr: PbrMaterial {
                metallic: 0.0,
                roughness: 0.5,
                emissive: [0.0; 3],
            },
            normal_strength: 1.0,
            normal_flip_y: false,
            sides: Sides::Front,
            blend: Blend::Opaque,
            cutoff: super::CUTOFF,
            values: [0.0; 4],
            tiling: super::once(),
            offset: [0.0; 2],
            matte: 0.0,
        }
    }
}

/// Extension of material files; a library key ending in `.amat` is the
/// asset path of the file its definition was read from.
pub const MATERIAL_EXTENSION: &str = "amat";

pub fn is_material_file(name: &str) -> bool {
    name.len() > MATERIAL_EXTENSION.len() + 1
        && name
            .get(name.len() - MATERIAL_EXTENSION.len() - 1..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(".amat"))
}

/// A material file on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialFile {
    pub version: u32,
    pub material: SurfaceMaterial,
}

pub const MATERIAL_FILE_VERSION: u32 = 1;
const MAX_MATERIAL_FILE_BYTES: u64 = 64 * 1024;

impl MaterialFile {
    pub fn new(material: SurfaceMaterial) -> Self {
        Self {
            version: MATERIAL_FILE_VERSION,
            material,
        }
    }

    /// Read and validate `path` (relative to `root`).
    pub fn load(root: &Path, path: &str) -> Result<SurfaceMaterial> {
        if !is_material_file(path) {
            return Err(Error(format!("{path} is not a .amat material file")));
        }
        let file = resource_path(root, path)?;
        let bytes = import::read(&file, MAX_MATERIAL_FILE_BYTES)?;
        let parsed: Self =
            serde_json::from_slice(&bytes).map_err(|error| Error(format!("{path}: {error}")))?;
        if parsed.version != MATERIAL_FILE_VERSION {
            return Err(Error(format!("{path}: unsupported material file version")));
        }
        parsed.material.validate()?;
        Ok(parsed.material)
    }

    /// Write `path` (relative to `root`) atomically.
    pub fn save(root: &Path, path: &str, material: &SurfaceMaterial) -> Result<()> {
        if !is_material_file(path) {
            return Err(Error(format!("{path} is not a .amat material file")));
        }
        validate_path(path)?;
        material.validate()?;
        let file = root.join(path);
        let text = serde_json::to_string_pretty(&Self::new(material.clone()))
            .map_err(|error| Error(error.to_string()))?;
        let temporary = file.with_extension("amat.tmp");
        std::fs::write(&temporary, text + "\n").map_err(import::io_error)?;
        std::fs::rename(&temporary, &file).map_err(import::io_error)
    }
}

/// A material key: a plain name, or the asset path of a material file.
pub fn validate_key(name: &str) -> Result<()> {
    if is_material_file(name) {
        validate_path(name)
    } else {
        validate_name(name)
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

fn read_texture(root: &Path, path: &str) -> Result<Arc<Picture>> {
    resource_path(root, path)
        .and_then(|file| Picture::read(&file))
        .map_err(|error| Error(format!("the picture {path}: {}", error.0)))
}

pub struct SurfaceTextures {
    pub albedo: Arc<Picture>,
    pub normal: Option<Arc<Picture>>,
    pub maps: super::Maps,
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
            sides: self.sides,
            blend: self.blend,
            cutoff: self.cutoff,
            values: self.values,
            tiling: self.tiling,
            offset: self.offset,
            matte: self.matte,
        }
    }

    /// Its pictures but for the colour and the normals.
    fn maps(&self) -> super::MapNames {
        super::MapNames {
            metallic: self.metallic_map.clone(),
            roughness: self.roughness_map.clone(),
            emissive: self.emissive_map.clone(),
            occlusion: self.occlusion_map.clone(),
        }
    }

    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        [
            &self.albedo,
            &self.normal,
            &self.metallic_map,
            &self.roughness_map,
            &self.emissive_map,
            &self.occlusion_map,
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
            albedo: read(&self.albedo)?.unwrap_or_else(Picture::white),
            normal: read(&self.normal)?,
            maps: self.maps().read(|path| read_texture(root, path))?,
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
            maps: textures.maps,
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
                maps: self.maps(),
                skin: mesh_asset.material.skin.clone(),
                shapes: mesh_asset.material.shapes.clone(),
                sides: self.sides,
                blend: self.blend,
                cutoff: self.cutoff,
                values: self.values,
            },
        };
        asset.validate()?;
        Ok(ResolvedSurface { asset })
    }
}

pub struct ResolvedSurface {
    pub asset: Asset,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialLibrary {
    pub materials: BTreeMap<String, SurfaceMaterial>,
    pub assignments: BTreeMap<u32, String>,
}

impl MaterialLibrary {
    /// Read all pictures of the materials at once, on the threads there are.
    /// Whoever asks for one of them gets it, as long as these are kept. What
    /// cannot be read is left out: that is told when it is asked for.
    pub fn read_pictures(&self, root: &Path) -> Vec<Arc<Picture>> {
        use rayon::prelude::*;
        let all = self.materials.values().flat_map(|material| {
            let shader = material.custom_shader.as_deref();
            let all = material.dependencies();
            all.filter(move |path| Some(*path) != shader)
        });
        let all: std::collections::BTreeSet<&str> = all.collect();
        let all: Vec<&str> = all.into_iter().collect();
        all.into_par_iter()
            .filter_map(|path| read_texture(root, path).ok())
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.materials.is_empty() && self.assignments.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        for (name, material) in &self.materials {
            validate_key(name)?;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn material_files_round_trip_and_reject_bad_paths() {
        let root = std::env::temp_dir().join(format!("axiom-amat-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Materials")).unwrap();
        let material = SurfaceMaterial {
            tint: [0.2, 0.4, 0.6, 1.0],
            ..Default::default()
        };
        MaterialFile::save(&root, "Materials/Blue.amat", &material).unwrap();
        assert_eq!(
            MaterialFile::load(&root, "Materials/Blue.amat").unwrap(),
            material
        );
        assert!(MaterialFile::load(&root, "Materials/Missing.amat").is_err());
        assert!(MaterialFile::save(&root, "../Blue.amat", &material).is_err());
        assert!(MaterialFile::save(&root, "Materials/Blue.json", &material).is_err());
        assert!(is_material_file("A/B.AMAT") && !is_material_file(".amat"));
        assert!(validate_key("Materials/Blue.amat").is_ok());
        assert!(validate_key("Steel").is_ok() && validate_key("a/b").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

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
        assert!(resolved.asset.maps.metallic.is_some());
        assert!(resolved.asset.maps.roughness.is_none());
        assert!(validate_path("../bad.ppm").is_err());
    }

    #[test]
    fn a_material_is_no_matter_unless_told() {
        let mut material = SurfaceMaterial::default();
        let before = serde_json::to_value(&material).unwrap();
        assert!(before.get("matte").is_none());
        let old: SurfaceMaterial = serde_json::from_value(before).unwrap();
        assert_eq!(old.settings().matte, 0.0);
        material.matte = 0.4;
        let text = serde_json::to_string(&material).unwrap();
        let again: SurfaceMaterial = serde_json::from_str(&text).unwrap();
        assert_eq!(again.settings().matte, 0.4);
        material.matte = 1.5;
        assert!(material.validate().is_err());
    }

    #[test]
    fn materials_of_before_open_and_show_their_front() {
        let mut old = serde_json::to_value(SurfaceMaterial::default()).unwrap();
        assert!(old.get("sides").is_none(), "nothing new in old files");
        let front: SurfaceMaterial = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(front.settings().sides, Sides::Front);
        old["sides"] = serde_json::json!("both");
        let both: SurfaceMaterial = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(both.settings().sides, Sides::Both);
        old["sides"] = serde_json::json!("none");
        assert!(serde_json::from_value::<SurfaceMaterial>(old).is_err());
    }
}
