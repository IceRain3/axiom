//! The module `module_cost.rs` measures: `axiom module new cells`, this as
//! its `src/lib.rs`, `axiom module build cells <folder>`.
use axiom_module_sdk::{Bytes, Floats, Ints, Mesh, MeshData};
const N: i32 = 16;
/// How many sides of full cells are open.
#[no_mangle]
pub extern "C" fn open_sides(cells: Bytes) -> i32 {
    let cells = cells.to_vec();
    let full = |x: i32, y: i32, z: i32| {
        (x | y | z) & !(N - 1) == 0 && cells[((y * N + z) * N + x) as usize] != 0
    };
    let mut open = 0;
    for y in 0..N {
        for z in 0..N {
            for x in 0..N {
                if !full(x, y, z) {
                    continue;
                }
                for (a, b, c) in [
                    (1, 0, 0),
                    (-1, 0, 0),
                    (0, 1, 0),
                    (0, -1, 0),
                    (0, 0, 1),
                    (0, 0, -1),
                ] {
                    open += i32::from(!full(x + a, y + b, z + c));
                }
            }
        }
    }
    open
}
#[no_mangle]
pub extern "C" fn fill(list: Floats, seed: f32) {
    let n = list.len();
    let v: Vec<f32> = (0..n).map(|i| (i as f32 * 0.1 + seed).sin()).collect();
    list.write(0, &v);
}
#[no_mangle]
pub extern "C" fn wrong(list: Ints) -> i32 {
    list.to_vec().len() as i32
}
/// A field of 71 by 71 squares, each triangle with its own corners.
#[no_mangle]
pub extern "C" fn field(mesh: Mesh, t: f32) {
    let mut d = MeshData::default();
    let h = |x: i32, z: i32| [x as f32, (x as f32 * 0.3 + t).sin(), z as f32];
    for z in 0..71 {
        for x in 0..71 {
            for c in [
                h(x, z),
                h(x, z + 1),
                h(x + 1, z),
                h(x + 1, z),
                h(x, z + 1),
                h(x + 1, z + 1),
            ] {
                d.indices.push(d.vertices.len() as i32);
                d.vertices.push(c);
            }
        }
    }
    mesh.set(&d);
}
#[no_mangle]
pub extern "C" fn slow(list: Floats, rounds: i32) -> f32 {
    let mut v = list.to_vec();
    let mut s = 0.0f32;
    for r in 0..rounds {
        for x in v.iter_mut() {
            *x = (*x + r as f32).sqrt();
            s += *x;
        }
    }
    list.write(0, &v);
    s
}
