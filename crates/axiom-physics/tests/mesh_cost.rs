//! What bricks knocked out of a wall that is one mesh cost, beside the same
//! bricks on a plain floor. Run by hand:
//! `cargo test --release -p axiom-physics --test mesh_cost -- --ignored --nocapture`
use axiom_physics::shapes::{MeshShape, TriMesh, MESH_COMPONENT};
use axiom_physics::{initialize, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use std::sync::Arc;
use std::time::Instant;

const SIZE: [f32; 3] = [0.5, 0.25, 0.5];

/// The wall of the wiki's example: closed bricks, those of a hole left out.
/// Returns the mesh and the middles of the bricks of the hole.
fn wall() -> (TriMesh, Vec<[f32; 3]>) {
    let (mut vertices, mut triangles, mut hole) = (Vec::new(), Vec::new(), Vec::new());
    for row in 0..8 {
        for column in 0..10 {
            let at = [column as f32 * SIZE[0], row as f32 * SIZE[1]];
            let middle = [at[0] + 0.25, at[1] + 0.125, 0.25];
            let away = [middle[0] - 2.5, middle[1] - 0.9];
            if away[0].hypot(away[1]) < 0.8 {
                hole.push(middle);
                continue;
            }
            let first = vertices.len() as u32;
            for (x, y, z) in [
                (0, 0, 0),
                (1, 0, 0),
                (1, 1, 0),
                (0, 1, 0),
                (0, 0, 1),
                (1, 0, 1),
                (1, 1, 1),
                (0, 1, 1),
            ] {
                let part = |on: i32, size: f32| on as f32 * size;
                vertices.push([
                    at[0] + part(x, SIZE[0]),
                    at[1] + part(y, SIZE[1]),
                    part(z, SIZE[2]),
                ]);
            }
            for face in [
                [0, 2, 1],
                [0, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [0, 1, 5],
                [0, 5, 4],
                [3, 7, 6],
                [3, 6, 2],
                [0, 4, 7],
                [0, 7, 3],
                [1, 2, 6],
                [1, 6, 5],
            ] {
                triangles.push(face.map(|corner: u32| first + corner));
            }
        }
    }
    (TriMesh::new(vertices, triangles, false).unwrap(), hole)
}

fn world(with_wall: bool) -> (World, Vec<u32>) {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    axiom_physics::shapes::initialize(&mut world).unwrap();
    let mut add = |body: Body3d| {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    };
    add(Body3d::fixed([0.0, -0.5, 0.0], [20.0, 0.5, 20.0]));
    let (mesh, hole) = wall();
    let bricks: Vec<u32> = hole
        .iter()
        .enumerate()
        .map(|(at, middle)| {
            let half = SIZE.map(|side| side * 0.5);
            let mut brick = Body3d::rotating_box(*middle, half);
            // The push of the ball, a little different for each.
            brick.velocity = [
                (at % 3) as f32 * 0.4 - 0.4,
                0.5,
                2.0 + (at % 4) as f32 * 0.4,
            ];
            add(brick)
        })
        .collect();
    if with_wall {
        let (lo, hi) = mesh.bounds();
        let half = (lo.abs().max(hi.abs())).to_array();
        let mut body = Body3d::fixed([0.0; 3], half);
        let id = add(body);
        body.shape = ColliderShape::Mesh;
        body.mesh = id;
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        let shape = MeshShape(Arc::new(mesh));
        world.insert_component(id, MESH_COMPONENT, shape).unwrap();
    }
    (world, bricks)
}

#[test]
#[ignore]
fn bricks_by_a_wall_of_one_mesh() {
    for with_wall in [false, true] {
        let (mut world, bricks) = world(with_wall);
        print!(
            "{:>9}: {} bricks;",
            if with_wall { "wall" } else { "floor" },
            bricks.len()
        );
        for _ in 0..4 {
            let begun = Instant::now();
            let mut worst = 0.0f64;
            for _ in 0..60 {
                let tick = Instant::now();
                world.step(1).unwrap();
                worst = worst.max(tick.elapsed().as_secs_f64() * 1000.0);
            }
            let average = begun.elapsed().as_secs_f64() * 1000.0 / 60.0;
            print!(" {average:.3} ms (worst {worst:.2});");
        }
        let column = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        let sum: f32 = bricks
            .iter()
            .flat_map(|id| column.get(*id).unwrap().position)
            .sum();
        println!(" sum {sum:.4}");
    }
}

/// What lies in a hole of the wall leaves it when it is pushed: the faces of
/// the bricks beside it, whose rims it only touches, do not keep it in.
#[test]
fn a_brick_slides_out_of_a_hole_it_fills() {
    let (mut world, bricks) = world(true);
    let place = |world: &World, id: u32| {
        let column = world.components().column::<Body3d>(BODY_COMPONENT);
        *column.unwrap().get(id).unwrap()
    };
    // One of them, without friction and weight; the others go away.
    for id in &bricks[1..] {
        world.remove_component(*id, BODY_COMPONENT).unwrap();
    }
    let mut brick = place(&world, bricks[0]);
    brick.velocity = [0.0, 0.0, 1.0];
    brick.friction = 0.0;
    brick.gravity_scale = 0.0;
    world
        .insert_component(bricks[0], BODY_COMPONENT, brick)
        .unwrap();
    for _ in 0..60 {
        world.step(1).unwrap();
    }
    let gone = place(&world, bricks[0]).position[2];
    assert!(gone > 1.0, "it is still at {gone}");
}
