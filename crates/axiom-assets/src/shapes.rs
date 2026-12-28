//! Shapes of a mesh (blend shapes, morph targets): how its vertices are moved
//! for a smile or a blink, to be mixed by weights. A file beside the mesh
//! (`.ashapes`) named by its manifest.
use crate::cache::SharedFiles;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, LazyLock};

pub const SHAPES_VERSION: u32 = 1;
const MAX_FILE: u64 = 512 << 20;

/// One shape: only the vertices it moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshShape {
    pub name: String,
    /// How much of it there is unless somebody says otherwise, 0 to 1.
    #[serde(default)]
    pub weight: f32,
    /// In the order of the mesh.
    pub vertices: Vec<u32>,
    /// How far each of them goes.
    pub positions: Vec<[f32; 3]>,
    /// How its normal changes; empty: it stays.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub normals: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshShapes {
    pub version: u32,
    pub shapes: Vec<MeshShape>,
}

impl MeshShapes {
    /// `vertices`: how many the mesh has.
    pub fn validate(&self, vertices: usize) -> Result<()> {
        if self.version != SHAPES_VERSION {
            return Err(Error("unsupported version of mesh shapes".into()));
        }
        for shape in &self.shapes {
            let numbers = shape.positions.iter().chain(&shape.normals).flatten();
            let sound = !shape.name.trim().is_empty()
                && shape.weight.is_finite()
                && shape.positions.len() == shape.vertices.len()
                && (shape.normals.is_empty() || shape.normals.len() == shape.vertices.len())
                && shape.vertices.iter().all(|at| (*at as usize) < vertices)
                && numbers
                    .into_iter()
                    .all(|value| value.is_finite() && value.abs() <= 1e6);
            if !sound {
                return Err(Error(format!(
                    "the shape {} does not fit its mesh of {vertices} vertices",
                    shape.name
                )));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let told = |error: std::io::Error| Error(error.to_string());
        let size = std::fs::metadata(path).map_err(told)?.len();
        if size > MAX_FILE {
            return Err(Error(format!(
                "the shapes take {} MiB of at most {}: use fewer of them",
                size >> 20,
                MAX_FILE >> 20
            )));
        }
        let bytes = std::fs::read(path).map_err(told)?;
        serde_json::from_slice(&bytes)
            .map_err(|error| Error(format!("invalid mesh shapes: {error}")))
    }

    /// The file of a project; read once while somebody has it.
    pub fn shared(root: &Path, path: &str) -> Result<Arc<Self>> {
        static SHARED: LazyLock<SharedFiles<MeshShapes>> = LazyLock::new(Default::default);
        let file = crate::resolve_file(root, Path::new(path))?;
        SHARED.get(&file, || {
            let shapes = Self::load(&file);
            let shapes = shapes.map_err(|error| Error(format!("{path}: {}", error.0)))?;
            Ok((shapes, Vec::new()))
        })
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.shapes.iter().position(|shape| shape.name == name)
    }
}
