//! Collider rules shared by project commands and the scene view: which
//! objects may get a collider, fitting to the mesh and debug wireframes.
use crate::shell::ProjectSession;
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use axiom_game::{BodySpec, ColliderShape, CollisionFilter};
use axiom_scene::Scene;
use glam::{Quat, Vec3};
use std::path::Path;

pub type Wireframe = Vec<[Vec3; 2]>;

/// Fit the collider to the actual transformed mesh: its center and a box, a
/// sphere, a capsule along its direction or a terrain's size, in metres
/// along the object's axes (a Mesh Collider's bounds: the world's). This is explicit authoring I/O, not frame-loop asset
/// loading.
pub(crate) fn fit(session: &ProjectSession, spec: &mut BodySpec) -> Result<()> {
    let scene = Scene::new(session.project().scene.clone())?;
    let node = scene
        .document()
        .nodes
        .iter()
        .find(|node| node.id == session.project().owner_of(spec.node))
        .ok_or_else(|| Error("unknown collider object".into()))?;
    let matrix = scene.world_matrix(spec.node)?;
    let origin = matrix.w_axis.truncate();
    // How the object is turned, taken back.
    let back = match spec.shape {
        ColliderShape::Mesh | ColliderShape::Terrain => Quat::IDENTITY,
        _ => matrix.to_scale_rotation_translation().1.conjugate(),
    };
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut points = Vec::new();
    if let Some(settings) = session.project().effects.terrains.get(&spec.node) {
        let size = Vec3::from_array(settings.size);
        for corner in [Vec3::ZERO, size] {
            points.push(back * (matrix.transform_point3(corner) - origin));
        }
    } else if let Some(path) = &node.asset {
        let mut store = AssetStore::default();
        let id = store.load(session.root(), Path::new(path))?;
        let asset = store.get(id)?;
        for vertex in &asset.mesh.vertices {
            let place = matrix.transform_point3(Vec3::from_array(vertex.position));
            points.push(back * (place - origin));
        }
    } else {
        let half = Vec3::new(
            matrix.x_axis.truncate().length(),
            matrix.y_axis.truncate().length(),
            matrix.z_axis.truncate().length(),
        ) * 0.5;
        points.extend([-half, half]);
    }
    for point in &points {
        lo = lo.min(*point);
        hi = hi.max(*point);
    }
    let center = (lo + hi) * 0.5;
    let extents = ((hi - lo) * 0.5).max(Vec3::splat(0.005));
    let radius = points
        .iter()
        .map(|point| point.distance(center))
        .fold(0.005_f32, f32::max);
    // Snap tiny offsets of symmetric meshes to zero.
    let snapped = center
        .to_array()
        .map(|v| if v.abs() < 1e-4 { 0.0 } else { v });
    spec.collider.center = snapped;
    spec.half_extents = match spec.shape {
        ColliderShape::Sphere => [radius.max(0.005); 3],
        ColliderShape::Capsule => {
            let axis = spec.collider.direction.index();
            let others: Vec<f32> = (0..3).filter(|&i| i != axis).map(|i| extents[i]).collect();
            let r = others.iter().copied().fold(0.005_f32, f32::max);
            [r, extents[axis].max(r), r]
        }
        _ => extents.min(Vec3::splat(500.0)).to_array(),
    };
    Ok(())
}

pub(crate) fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.physics.character_controllers.contains_key(&id) {
        Some("A Character Controller is already the object's capsule.")
    } else if project.cameras.components.contains_key(&id) {
        Some("Camera objects do not support colliders yet.")
    } else if project.lights.components.contains_key(&id) {
        Some("Light objects do not take colliders.")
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

/// Add colliders to objects; an object with a collider gets another one
/// (they move together), except a Terrain Collider.
pub(crate) fn add_all(
    session: &mut ProjectSession,
    ids: &[u32],
    shape: ColliderShape,
) -> Result<()> {
    session.add_repeatable(ids, axiom_project::Repeatable::Collider, |session, id| {
        add(session, id, shape)
    })
}

pub(crate) fn add(session: &mut ProjectSession, id: u32, shape: ColliderShape) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let project = session.project();
    if project.collider(id).is_some() {
        return Err(Error("The object already has a collider.".into()));
    }
    match shape {
        ColliderShape::Terrain if project.owner_of(id) != id => {
            return Err(Error(
                "The object already has a collider: a Terrain Collider goes first.".into(),
            ))
        }
        ColliderShape::Terrain if !project.effects.terrains.contains_key(&id) => {
            return Err(Error(
                "A Terrain Collider needs a Terrain on the object.".into(),
            ))
        }
        ColliderShape::Mesh
            if !project
                .scene
                .nodes
                .iter()
                .any(|node| node.id == project.owner_of(id) && node.asset.is_some()) =>
        {
            return Err(Error("A Mesh Collider needs an object with a mesh.".into()))
        }
        _ => {}
    }
    let mut spec = BodySpec {
        collider: Default::default(),
        physics: Default::default(),
        node: id,
        half_extents: [0.5; 3],
        shape,
        collision: CollisionFilter::default(),
        dynamic: false,
    };
    fit(session, &mut spec)?;
    session.set_collider(id, spec)
}

