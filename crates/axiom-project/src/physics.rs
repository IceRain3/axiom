//! Physics components of the project: validation, and the geometry a game
//! needs from assets (Mesh and Terrain collider triangles, cloth meshes).
use super::Project;
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use axiom_game::{cloth, ColliderMesh, ColliderShape};
use glam::Vec3;
use std::collections::BTreeMap;
use std::path::Path;

impl Project {
    /// Physics components on known objects. Cloth and Mesh Colliders without
    /// a mesh are there but do nothing.
    pub(crate) fn validate_physics(&self) -> Result<()> {
        let nodes = self.nodes_by_id();
        let known = |id: u32| nodes.contains_key(&id);
        self.physics.validate(known)?;
        if !self.extras.is_empty() {
            // Repeated joints and constraints as the game gets them: on
            // their objects.
            self.game_physics().validate(known)?;
            self.game_constraints().validate(known)?;
        }
        if let Some(rules) = &self.rules {
            for body in &rules.bodies {
                if body.shape == ColliderShape::Terrain && self.terrain_of(body.node).is_none() {
                    return Err(Error(format!(
                        "object {}: a Terrain Collider needs a Terrain",
                        body.node
                    )));
                }
            }
        }
        Ok(())
    }

    /// World-space triangles of every Mesh and Terrain collider.
    pub fn collider_meshes(&self, root: &Path) -> Result<BTreeMap<u32, ColliderMesh>> {
        let mut out = BTreeMap::new();
        let Some(rules) = &self.rules else {
            return Ok(out);
        };
        let made = |body: &axiom_game::BodySpec| {
            matches!(body.shape, ColliderShape::Terrain | ColliderShape::Mesh)
        };
        if !rules.bodies.iter().any(made) {
            return Ok(out);
        }
        let scene = self.validated_scene()?;
        let nodes = self.nodes_by_id();
        let mut store = AssetStore::default();
        for body in rules.bodies.iter().filter(|body| made(body)) {
            let world = scene.world_matrix(body.node)?;
            match body.shape {
                ColliderShape::Terrain => {
                    let terrain = self.terrain_of(body.node).ok_or_else(|| {
                        Error(format!(
                            "object {}: a Terrain Collider needs a Terrain",
                            body.node
                        ))
                    })?;
                    let settings = &self.effects.terrains[&terrain];
                    let heights = self
                        .terrain_heights(root, terrain)
                        .unwrap_or_else(|| vec![0.0; (settings.resolution as usize).pow(2)]);
                    out.insert(body.node, terrain_mesh(settings, &heights, world));
                }
                ColliderShape::Mesh => {
                    let Some(path) = self.collider_mesh(body, &nodes) else {
                        continue;
                    };
                    let id = store.load(root, Path::new(&path))?;
                    let asset = store.get(id)?;
                    let vertices = asset
                        .mesh
                        .vertices
                        .iter()
                        .map(|v| {
                            world
                                .transform_point3(Vec3::from_array(v.position))
                                .to_array()
                        })
                        .collect();
                    let triangles = asset
                        .mesh
                        .indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| [t[0], t[1], t[2]])
                        .collect();
                    out.insert(
                        body.node,
                        ColliderMesh {
                            vertices,
                            triangles,
                            one_sided: false,
                        },
                    );
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// The mesh of a Mesh Collider: its own, or that of its object.
    fn collider_mesh(
        &self,
        body: &axiom_game::BodySpec,
        nodes: &std::collections::HashMap<u32, &axiom_scene::Node>,
    ) -> Option<String> {
        if !body.collider.mesh.is_empty() {
            return Some(body.collider.mesh.clone());
        }
        nodes.get(&self.owner_of(body.node))?.asset.clone()
    }

    /// Whether the object itself has a mesh (the first scenes had cubes
    /// without a file) or a Terrain.
    pub fn is_seen(&self, id: u32) -> bool {
        !self.empty_nodes.contains(&id) || self.terrain_of(id).is_some()
    }

    /// Whether an object has a Mesh Collider that finds no mesh.
    pub fn has_bare_collider(&self, id: u32) -> bool {
        self.collider(id).is_some_and(|body| {
            body.shape == ColliderShape::Mesh
                && self.collider_mesh(body, &self.nodes_by_id()).is_none()
        })
    }

    /// The node with the Terrain of an object: itself, or the hidden one
    /// when the object has a mesh of its own.
    pub fn terrain_of(&self, id: u32) -> Option<u32> {
        let has = |id: &u32| self.effects.terrains.contains_key(id);
        Some(id)
            .filter(has)
            .or_else(|| self.extras_of(self.owner_of(id)).find(has))
    }

    /// The project as the physics of a game can take it, None when it is so
    /// already: a Character Controller has a capsule for a body, so other
    /// colliders of its object go with it on a hidden node, and its
    /// Rigidbody moves nothing. A Mesh Collider without a mesh touches
    /// nothing.
    pub fn for_game(&self) -> Option<Project> {
        let rules = self.rules.as_ref()?;
        let nodes = self.nodes_by_id();
        let walks = |id: u32| self.physics.character_controllers.contains_key(&id);
        let bare = |body: &axiom_game::BodySpec| {
            body.shape == ColliderShape::Mesh && self.collider_mesh(body, &nodes).is_none()
        };
        // The triangles of a mesh do not move: what an Articulation Body
        // carries is the box around them, as with a Rigidbody.
        let jointed = |body: &axiom_game::BodySpec| {
            matches!(body.shape, ColliderShape::Mesh | ColliderShape::Terrain)
                && !body.dynamic
                && self.physics.articulations.contains_key(&body.node)
        };
        let wrong = |body: &&axiom_game::BodySpec| walks(body.node) || bare(body) || jointed(body);
        let wrong: Vec<_> = rules.bodies.iter().filter(wrong).cloned().collect();
        if wrong.is_empty() {
            return None;
        }
        let mut out = self.clone();
        for mut body in wrong {
            let (node, bare) = (body.node, bare(&body));
            let place = |out: &Project| {
                let mut bodies = out.rules.iter().flat_map(|rules| &rules.bodies);
                bodies.position(|own| own.node == node)
            };
            let bodies = &mut out.rules.as_mut()?.bodies;
            let at = bodies.iter().position(|own| own.node == node)?;
            if bare && (walks(node) || !body.dynamic) {
                bodies.remove(at);
            } else if bare {
                // The Rigidbody alone: it falls through everything.
                body.shape = ColliderShape::None;
                body.half_extents = [0.5; 3];
                bodies[at] = body;
            } else if !walks(node) {
                bodies[at].dynamic = true;
            } else {
                body.dynamic = false;
                let kind = crate::Repeatable::Collider;
                let (mut moved, id) = out.stage_extra(node, kind).ok()?;
                body.node = id;
                let at = place(&moved)?;
                moved.rules.as_mut()?.bodies[at] = body;
                if self.inactive.contains(&node) {
                    // It is switched on and off with its object.
                    moved.inactive.remove(&id);
                }
                out = moved;
            }
        }
        Some(out)
    }

    /// The meshes of objects with Cloth (object space).
    pub fn cloth_meshes(&self, root: &Path) -> Result<BTreeMap<u32, cloth::Mesh>> {
        let mut out = BTreeMap::new();
        let mut store = AssetStore::default();
        for &id in self.physics.cloths.keys() {
            let mut nodes = self.scene.nodes.iter();
            let node = nodes.find(|node| node.id == id);
            let Some(path) = node.and_then(|node| node.asset.clone()) else {
                continue;
            };
            let handle = store.load(root, Path::new(&path))?;
            let asset = store.get(handle)?;
            out.insert(
                id,
                cloth::Mesh {
                    vertices: asset
                        .mesh
                        .vertices
                        .iter()
                        .map(|v| cloth::Vertex {
                            position: v.position,
                            normal: v.normal,
                            uv: v.uv,
                        })
                        .collect(),
                    indices: asset.mesh.indices.clone(),
                },
            );
        }
        Ok(out)
    }
}

/// A terrain's heightfield as world triangles, matching the generated
/// terrain mesh (from the object's corner along +X and +Z).
pub fn terrain_mesh(
    settings: &axiom_game::effects::TerrainSettings,
    heights: &[f32],
    world: glam::Mat4,
) -> ColliderMesh {
    let n = settings.resolution as usize;
    let [width, height, length] = settings.size;
    let step = [width / (n - 1) as f32, length / (n - 1) as f32];
    let at = |i: usize, j: usize| heights.get(j * n + i).copied().unwrap_or(0.0) * height;
    let mut vertices = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let local = Vec3::new(i as f32 * step[0], at(i, j), j as f32 * step[1]);
            vertices.push(world.transform_point3(local).to_array());
        }
    }
    let mut triangles = Vec::with_capacity((n - 1) * (n - 1) * 2);
    for j in 0..n - 1 {
        for i in 0..n - 1 {
            let a = (j * n + i) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            triangles.push([a, c, b]);
            triangles.push([b, c, d]);
        }
    }
    ColliderMesh {
        vertices,
        triangles,
        one_sided: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharacterControllerSettings, ClothSettings, JointSettings, PhysicsKind};

    #[test]
    fn physics_components_validate_save_run_and_follow_deletion() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        // Hang the player from a world hinge.
        project.physics.hinge_joints.insert(
            1,
            JointSettings {
                anchor: [0.0, 1.0, 0.0],
                connected_body: Some(7),
                ..JointSettings::new(PhysicsKind::HingeJoint)
            },
        );
        project.validated_scene().unwrap();
        let text = serde_json::to_string(&project).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.physics, project.physics);
        let mut runtime = project.start_portable_game(&root).unwrap();
        runtime.shutdown().unwrap();
        // A Character Controller moves the object, its colliders follow.
        let mut walker = project.clone();
        walker
            .physics
            .character_controllers
            .insert(7, CharacterControllerSettings::default());
        walker.validated_scene().unwrap();
        let fit = walker.for_game().unwrap();
        assert!(fit.collider(7).is_none() && fit.for_game().is_none());
        let part = fit.extras_of(7).next().unwrap();
        assert!(!fit.collider(part).unwrap().dynamic);
        let mut runtime = walker.start_portable_game(&root).unwrap();
        runtime.shutdown().unwrap();
        // Cloth without a mesh does nothing.
        let empty = project
            .scene
            .nodes
            .iter()
            .find(|node| node.asset.is_none())
            .map(|node| node.id);
        if let Some(empty) = empty {
            let mut cloth = project.clone();
            cloth.physics.cloths.insert(empty, ClothSettings::default());
            cloth
                .start_portable_game(&root)
                .unwrap()
                .shutdown()
                .unwrap();
        }
        // Deleting the connected object makes the hinge hold to the world.
        let (removed, _) = project.stage_delete(7).unwrap();
        assert_eq!(removed.physics.hinge_joints[&1].connected_body, None);
    }

    #[test]
    fn terrain_colliders_follow_the_generated_terrain() {
        let settings = axiom_game::effects::TerrainSettings {
            size: [10.0, 2.0, 20.0],
            resolution: 9,
            ..Default::default()
        };
        let heights: Vec<f32> = (0..81).map(|i| (i % 9) as f32 / 8.0).collect();
        let mesh = terrain_mesh(
            &settings,
            &heights,
            glam::Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0)),
        );
        assert_eq!(mesh.vertices.len(), 81);
        assert_eq!(mesh.triangles.len(), 128);
        assert_eq!(mesh.vertices[80], [11.0, 2.0, 20.0]);
        assert!(mesh.one_sided);
        let shape =
            axiom_physics::shapes::TriMesh::new(mesh.vertices, mesh.triangles, true).unwrap();
        let (t, normal) = shape
            .raycast(Vec3::new(6.0, 10.0, 5.0), Vec3::NEG_Y, 20.0)
            .unwrap();
        assert!((10.0 - t - 1.0).abs() < 1e-4, "{t}");
        assert!(normal.y > 0.9, "faces up: {normal}");
    }
}
