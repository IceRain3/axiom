//! Maps by the number of an object. They are asked several times for every
//! object of every tick, so the usual hashing, made against chosen keys of
//! strangers, is too slow; numbers are given out by the engine and mixed.
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// A map from numbers of objects or entities.
pub type IdMap<V> = HashMap<u32, V, BuildHasherDefault<IdHasher>>;

#[derive(Debug, Default, Clone, Copy)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u32(u32::from(*byte));
        }
    }

    fn write_u32(&mut self, id: u32) {
        // The high half is folded in: the map takes its place from the low
        // bits and its tag from the high ones.
        let mixed = (self.0 ^ u64::from(id)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ (mixed >> 32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::hash::BuildHasher;

    #[test]
    fn numbers_in_steps_do_not_share_places() {
        let build = BuildHasherDefault::<IdHasher>::default();
        for step in [1u32, 2, 64, 1024, 65_536] {
            let places: HashSet<u64> = (0..10_000u32)
                .map(|at| build.hash_one(at.wrapping_mul(step)) & 0x3FFF)
                .collect();
            // A random choice of 10 000 out of 16 384 fills about 7 500; the
            // numbers of the last step repeat themselves less.
            assert!(places.len() > 6_000, "{step}: {}", places.len());
        }
        let map: IdMap<u32> = (0..1000).map(|id| (id * 7, id)).collect();
        assert_eq!((map.get(&700), map.get(&701)), (Some(&100), None));
    }
}
