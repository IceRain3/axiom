//! The order a dense mesh is drawn in. A card keeps the last few corners it
//! has worked out, so triangles that share corners are to follow each other:
//! a mesh in any other order is worked out up to six times over.
//! Each triangle stays what it is, only its turn changes (after Sander,
//! Nehab and Barczak, «Fast triangle reordering», 2007).

/// Meshes of fewer triangles are drawn in no time in any order.
const WORTH_IT: usize = 4096;
/// Corners a card keeps, at least.
const KEPT: usize = 16;
/// Corners worked out for each triangle, where nothing is to be gained.
const GOOD: f32 = 0.8;

/// How many corners are worked out for each triangle.
fn cost(indices: &[u32], vertices: usize) -> f32 {
    let mut came = vec![0u32; vertices];
    let mut now = KEPT as u32 + 1;
    let mut made = 0;
    for &index in indices {
        let came = &mut came[index as usize];
        if now - *came > KEPT as u32 {
            *came = now;
            now += 1;
            made += 1;
        }
    }
    made as f32 / (indices.len() / 3).max(1) as f32
}

/// The triangles in a better order; None when they are in a good one.
pub(super) fn better(indices: &[u32], vertices: usize) -> Option<Vec<u32>> {
    if indices.len() / 3 < WORTH_IT || !indices.len().is_multiple_of(3) {
        return None;
    }
    let before = cost(indices, vertices);
    if before <= GOOD {
        return None;
    }
    let ordered = reorder(indices, vertices);
    (cost(&ordered, vertices) < before * 0.9).then_some(ordered)
}

fn reorder(indices: &[u32], vertices: usize) -> Vec<u32> {
    // The triangles around each corner.
    let mut left = vec![0u32; vertices];
    for &index in indices {
        left[index as usize] += 1;
    }
    let mut starts = Vec::with_capacity(vertices + 1);
    let mut sum = 0;
    for count in &left {
        starts.push(sum);
        sum += count;
    }
    starts.push(sum);
    let mut at = starts.clone();
    let mut around = vec![0u32; indices.len()];
    for (place, &index) in indices.iter().enumerate() {
        let at = &mut at[index as usize];
        around[*at as usize] = (place / 3) as u32;
        *at += 1;
    }
    let kept = KEPT as u32;
    let mut came = vec![0u32; vertices];
    let mut now = kept + 1;
    let mut drawn = vec![false; indices.len() / 3];
    let mut recent: Vec<u32> = Vec::new();
    let mut beside: Vec<u32> = Vec::new();
    let mut out = Vec::with_capacity(indices.len());
    let mut next_unused = 0;
    let mut middle = Some(0u32);
    while let Some(own) = middle {
        beside.clear();
        let own = own as usize;
        // All triangles around one corner, one after the other.
        for &triangle in &around[starts[own] as usize..starts[own + 1] as usize] {
            if std::mem::replace(&mut drawn[triangle as usize], true) {
                continue;
            }
            for &index in &indices[triangle as usize * 3..][..3] {
                out.push(index);
                recent.push(index);
                beside.push(index);
                left[index as usize] -= 1;
                let came = &mut came[index as usize];
                if now - *came > kept {
                    *came = now;
                    now += 1;
                }
            }
        }
        // Go on with the one that is about to be forgotten, if its triangles
        // can be drawn before it is.
        let mut best = None;
        for &index in &beside {
            let rest = left[index as usize];
            if rest == 0 {
                continue;
            }
            let age = now - came[index as usize];
            let worth = if age + 2 * rest <= kept { age } else { 0 };
            if best.is_none_or(|(most, _)| worth > most) {
                best = Some((worth, index));
            }
        }
        middle = best.map(|(_, index)| index);
        // Nowhere to go: back to where one was, or on through the mesh.
        while middle.is_none() {
            match recent.pop() {
                Some(index) if left[index as usize] > 0 => middle = Some(index),
                Some(_) => {}
                None => break,
            }
        }
        while middle.is_none() && next_unused < vertices {
            if left[next_unused] > 0 {
                middle = Some(next_unused as u32);
            }
            next_unused += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field of squares, its triangles in an order of chance.
    fn field(side: u32) -> (Vec<u32>, usize) {
        let mut all = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let at = y * (side + 1) + x;
                let under = at + side + 1;
                all.push([at, under, at + 1]);
                all.push([at + 1, under, under + 1]);
            }
        }
        let mut seed = 7u64;
        for last in (1..all.len()).rev() {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            all.swap(last, (seed >> 33) as usize % (last + 1));
        }
        (all.concat(), ((side + 1) * (side + 1)) as usize)
    }

    fn triangles(indices: &[u32]) -> Vec<[u32; 3]> {
        let mut all: Vec<_> = indices.as_chunks::<3>().0.to_vec();
        all.sort();
        all
    }

    #[test]
    fn a_dense_mesh_shares_its_corners_and_keeps_its_triangles() {
        let (indices, vertices) = field(200);
        let ordered = better(&indices, vertices).unwrap();
        // Each with its corners in their order: it still faces the same way.
        assert_eq!(triangles(&indices), triangles(&ordered));
        let (before, after) = (cost(&indices, vertices), cost(&ordered, vertices));
        assert!(before > 2.9 && after < 0.8, "{before} {after}");
        // What is good already stays.
        assert!(better(&ordered, vertices).is_none());
    }

    #[test]
    fn small_and_odd_meshes_are_left_alone() {
        let (indices, vertices) = field(20);
        assert!(better(&indices, vertices).is_none());
        // Corners nothing uses, and triangles of one corner.
        let (mut indices, vertices) = field(60);
        indices.extend([5, 5, 5, 9, 9, 10]);
        let ordered = better(&indices, vertices + 100).unwrap();
        assert_eq!(triangles(&indices), triangles(&ordered));
    }

    #[test]
    #[ignore = "a measurement"]
    fn order_cost() {
        let (indices, vertices) = field(1000);
        let begun = std::time::Instant::now();
        let ordered = better(&indices, vertices).unwrap();
        let took = begun.elapsed().as_millis();
        let costs = [&indices, &ordered].map(|own| cost(own, vertices));
        eprintln!("2 million triangles: {took} ms, corners for each {costs:?}");
    }
}
