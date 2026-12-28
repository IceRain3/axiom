//! The static scene navigation is baked from, and the baked floors.
use crate::{Project, Result};
use axiom_assets::AssetStore;
use axiom_game::navigation::{BakeSettings, NavMesh, NavSolid};
use axiom_scene::Scene;
use glam::Vec3;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

impl Project {
    /// A copy with a navigation component on `id` set from JSON settings
    /// (`Some(None)`: the defaults) or removed.
    pub fn stage_navigation(
        &self,
        id: u32,
        kind: crate::NavComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<Project> {
        if !self.scene.nodes.iter().any(|node| node.id == id) {
            return Err(crate::Error("unknown navigation object".into()));
        }
        let mut candidate = self.clone();
        candidate.navigation.set(id, kind, settings)?;
        let nodes = candidate.nodes_by_id();
        candidate
            .navigation
            .validate(|id| nodes.contains_key(&id))?;
        drop(nodes);
        Ok(candidate)
    }

    /// Static geometry navigation floors are baked from: static colliders
    /// (not triggers), and the boxes of meshes without a collider. Agents,
    /// obstacles, dynamic bodies and objects under canvases are left out.
    /// `bounds` gives a mesh's box in its own space by asset path.
    pub fn nav_solids(
        &self,
        bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>,
    ) -> Result<Vec<NavSolid>> {
        self.nav_solids_with(bounds, |_| None)
    }

    /// Like [`Project::nav_solids`]; Terrains are walked on their heights
    /// (`terrain` gives a Terrain's heights, 0..1, by object).
    pub fn nav_solids_with(
        &self,
        bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>,
        terrain: impl Fn(u32) -> Option<Vec<f32>>,
    ) -> Result<Vec<NavSolid>> {
        // Objects out of the game at the start are not part of the floors.
        let inactive = self.inactive_objects();
        let all = self.nav_sources(bounds, terrain)?.into_iter();
        Ok(all
            .filter(|(node, _)| !inactive.contains(node))
            .map(|(_, solid)| solid)
            .collect())
    }

    /// What agents walk on or around, by object, with those that are out of
    /// the game now.
    pub(crate) fn nav_sources(
        &self,
        bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>,
        terrain: impl Fn(u32) -> Option<Vec<f32>>,
    ) -> Result<Vec<(u32, NavSolid)>> {
        let scene = Scene::new(self.scene.clone())?;
        let parents: BTreeMap<u32, Option<u32>> = self
            .scene
            .nodes
            .iter()
            .map(|node| (node.id, node.parent))
            .collect();
        let under_canvas = |id: u32| {
            let mut current = Some(id);
            for _ in 0..256 {
                let Some(node) = current else {
                    return false;
                };
                if self.ui.canvases.contains_key(&node) {
                    return true;
                }
                current = parents.get(&node).copied().flatten();
            }
            false
        };
        let skip: BTreeSet<u32> = self
            .navigation
            .agents
            .keys()
            .chain(self.navigation.obstacles.keys())
            .copied()
            .collect();
        let bodies = self.rules.iter().flat_map(|rules| &rules.bodies);
        let moving = bodies.filter(|body| body.dynamic).map(|body| body.node);
        let moving: BTreeSet<u32> = moving.collect();
        let mut solids = Vec::new();
        for (node, matrix) in scene.iter() {
            let owner = self.owner_of(node.id);
            let drawn = !self.ui.canvases.is_empty() && under_canvas(node.id);
            if skip.contains(&node.id) || skip.contains(&owner) || drawn {
                continue;
            }
            // The colliders under a Rigidbody move with it.
            let above = |id: &u32| parents.get(id).copied().flatten();
            let mut line = std::iter::successors(above(&node.id), above).take(256);
            if !moving.is_empty() && line.any(|id| moving.contains(&id)) {
                continue;
            }
            // Mesh and Terrain colliders bake from their meshes below.
            if let Some(body) = self.collider(node.id).filter(|body| {
                !matches!(
                    body.shape,
                    axiom_physics::ColliderShape::Mesh | axiom_physics::ColliderShape::Terrain
                )
            }) {
                if !body.dynamic && !body.physics.trigger {
                    let turn = matrix.to_scale_rotation_translation().1;
                    let center =
                        matrix.w_axis.truncate() + turn * Vec3::from_array(body.collider.center);
                    let mut half = Vec3::from_array(body.half_extents);
                    let solid = match body.shape {
                        axiom_physics::ColliderShape::Sphere => NavSolid::Sphere {
                            center,
                            radius: half.x,
                        },
                        // Boxes, and capsules as their boxes.
                        _ => {
                            if body.shape == axiom_physics::ColliderShape::Capsule {
                                half = match body.collider.direction {
                                    crate::Axis::X => Vec3::new(half.y, half.x, half.z),
                                    crate::Axis::Z => Vec3::new(half.x, half.z, half.y),
                                    crate::Axis::Y => half,
                                };
                            }
                            NavSolid::Box {
                                center,
                                axes: [
                                    turn * Vec3::X * half.x,
                                    turn * Vec3::Y * half.y,
                                    turn * Vec3::Z * half.z,
                                ],
                            }
                        }
                    };
                    solids.push((node.id, solid));
                }
                continue;
            }
            if let Some(settings) = self.effects.terrains.get(&node.id) {
                if let Some(heights) = terrain(node.id) {
                    let n = settings.resolution as usize;
                    if heights.len() == n * n {
                        let solid = NavSolid::Heightfield {
                            world: *matrix,
                            size: [settings.size[0], settings.size[2]],
                            n,
                            heights: std::sync::Arc::new(
                                heights.iter().map(|h| h * settings.size[1]).collect(),
                            ),
                        };
                        solids.push((node.id, solid));
                        continue;
                    }
                }
            }
            if let Some((min, max)) = node.asset.as_deref().and_then(&bounds) {
                if !self.meshes.without_renderer.contains(&node.id) {
                    solids.push((node.id, NavSolid::transformed_box(*matrix, min, max)));
                }
            }
        }
        Ok(solids)
    }

    /// The floors the scene's agents walk on.
    pub fn nav_mesh(&self, bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>) -> Result<NavMesh> {
        Ok(NavMesh::bake(
            &self.nav_solids(bounds)?,
            BakeSettings::for_agents(self.navigation.agents.values()),
        ))
    }

    /// The floors, with Terrains read from `root`.
    pub fn nav_mesh_in(
        &self,
        root: &Path,
        bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>,
    ) -> Result<NavMesh> {
        Ok(NavMesh::bake(
            &self.nav_solids_with(bounds, |id| self.terrain_heights(root, id))?,
            BakeSettings::for_agents(self.navigation.agents.values()),
        ))
    }

    /// A Terrain's heights (0..1), its heightmap read from `root`.
    pub fn terrain_heights(&self, root: &Path, id: u32) -> Option<Vec<f32>> {
        let settings = self.effects.terrains.get(&id)?;
        let image = match settings.source {
            crate::TerrainSource::Heightmap if !settings.heightmap.is_empty() => {
                let file = axiom_assets::surfaces::resource_path(root, &settings.heightmap).ok()?;
                let texture = axiom_assets::decode_texture(&std::fs::read(file).ok()?).ok()?;
                let values: Vec<f32> = texture
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| {
                        (0.299 * f32::from(p[0])
                            + 0.587 * f32::from(p[1])
                            + 0.114 * f32::from(p[2]))
                            / 255.0
                    })
                    .collect();
                Some((texture.width, texture.height, values))
            }
            _ => None,
        };
        Some(
            settings.heights(
                image
                    .as_ref()
                    .map(|(width, height, values)| (*width, *height, values.as_slice())),
            ),
        )
    }