pub(crate) fn rigidbody_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.collider(id).is_some_and(|spec| spec.dynamic) {
        Some("A Rigidbody is already attached.")
    } else if project.collider(id).is_some() {
        None
    } else {
        add_reason(session, id).map(|reason| match reason {
            "Camera objects do not support colliders yet." => "Cameras cannot have a Rigidbody.",
            "Light objects do not take colliders." => "Lights cannot have a Rigidbody.",
            other => other,
        })
    }
}

/// Make the object a dynamic body; an object without a collider gets a box
/// fitted to its mesh in the same undo step.
pub(crate) fn add_rigidbody(session: &mut ProjectSession, id: u32) -> Result<()> {
    if let Some(reason) = rigidbody_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let spec = rigidbody_spec(session, id)?;
    session.set_collider(id, spec)
}

/// The body an object gets with a Rigidbody: its collider made dynamic, or
/// a box fitted to its mesh.
pub(crate) fn rigidbody_spec(session: &ProjectSession, id: u32) -> Result<BodySpec> {
    if session
        .project()
        .physics
        .character_controllers
        .contains_key(&id)
    {
        return Err(Error(
            "an object with a Character Controller cannot have a Rigidbody".into(),
        ));
    }
    let spec = match session.project().collider(id) {
        Some(spec) => BodySpec {
            dynamic: true,
            ..spec.clone()
        },
        None => {
            let mut spec = BodySpec {
                collider: Default::default(),
                physics: Default::default(),
                node: id,
                half_extents: [0.5; 3],
                shape: ColliderShape::Box,
                collision: CollisionFilter::default(),
                dynamic: true,
            };
            fit(session, &mut spec)?;
            spec
        }
    };
    Ok(spec)
}

/// Keep the collider, its material and trigger flag; drop the Rigidbody.
pub(crate) fn remove_rigidbody(session: &mut ProjectSession, id: u32) -> Result<()> {
    let spec = session
        .project()
        .collider(id)
        .filter(|spec| spec.dynamic)
        .ok_or_else(|| Error(format!("object {id} has no Rigidbody")))?;
    let defaults = axiom_game::BodyPhysics::default();
    let spec = BodySpec {
        dynamic: false,
        physics: axiom_game::BodyPhysics {
            mass: defaults.mass,
            gravity_scale: defaults.gravity_scale,
            damping: defaults.damping,
            rotate: defaults.rotate,
            ..spec.physics
        },
        ..spec.clone()
    };
    session.set_collider(id, spec)
}

/// World-space lines matching the collider's shape on an object at `origin`
/// turned by `turn`: box, sphere or capsule, or the bounds of mesh and
/// terrain colliders (along the world's axes).
pub fn wireframe(spec: &BodySpec, origin: Vec3, turn: Quat) -> Wireframe {
    let turn = match spec.shape {
        ColliderShape::Mesh | ColliderShape::Terrain => Quat::IDENTITY,
        _ => turn,
    };
    let mut lines = outline(spec);
    for point in lines.iter_mut().flatten() {
        *point = origin + turn * *point;
    }
    lines
}

