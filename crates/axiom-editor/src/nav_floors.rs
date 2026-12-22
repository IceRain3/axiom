//! The navigation floors shown in the Scene view, baked again only when
//! something they are made from changed: most edits (a rename, a moved
//! character) leave them as they are.
use axiom_assets::cache::{asset_files, FileCache};
use axiom_assets::AssetStore;
use axiom_core::Error;
use axiom_game::navigation::NavSolid;
use axiom_project::{BakeSettings, NavMesh, Project};
use glam::Vec3;
use std::path::Path;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct NavFloors {
    /// Boxes of the scene's meshes, by asset path.
    boxes: FileCache<Option<(Vec3, Vec3)>>,
    /// What the mesh was baked from.
    solids: Vec<NavSolid>,
    settings: BakeSettings,
    mesh: Option<Arc<NavMesh>>,
    /// Project revision the mesh was last checked for.
    revision: Option<u64>,
}

impl NavFloors {
    /// The floors of `project`. The same `Arc` comes back while they are
    /// unchanged. None without navigation components.
    pub fn mesh(&mut self, root: &Path, project: &Project, revision: u64) -> Option<Arc<NavMesh>> {
        if project.navigation.is_empty() {
            return None;
        }
        if self.revision == Some(revision) && self.mesh.is_some() {
            return self.mesh.clone();
        }
        self.boxes.begin();
        let boxes = std::cell::RefCell::new(&mut self.boxes);
        let solids = project
            .nav_solids_with(
                |path| *bounds(&mut boxes.borrow_mut(), root, path)?,
                |id| project.terrain_heights(root, id),
            )
            .ok()?;
        self.boxes.finish();
        let settings = BakeSettings::for_agents(project.navigation.agents.values());
        if self.mesh.is_none() || self.solids != solids || self.settings != settings {
            self.mesh = Some(Arc::new(NavMesh::bake(&solids, settings)));
            self.solids = solids;
            self.settings = settings;
        }
        self.revision = Some(revision);
        self.mesh.clone()
    }
}

fn bounds(
    boxes: &mut FileCache<Option<(Vec3, Vec3)>>,
    root: &Path,
    path: &str,
) -> Option<Arc<Option<(Vec3, Vec3)>>> {
    let load = || {
        let mut store = AssetStore::default();
        let id = store.load(root, Path::new(path))?;
        let asset = store.get(id)?;
        let mut points = asset
            .mesh
            .vertices
            .iter()
            .map(|vertex| Vec3::from_array(vertex.position));
        let found = points.next().map(|first| {
            points.fold((first, first), |(min, max), point| {
                (min.min(point), max.max(point))
            })
        });
        Ok::<_, Error>(Arc::new(
            found.filter(|(min, max)| min.is_finite() && max.is_finite()),
        ))
    };
    boxes.get(root, path, || asset_files(root, path), load).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_assets::builtin;

    #[test]
    fn floors_are_baked_again_only_when_they_changed() {
        let cube = format!("{}/cube.json", builtin::PREFIX);
        let node = |id: u32, x: f32, size: f32| {
            serde_json::json!({"id": id, "name": format!("Object {id}"), "asset": cube,
                "transform": {"translation": [x, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0],
                    "scale": [size, 1.0, size]}})
        };
        let nodes = vec![node(1, 0.0, 10.0), node(2, 1.0, 1.0)];
        let scene = serde_json::json!({"version": 1, "nodes": nodes});
        let scene = axiom_scene::Scene::new(serde_json::from_value(scene).unwrap()).unwrap();
        let root = std::env::temp_dir();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        let mut floors = NavFloors::default();
        assert!(floors.mesh(&root, &project, 0).is_none(), "no agents");
        project.navigation.agents.insert(2, Default::default());
        let first = floors.mesh(&root, &project, 1).unwrap();
        assert!(!first.edges(100).is_empty());
        // A rename and a moved agent.
        project.scene.nodes[1].name = "Guard".into();
        project.scene.nodes[1].transform.translation[0] = 3.0;
        let same = floors.mesh(&root, &project, 2).unwrap();
        assert!(Arc::ptr_eq(&first, &same));
        // A moved floor, and an agent that needs more room.
        project.scene.nodes[0].transform.translation[0] = 3.0;
        let moved = floors.mesh(&root, &project, 3).unwrap();
        assert!(!Arc::ptr_eq(&first, &moved));
        project.navigation.agents.get_mut(&2).unwrap().radius = 1.0;
        let wider = floors.mesh(&root, &project, 4).unwrap();
        assert!(!Arc::ptr_eq(&moved, &wider));
        assert!(Arc::ptr_eq(
            &wider,
            &floors.mesh(&root, &project, 4).unwrap()
        ));
    }
}
