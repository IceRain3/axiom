//! Bodies whose collider is the convex hull of a mesh.
use axiom_physics::queries::{raycast, sphere_cast, Filter, Ray, SphereCast};
use axiom_physics::shapes::{self, MeshShape, TriMesh, MESH_COMPONENT};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};
use std::sync::Arc;

fn world() -> World {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    shapes::initialize(&mut world).unwrap();
    world
}

fn add(world: &mut World, body: Body3d) -> u32 {
    let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn hull(world: &mut World, points: &[Vec3], at: Vec3, turn: Quat) -> u32 {
    let id = world.spawn("hull".into(), [0.0; 2], [0.0; 2]).unwrap();
    let mesh = TriMesh::convex(points).unwrap();
    let (low, high) = mesh.bounds();
    world
        .insert_component(id, MESH_COMPONENT, MeshShape(Arc::new(mesh)))
        .unwrap();
    let half = low.abs().max(high.abs());
    let mut body = Body3d::rotating_box(at.to_array(), half.to_array());
    body.shape = ColliderShape::Convex;
    body.mesh = id;
    body.angular.as_mut().unwrap().orientation = turn.to_array();
    world.insert_component(id, BODY_COMPONENT, body).unwrap();
    id
}

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

fn run(world: &mut World, ticks: usize) {
    for _ in 0..ticks {
        world.step(1).unwrap();
    }
}

/// A prism with a triangle in the plane of X and Y.
fn wedge() -> Vec<Vec3> {
    let mut points = Vec::new();
    for z in [-0.5, 0.5] {
        points.push(Vec3::new(-0.6, 0.0, z));
        points.push(Vec3::new(0.6, 0.0, z));
        points.push(Vec3::new(-0.6, 0.6, z));
    }
    points
}

fn floors(world: &mut World) -> [f32; 2] {
    add(world, Body3d::fixed([0.0, -0.5, 0.0], [5.0, 0.5, 5.0]));
    // The same of triangles, at 20 m.
    let id = world.spawn("mesh".into(), [0.0; 2], [0.0; 2]).unwrap();
    let mut vertices = Vec::new();
    for z in 0..=10 {
        for x in 0..=10 {
            vertices.push([x as f32 - 5.0, 0.0, z as f32 - 5.0]);
        }
    }
    let mut triangles = Vec::new();
    for z in 0..10u32 {
        for x in 0..10u32 {
            let at = z * 11 + x;
            triangles.push([at, at + 11, at + 1]);
            triangles.push([at + 1, at + 11, at + 12]);
        }
    }
    let mesh = TriMesh::new(vertices, triangles, false).unwrap();
    world
        .insert_component(id, MESH_COMPONENT, MeshShape(Arc::new(mesh)))
        .unwrap();
    let mut ground = Body3d::fixed([20.0, 0.0, 0.0], [5.0, 0.01, 5.0]);
    ground.shape = ColliderShape::Mesh;
    ground.mesh = id;
    world.insert_component(id, BODY_COMPONENT, ground).unwrap();
    [0.0, 20.0]
}

#[test]
fn a_wedge_lies_on_any_of_its_sides() {
    let mut world = world();
    let mut all = Vec::new();
    for x in floors(&mut world) {
        for (at, turn) in [
            Quat::IDENTITY,
            Quat::from_rotation_z(2.0),
            Quat::from_rotation_x(1.4),
            Quat::from_rotation_z(-1.5) * Quat::from_rotation_y(0.4),
        ]
        .into_iter()
        .enumerate()
        {
            let side = (at % 2) as f32 * 5.0 - 2.5;
            let place = Vec3::new(x - 3.0 + at as f32 * 2.0, 1.5, side);
            all.push(hull(&mut world, &wedge(), place, turn));
        }
    }
    run(&mut world, 360);
    for id in all {
        let body = get(&world, id);
        assert!(Vec3::from_array(body.velocity).length() < 0.02, "{body:?}");
        // Its lowest corners are on the floor, and there are three at least.
        let turn = body.orientation();
        let heights = wedge()
            .into_iter()
            .map(|point| (Vec3::from_array(body.position) + turn * point).y);
        let low = heights.clone().fold(f32::INFINITY, f32::min);
        assert!(low.abs() < 0.02, "{low}: {body:?}");
        assert!(heights.filter(|y| y.abs() < 0.02).count() >= 3, "{body:?}");
    }
}

/// A ball rolls down the slope of a wedge: along its bounding box it would
/// lie on top.
#[test]
fn a_ball_goes_down_the_slope_of_a_heavy_wedge() {
    let mut world = world();
    floors(&mut world);
    let big: Vec<Vec3> = wedge().iter().map(|point| *point * 3.0).collect();
    let ramp = hull(&mut world, &big, Vec3::new(0.0, 0.01, 0.0), Quat::IDENTITY);
    let bodies = world.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
    bodies.unwrap().get_mut(ramp).unwrap().inverse_mass = 0.002;
    let ball = add(&mut world, Body3d::rolling_sphere([-1.0, 2.2, 0.0], 0.2));
    run(&mut world, 150);
    let place = get(&world, ball).position;
    assert!(place[0] > 1.5 && place[1] < 0.3, "{place:?}");
    assert!(get(&world, ramp).position[0].abs() < 0.1);
}

#[test]
fn a_heap_of_hulls_and_boxes_comes_to_rest() {
    let mut world = world();
    floors(&mut world);
    let ids: Vec<u32> = (0..24)
        .map(|at| {
            let place = Vec3::new((at % 2) as f32 * 0.5, 0.8 + (at / 2) as f32 * 0.8, 0.0);
            let turn = Quat::from_rotation_y(at as f32 * 0.7);
            if at % 3 == 0 {
                add(
                    &mut world,
                    Body3d::rotating_box(place.to_array(), [0.4, 0.3, 0.3]),
                )
            } else {
                hull(&mut world, &wedge(), place, turn)
            }
        })
        .collect();
    run(&mut world, 900);
    for id in ids {
        let body = get(&world, id);
        assert!(
            body.position[1] > -0.1 && body.position[1] < 3.0,
            "{body:?}"
        );
        assert!(body.rest > 30, "asleep: {body:?}");
    }
}

#[test]
fn rays_and_balls_hit_the_hull_as_it_is_turned() {
    let mut world = world();
    let turn = Quat::from_rotation_y(std::f32::consts::PI);
    hull(&mut world, &wedge(), Vec3::ZERO, turn);
    // Turned round, the high side is at +X.
    let down = |x: f32| Ray {
        origin: [x, 3.0, 0.0],
        direction: [0.0, -1.0, 0.0],
        distance: 5.0,
        filter: Filter::default(),
    };
    let high = raycast(&world, down(0.5)).unwrap().unwrap();
    let low = raycast(&world, down(-0.5)).unwrap().unwrap();
    assert!((high.position[1] - 0.55).abs() < 1e-3, "{high:?}");
    assert!((low.position[1] - 0.05).abs() < 1e-3, "{low:?}");
    assert!(high.normal[0] < -0.4 && high.normal[1] > 0.8);
    assert!(raycast(&world, down(0.7)).unwrap().is_none());
    let cast = |x: f32| SphereCast {
        origin: [x, 3.0, 0.0],
        direction: [0.0, -1.0, 0.0],
        distance: 5.0,
        radius: 0.1,
        filter: Filter::default(),
    };
    let hit = sphere_cast(&world, cast(0.65)).unwrap().unwrap();
    assert!(hit.position[1] > 0.6 && hit.position[1] < 0.72, "{hit:?}");
    assert!(sphere_cast(&world, cast(0.75)).unwrap().is_none());
}