    /// Local boxes of the meshes the scene uses, by asset path.
    pub(crate) fn mesh_bounds(&self, root: &Path) -> Result<BTreeMap<String, (Vec3, Vec3)>> {
        let mut out = BTreeMap::new();
        let mut store = AssetStore::default();
        for node in &self.scene.nodes {
            let Some(path) = &node.asset else { continue };
            if out.contains_key(path) {
                continue;
            }
            let id = store.load(root, Path::new(path))?;
            let asset = store.get(id)?;
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for vertex in &asset.mesh.vertices {
                let position = Vec3::from_array(vertex.position);
                min = min.min(position);
                max = max.max(position);
            }
            if min.is_finite() && max.is_finite() {
                out.insert(path.clone(), (min, max));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::NavComponentKind as Kind;
    use serde_json::json;

    #[test]
    fn navigation_is_staged_copied_and_baked_from_the_static_scene() {
        let project = crate::events::tests_project();
        // A static floor collider on 3; 1 is the agent, 2 a link to 3.
        let floor = axiom_game::BodySpec {
            collider: Default::default(),
            node: 3,
            half_extents: [5.0, 0.5, 5.0],
            shape: Default::default(),
            collision: Default::default(),
            dynamic: false,
            physics: Default::default(),
        };
        let staged = project
            .stage_collider(3, Some(floor))
            .unwrap()
            .stage_navigation(1, Kind::NavMeshAgent, Some(None))
            .unwrap()
            .stage_navigation(
                2,
                Kind::OffMeshLink,
                Some(Some(json!({"start": 2, "end": 3}))),
            )
            .unwrap();
        staged
            .stage_navigation(1, Kind::NavMeshObstacle, Some(None))
            .unwrap();
        assert!(staged
            .stage_navigation(2, Kind::OffMeshLink, Some(Some(json!({"end": 99}))))
            .is_err());
        let solids = staged.nav_solids(|_| None).unwrap();
        assert_eq!(solids.len(), 1, "the agent is not geometry");
        let mesh = staged.nav_mesh(|_| None).unwrap();
        assert!(mesh.walkable_count() > 100);
        // Copies of the link point at the copied end; deleting the end
        // clears the reference.
        let clip = staged.export_objects(&[1]).unwrap();
        let (pasted, ids) = staged
            .stage_paste(&clip, crate::PasteTarget::Beside)
            .unwrap();
        let copy_of_2 = ids[0] + 1;
        assert!(pasted.navigation.agents.contains_key(&ids[0]));
        assert_eq!(pasted.navigation.links[&copy_of_2].start, Some(copy_of_2));
        assert_eq!(pasted.navigation.links[&copy_of_2].end, Some(3));
        let (deleted, _) = staged.stage_delete(3).unwrap();
        assert_eq!(deleted.navigation.links[&2].end, None);
        let saved = serde_json::to_string(&staged).unwrap();
        let loaded: crate::Project = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.navigation, staged.navigation);
    }
}