/// The collider's lines in the object's axes.
fn outline(spec: &BodySpec) -> Wireframe {
    let center = Vec3::from_array(spec.collider.center);
    let extents = Vec3::from_array(spec.half_extents);
    const STEPS: usize = 32;
    let circle =
        |lines: &mut Wireframe, middle: Vec3, a: Vec3, b: Vec3, r: f32, from: f32, to: f32| {
            let point = |index: usize| {
                let angle = from + (to - from) * index as f32 / STEPS as f32;
                middle + (a * angle.cos() + b * angle.sin()) * r
            };
            for i in 0..STEPS {
                lines.push([point(i), point(i + 1)]);
            }
        };
    match spec.shape {
        ColliderShape::Sphere => {
            let mut lines = Vec::with_capacity(STEPS * 3);
            for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)] {
                circle(
                    &mut lines,
                    center,
                    a,
                    b,
                    extents.x,
                    0.0,
                    std::f32::consts::TAU,
                );
            }
            lines
        }
        ColliderShape::Capsule => {
            let r = extents.x;
            let half = (extents.y - r).max(0.0);
            let (up, a, b) = match spec.collider.direction {
                axiom_game::Axis::X => (Vec3::X, Vec3::Y, Vec3::Z),
                axiom_game::Axis::Y => (Vec3::Y, Vec3::X, Vec3::Z),
                axiom_game::Axis::Z => (Vec3::Z, Vec3::X, Vec3::Y),
            };
            let (top, bottom) = (center + up * half, center - up * half);
            let mut lines = Vec::new();
            for end in [top, bottom] {
                circle(&mut lines, end, a, b, r, 0.0, std::f32::consts::TAU);
            }
            let pi = std::f32::consts::PI;
            for side in [a, b] {
                lines.push([top + side * r, bottom + side * r]);
                lines.push([top - side * r, bottom - side * r]);
                circle(&mut lines, top, side, up, r, 0.0, pi);
                circle(&mut lines, bottom, side, -up, r, 0.0, pi);
            }
            lines
        }
        _ => {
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
        assert!(add(&mut session, id, ColliderShape::Sphere).is_err());
        // Add Component adds another one beside it.
        add_all(&mut session, &[id], ColliderShape::Sphere).unwrap();
        let project = session.project();
        assert_eq!(project.collider(id).unwrap().shape, ColliderShape::Box);
        let further: Vec<_> = project.extras_of(id).collect();
        assert_eq!(further.len(), 1);
        assert_eq!(
            project.collider(further[0]).unwrap().shape,
            ColliderShape::Sphere
        );
        // Nothing changes when one of the objects refuses.
        let revision = session.revision();
        assert!(add_all(&mut session, &[id, 999], ColliderShape::Box).is_err());
        assert!(add_all(&mut session, &[id], ColliderShape::Terrain).is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.project().extras.len(), 1);
    }

    /// A turned object: the box is fitted along its own axes, drawn where
    /// physics has it, and stays the same size however it is turned.
    #[test]
    fn colliders_of_turned_objects_turn_with_them() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
        let place = |rotation: [f32; 3]| axiom_scene::Transform {
            translation: [1.0, 2.0, 3.0],
            rotation,
            scale: [6.0, 2.0, 0.2],
        };
        let turned = place([0.0, std::f32::consts::FRAC_PI_4, 0.0]);
        session.edit_node(id, "Wall".into(), turned).unwrap();
        add(&mut session, id, ColliderShape::Box).unwrap();
        let spec = session.project().collider(id).unwrap().clone();
        for (size, expected) in spec.half_extents.iter().zip([3.0, 1.0, 0.1]) {
            assert!((size - expected).abs() < 1e-3, "{:?}", spec.half_extents);
        }
        let origin = Vec3::new(1.0, 2.0, 3.0);
        for point in wireframe(&spec, origin, turn).into_iter().flatten() {
            let local = turn.conjugate() * (point - origin);
            let half = Vec3::from_array(spec.half_extents);
            assert!((local.abs() - half).abs().max_element() < 1e-4, "{local}");
        }
        // The floors for agents see the same wall.
        let solids = session.project().nav_solids(|_| None).unwrap();
        let axes = solids.iter().find_map(|solid| match solid {
            axiom_game::navigation::NavSolid::Box { axes, .. } => Some(*axes),
            _ => None,
        });
        let axis = axes.unwrap()[0];
        assert!((axis - turn * Vec3::X * 3.0).length() < 1e-3, "{axis}");
    }

    #[test]
    fn wireframes_match_physics_shape_and_world_center() {
        let center = Vec3::new(1.0, 2.0, 3.0);
        let mut spec = BodySpec {
            collider: Default::default(),
            physics: Default::default(),
            node: 1,
            half_extents: [0.5, 1.0, 2.0],
            shape: ColliderShape::Box,
            collision: CollisionFilter::default(),
            dynamic: false,
        };
        let lines = wireframe(&spec, center, Quat::IDENTITY);
        assert_eq!(lines.len(), 12);
        for point in lines.into_iter().flatten() {
            assert_eq!((point - center).abs().to_array(), spec.half_extents);
        }
        spec.shape = ColliderShape::Sphere;
        spec.half_extents = [2.0; 3];
        let lines = wireframe(&spec, center, Quat::IDENTITY);
        assert_eq!(lines.len(), 96);
        assert!(lines
            .into_iter()
            .flatten()
            .all(|point| ((point - center).length() - 2.0).abs() < 1e-5));
    }
}
