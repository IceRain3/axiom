//! Transactions for mesh-independent surface material assignments.
use super::Project;
use axiom_assets::surfaces::{validate_name, SurfaceMaterial};
use axiom_core::{Error, Result};
use std::path::Path;

impl Project {
    pub(crate) fn validate_surfaces(&self) -> Result<()> {
        self.surfaces.validate()?;
        for id in self.surfaces.assignments.keys() {
            if !self
                .scene
                .nodes
                .iter()
                .any(|node| node.id == *id && node.asset.is_some())
            {
                return Err(Error("material assignment requires a mesh object".into()));
            }
        }
        self.surfaces.validate_batches(
            self.visual.materials.len(),
            self.scene
                .nodes
                .iter()
                .filter_map(|node| Some((node.id, node.asset.as_deref()?))),
        )
    }

    pub(crate) fn validate_surface_assets(&self, root: &Path) -> Result<()> {
        for (name, material) in &self.surfaces.materials {
            material
                .load_textures(root)
                .map_err(|error| Error(format!("{name}: {error}")))?;
            axiom_render::shader::surface_shader(root, material)
                .map_err(|error| Error(format!("{name}: {error}")))?;
        }
        Ok(())
    }

    /// Add a reusable named material and assign it to an object.
    pub fn stage_new_material(
        &self,
        id: u32,
        name: String,
        material: SurfaceMaterial,
    ) -> Result<Self> {
        validate_name(&name)?;
        if self.surfaces.materials.contains_key(&name) {
            return Err(Error("material name already exists".into()));
        }
        let mut candidate = self.clone();
        candidate.surfaces.materials.insert(name.clone(), material);
        candidate.surfaces.assignments.insert(id, name);
        candidate.validated_scene()?;
        Ok(candidate)
    }

    pub fn stage_assign_material(&self, id: u32, name: Option<String>) -> Result<Self> {
        if !self
            .scene
            .nodes
            .iter()
            .any(|node| node.id == id && node.asset.is_some())
        {
            return Err(Error("material assignment requires a mesh object".into()));
        }
        let mut candidate = self.clone();
        if let Some(name) = name {
            candidate.surfaces.assignments.insert(id, name);
        } else {
            candidate.surfaces.assignments.remove(&id);
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Edit one shared material, leaving every mesh and other material unchanged.
    pub fn stage_edit_material(&self, name: &str, material: SurfaceMaterial) -> Result<Self> {
        let mut candidate = self.clone();
        *candidate
            .surfaces
            .materials
            .get_mut(name)
            .ok_or_else(|| Error("unknown material".into()))? = material;
        candidate.validated_scene()?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_assets::builtin::Primitive;
    use axiom_scene::{Document, Node, Scene, Transform};

    #[test]
    fn named_materials_are_independent_of_meshes_and_roundtrip() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let scene = Scene::new(Document {
            version: 1,
            nodes: (1..=2)
                .map(|id| Node {
                    id,
                    name: format!("Cube {id}"),
                    parent: None,
                    transform: Transform::default(),
                    asset: Some(Primitive::Cube.path().into()),
                })
                .collect(),
        })
        .unwrap();
        let project = Project::from_scene(&root, &scene, None, None).unwrap();
        let material = SurfaceMaterial {
            tint: [0.2, 0.3, 0.4, 1.0],
            metallic_map: Some("textures/checker.ppm".into()),
            ..Default::default()
        };
        let project = project
            .stage_new_material(1, "Metal".into(), material.clone())
            .unwrap();
        assert_eq!(project.surfaces.for_node(1), Some(&material));
        assert!(project.surfaces.for_node(2).is_none());
        assert_eq!(project.scene, *scene.document());
        project.validate_assets(&root).unwrap();
        let restored = Project::from_json(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert_eq!(restored.surfaces, project.surfaces);
        let shared = project
            .stage_assign_material(2, Some("Metal".into()))
            .unwrap();
        assert_eq!(shared.surfaces.for_node(2), Some(&material));
        let (deleted, _) = shared.stage_delete(1).unwrap();
        assert!(deleted.surfaces.for_node(1).is_none());
        assert_eq!(deleted.surfaces.for_node(2), Some(&material));
        assert!(project
            .stage_assign_material(2, Some("missing".into()))
            .is_err());
    }
}
