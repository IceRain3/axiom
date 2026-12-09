//! Collider rules shared by project commands and the scene view: which
//! objects may get a collider, fitting to the mesh and debug wireframes.
use crate::shell::ProjectSession;
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
use axiom_scene::Scene;
use glam::Vec3;
use std::path::Path;

pub type Wireframe = Vec<[Vec3; 2]>;

/// Fit a world-axis box or centered sphere to the actual transformed mesh.
/// This is explicit authoring I/O, not frame-loop asset loading.
pub(crate) fn fit(session: &ProjectSession, spec: &mut BodySpec) -> Result<()> {
    let scene = Scene::new(session.project().scene.clone())?;
    let node = scene
        .document()
        .nodes
        .iter()
        .find(|node| node.id == spec.node)
        .ok_or_else(|| Error("unknown collider object".into()))?;
    let matrix = scene.world_matrix(spec.node)?;
    let center = matrix.w_axis.truncate();
    let mut extents = Vec3::splat(0.005);
    let mut radius = 0.005_f32;
    if let Some(path) = &node.asset {
        let mut store = AssetStore::default();
        let id = store.load(session.root(), Path::new(path))?;
        let asset = store.get(id)?;
        for vertex in &asset.mesh.vertices {
            let point = matrix.transform_point3(Vec3::from_array(vertex.position)) - center;
            extents = extents.max(point.abs());
            radius = radius.max(point.length());
        }
    } else {
        extents = Vec3::splat(matrix.x_axis.truncate().length() * 0.5);
        radius = extents.x;
    }
    spec.half_extents = match spec.shape {
        ColliderShape::Box => extents.max(Vec3::splat(0.005)).to_array(),
        ColliderShape::Sphere => [radius.max(0.005); 3],
    };
    Ok(())
}

pub(crate) fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.collider(id).is_some() {
        Some("A collider is already attached. Edit its Shape instead.")
    } else if project.cameras.components.contains_key(&id) {
        Some("Camera objects do not support colliders yet.")
    } else if project
        .scene
        .nodes
        .iter()
        .any(|node| node.parent == Some(id))
    {
        Some("Colliders currently require a leaf object.")
    } else if project
        .rules
        .as_ref()
        .is_some_and(|rules| rules.pickups.contains(&id))
    {
        Some("Legacy pickups cannot have a physics body.")
    } else {
        None
    }
}

pub(crate) fn add(session: &mut ProjectSession, id: u32, shape: ColliderShape) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let mut spec = BodySpec {
        node: id,
        half_extents: [0.5; 3],
        shape,
        collision: CollisionFilter::default(),
        dynamic: false,
    };
    fit(session, &mut spec)?;
    session.set_collider(id, spec)
}

/// World-space geometry exactly matching BodySpec's centered AABB or sphere.
pub fn wireframe(spec: &BodySpec, center: Vec3) -> Wireframe {
    let extents = Vec3::from_array(spec.half_extents);
    match spec.shape {
        ColliderShape::Box => {
            let corners: [Vec3; 8] = std::array::from_fn(|index| {
                center
                    + Vec3::new(
                        if index & 1 == 0 {
                            -extents.x
                        } else {
                            extents.x
                        },
                        if index & 2 == 0 {
                            -extents.y
                        } else {
                            extents.y
                        },
                        if index & 4 == 0 {
                            -extents.z
                        } else {
                            extents.z
                        },
                    )
            });
            let mut lines = Vec::with_capacity(12);
            for (index, &corner) in corners.iter().enumerate() {
                for axis in [1, 2, 4] {
                    if index & axis == 0 {
                        lines.push([corner, corners[index | axis]]);
                    }
                }
            }
            lines
        }
        ColliderShape::Sphere => {
            const STEPS: usize = 32;
            let mut lines = Vec::with_capacity(STEPS * 3);
            for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)] {
                let point = |index: usize| {
                    let angle = std::f32::consts::TAU * index as f32 / STEPS as f32;
                    center + (a * angle.cos() + b * angle.sin()) * extents.x
                };
                for i in 0..STEPS {
                    lines.push([point(i), point(i + 1)]);
                }
            }
            lines
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_menu_addition_does_not_replace_an_existing_collider() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        assert!(add_reason(&session, id).is_none());
        add(&mut session, id, ColliderShape::Box).unwrap();
        assert!(add_reason(&session, id).is_some());
        assert!(add(&mut session, id, ColliderShape::Sphere).is_err());
        assert_eq!(
            session.project().collider(id).unwrap().shape,
            ColliderShape::Box
        );
    }

    #[test]
    fn wireframes_match_physics_shape_and_world_center() {
        let center = Vec3::new(1.0, 2.0, 3.0);
        let mut spec = BodySpec {
            node: 1,
            half_extents: [0.5, 1.0, 2.0],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
        };
        let lines = wireframe(&spec, center);
        assert_eq!(lines.len(), 12);
        for point in lines.into_iter().flatten() {
            assert_eq!((point - center).abs().to_array(), spec.half_extents);
        }
        spec.shape = ColliderShape::Sphere;
        spec.half_extents = [2.0; 3];
        let lines = wireframe(&spec, center);
        assert_eq!(lines.len(), 96);
        assert!(lines
            .into_iter()
            .flatten()
            .all(|point| ((point - center).length() - 2.0).abs() < 1e-5));
    }
}
