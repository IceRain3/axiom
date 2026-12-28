//! Fast bodies that look ahead go through nothing.
use axiom_physics::shapes::{self, MeshShape, TriMesh, MESH_COMPONENT};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wall {
    Box,
    Mesh,
    /// Two triangles without any thickness.
    Sheet,
    Heavy,
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn mesh(world: &mut World, vertices: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) {
    let shape = TriMesh::new(vertices, triangles, false).unwrap();
    let mut body = Body3d::fixed([0.0; 3], [0.05, 2.0, 2.0]);
    let id = world.spawn("wall".into(), [0.0; 2], [0.0; 2]).unwrap();
    world
        .insert_component(id, MESH_COMPONENT, MeshShape(Arc::new(shape)))
        .unwrap();
    (body.shape, body.mesh) = (ColliderShape::Mesh, id);
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
}

/// How far a body gets that is shot at a wall 0.1 m thick.
fn shoot(shape: ColliderShape, wall: Wall, speed: f32, ccd: bool, start: f32) -> f32 {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    shapes::initialize(&mut world).unwrap();
    match wall {
        Wall::Box => {
            add(&mut world, Body3d::fixed([0.0; 3], [0.05, 2.0, 2.0]));
        }
        Wall::Heavy => {
            let mut body = Body3d::rotating_box([0.0; 3], [0.05, 2.0, 2.0]);
            (body.inverse_mass, body.gravity_scale) = (0.001, 0.0);
            add(&mut world, body);
        }
        Wall::Mesh => {
            let corner = |at: u32| {
                let side = |axis: u32| if at >> axis & 1 == 1 { 1.0 } else { -1.0 };
                [side(0) * 0.05, side(1) * 2.0, side(2) * 2.0]
            };
            let quads = [
                [0, 4, 6, 2],
                [1, 3, 7, 5],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 2, 3, 1],
                [4, 5, 7, 6],
            ];
            let triangles = quads
                .iter()
                .flat_map(|[a, b, c, d]: &[u32; 4]| [[*a, *b, *c], [*a, *c, *d]])
                .collect();
            mesh(&mut world, (0..8).map(corner).collect(), triangles);
        }
        Wall::Sheet => {
            let vertices = vec![
                [0.0, -2.0, -2.0],
                [0.0, 2.0, -2.0],
                [0.0, 2.0, 2.0],
                [0.0, -2.0, 2.0],
            ];
            mesh(&mut world, vertices, vec![[0, 1, 2], [0, 2, 3]]);
        }
    }
    let mut body = match shape {
        ColliderShape::Sphere => Body3d::rolling_sphere([start, 0.1, 0.2], 0.1),
        _ => Body3d::rotating_box([start, 0.1, 0.2], [0.1; 3]),
    };
    if shape == ColliderShape::Capsule {
        body.shape = shape;
        body.half_extents = [0.1, 0.25, 0.1];
    }
    (body.velocity, body.ccd, body.gravity_scale) = ([speed, 0.0, 0.0], ccd, 0.0);
    let id = add(&mut world, body);
    let mut farthest = f32::NEG_INFINITY;
    for _ in 0..30 {
        world.step(1).unwrap();
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
        farthest = farthest.max(bodies.unwrap().get(id).unwrap().position[0]);
    }
    farthest
}

#[test]
fn nothing_goes_through_a_wall_when_it_looks_ahead() {
    for wall in [Wall::Box, Wall::Mesh, Wall::Sheet, Wall::Heavy] {
        for shape in [
            ColliderShape::Sphere,
            ColliderShape::Box,
            ColliderShape::Capsule,
        ] {
            for speed in [30.0, 100.0, 190.0] {
                // Wherever the steps fall.
                for part in 0..5 {
                    let start = -5.0 - part as f32 * 0.61;
                    let far = shoot(shape, wall, speed, true, start);
                    assert!(
                        far < 0.05,
                        "{shape:?} {wall:?} {speed} m/s from {start}: {far}"
                    );
                }
            }
        }
    }
    // Without it a ball passes a thin mesh: the check costs, and is asked for.
    let passed = (0..5).any(|part| {
        let start = -5.0 - part as f32 * 0.61;
        shoot(ColliderShape::Sphere, Wall::Mesh, 190.0, false, start) > 1.0
    });
    assert!(passed);
}
