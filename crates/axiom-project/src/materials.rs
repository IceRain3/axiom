//! Transactions for mesh-independent surface material assignments.
use super::Project;
use axiom_assets::surfaces::{is_material_file, validate_name, MaterialFile, SurfaceMaterial};
use axiom_core::{Error, Result};
use std::path::Path;

/// The material as its file has it; the copy stays when there is none.
fn refresh(root: &Path, name: &str, copy: &mut SurfaceMaterial) -> bool {
    match MaterialFile::load(root, name) {
        Ok(file) if file != *copy => {
            *copy = file;
            true
        }
        _ => false,
    }
}

impl crate::ObjectClip {
    pub(crate) fn refresh_material_files(&mut self, root: &Path) {
        for (name, copy) in &mut self.materials {
            if is_material_file(name) {
                refresh(root, name, copy);
            }
        }
    }
}

impl Project {
    pub(crate) fn validate_surfaces(&self) -> Result<()> {
        self.surfaces.validate()?;
        let nodes = self.nodes_by_id();
        for id in self.surfaces.assignments.keys() {
            if !nodes.get(id).is_some_and(|node| node.asset.is_some()) {
                return Err(Error("material assignment requires a mesh object".into()));
            }
        }
        Ok(())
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

    /// The shaders of the game its materials wear. One with an error is left
    /// out: that is told when it is drawn with.
    pub fn shaders(&self, root: &Path) -> Vec<axiom_render::shader::CustomShader> {
        let all = self.surfaces.materials.values();
        all.filter_map(|material| axiom_render::shader::surface_shader(root, material).ok()?)
            .collect()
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
        candidate.prune_material_files();
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Assign a material file, keeping a copy of its definition in the
    /// scene (built games and the renderer read that copy).
    pub fn stage_assign_material_file(
        &self,
        id: u32,
        path: &str,
        material: SurfaceMaterial,
    ) -> Result<Self> {
        if !is_material_file(path) {
            return Err(Error(format!("{path} is not a .amat material file")));
        }
        let mut candidate = self.clone();
        candidate
            .surfaces
            .materials
            .insert(path.to_owned(), material);
        candidate.stage_assign_material(id, Some(path.to_owned()))
    }

    /// Material files no object uses are not kept in the scene.
    fn prune_material_files(&mut self) {
        let used: std::collections::BTreeSet<String> =
            self.surfaces.assignments.values().cloned().collect();
        self.surfaces
            .materials
            .retain(|name, _| !is_material_file(name) || used.contains(name));
    }

    /// Material files used by the scene, by asset path.
    pub fn material_files(&self) -> impl Iterator<Item = &str> {
        self.surfaces
            .materials
            .keys()
            .map(String::as_str)
            .filter(|name| is_material_file(name))
    }

    /// Material files as they are now, for a game: the copies in a scene are
    /// for when the files are gone. None when nothing is different.
    pub(crate) fn with_material_files(&self, root: &Path) -> Option<Self> {
        let mut materials = self.surfaces.materials.clone();
        let mut changed = false;
        for (name, copy) in &mut materials {
            changed |= is_material_file(name) && refresh(root, name, copy);
        }
        changed.then(|| {
            let mut out = self.clone();
            out.surfaces.materials = materials;
            out
        })
    }

    /// Re-read every used material file. A file that cannot be read keeps
    /// its last copy; the errors are returned beside the refreshed project.
    pub fn refresh_material_files(&self, root: &Path) -> (Self, Vec<String>) {
        let mut candidate = self.clone();
        let mut errors = Vec::new();
        let paths: Vec<String> = self.material_files().map(str::to_owned).collect();
        for path in paths {
            match MaterialFile::load(root, &path) {
                Ok(material) => {
                    candidate.surfaces.materials.insert(path, material);
                }
                Err(error) => errors.push(error.0),
            }
        }
        if candidate.validated_scene().is_err() {
            return (self.clone(), errors);
        }
        (candidate, errors)
    }

    /// Save an embedded material as a file and point its objects at it.
    pub fn stage_export_material(&self, root: &Path, name: &str, path: &str) -> Result<Self> {
        if is_material_file(name) {
            return Err(Error(format!("{name} is already a file")));
        }
        let material = self
            .surfaces
            .materials
            .get(name)
            .cloned()
            .ok_or_else(|| Error("unknown material".into()))?;
        if root.join(path).exists() {
            return Err(Error(format!("{path} already exists")));
        }
        let mut candidate = self.clone();
        candidate.surfaces.materials.remove(name);
        candidate
            .surfaces
            .materials
            .insert(path.to_owned(), material.clone());
        for assigned in candidate.surfaces.assignments.values_mut() {
            if assigned == name {
                *assigned = path.to_owned();
            }
        }
        candidate.validated_scene()?;
        MaterialFile::save(root, path, &material)?;
        Ok(candidate)
    }

    /// Point uses of a renamed or moved material file at its new path.
    pub fn remap_material_file(&mut self, from: &str, to: &str) {
        if let Some(material) = self.surfaces.materials.remove(from) {
            self.surfaces.materials.insert(to.to_owned(), material);
        }
        for assigned in self.surfaces.assignments.values_mut() {
            if assigned == from {
                *assigned = to.to_owned();
            }
        }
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
    fn material_files_are_assigned_refreshed_exported_and_pruned() {
        let root = std::env::temp_dir().join(format!("axiom-matfiles-{}", std::process::id()));
        std::fs::create_dir_all(root.join("Materials")).unwrap();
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
        let red = SurfaceMaterial {
            tint: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        MaterialFile::save(&root, "Materials/Red.amat", &red).unwrap();
        let path = "Materials/Red.amat";
        let assigned = project
            .stage_assign_material_file(1, path, MaterialFile::load(&root, path).unwrap())
            .unwrap();
        assert_eq!(assigned.surfaces.for_node(1), Some(&red));
        assert_eq!(assigned.material_files().collect::<Vec<_>>(), [path]);
        // An outside edit of the file is picked up on refresh.
        let darker = SurfaceMaterial {
            tint: [0.5, 0.0, 0.0, 1.0],
            ..red.clone()
        };
        MaterialFile::save(&root, path, &darker).unwrap();
        let (refreshed, errors) = assigned.refresh_material_files(&root);
        assert!(errors.is_empty());
        assert_eq!(refreshed.surfaces.for_node(1), Some(&darker));
        // Unassigned file materials leave the scene.
        let cleared = refreshed.stage_assign_material(1, None).unwrap();
        assert!(cleared.material_files().next().is_none());
        // An embedded material becomes a file used by the same objects.
        let named = project
            .stage_new_material(2, "Steel".into(), SurfaceMaterial::default())
            .unwrap();
        let exported = named
            .stage_export_material(&root, "Steel", "Materials/Steel.amat")
            .unwrap();
        assert_eq!(exported.surfaces.assignments[&2], "Materials/Steel.amat");
        assert!(root.join("Materials/Steel.amat").is_file());
        assert!(named
            .stage_export_material(&root, "Steel", "Materials/Steel.amat")
            .is_err());
        let mut moved = exported.clone();
        moved.remap_material_file("Materials/Steel.amat", "Shared/Steel.amat");
        assert_eq!(moved.surfaces.assignments[&2], "Shared/Steel.amat");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Every object may have a material of its own.
    #[test]
    fn a_scene_has_as_many_materials_as_it_needs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let node = |id| Node {
            id,
            name: format!("Cube {id}"),
            parent: None,
            transform: Transform::default(),
            asset: Some(Primitive::Cube.path().into()),
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: (1..=1000).map(node).collect(),
        })
        .unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        for id in 1..=1000 {
            let name = format!("Paint {id}");
            let material = SurfaceMaterial::default();
            project.surfaces.materials.insert(name.clone(), material);
            project.surfaces.assignments.insert(id, name);
        }
        project.validate_assets(&root).unwrap();
        let bytes = serde_json::to_vec(&project).unwrap();
        let again = Project::from_json(&bytes).unwrap();
        assert_eq!(again.surfaces.materials.len(), 1000);
    }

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
