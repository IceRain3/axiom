//! Where all objects are in the world, without going over those that did not
//! change. The lists that decide it ([`Tracked`]) and the bodies note who was
//! touched; only these and what hangs on them is worked out anew. What is
//! not told for sure is worked out for all.
use crate::stage::{Matrices, Stage};
use axiom_physics::{Body3d, BODY_COMPONENT};
use glam::Mat4;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut, Index, IndexMut};
use std::slice::SliceIndex;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Who was touched since somebody asked.
struct Marks {
    all: bool,
    places: Vec<usize>,
}

/// A list that notes which of its values may have been changed: one by
/// `list[at]`, all of them by any other way to change something.
pub(crate) struct Tracked<T> {
    list: Vec<T>,
    marks: Mutex<Marks>,
}

impl<T> Tracked<T> {
    fn mark_all(&mut self) {
        let marks = self.marks.get_mut();
        let marks = marks.unwrap_or_else(PoisonError::into_inner);
        marks.all = true;
        marks.places.clear();
    }

    /// Into `places`; false when it may be any of them.
    fn take_marks(&self, places: &mut Vec<usize>) -> bool {
        let mut marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        places.append(&mut marks.places);
        !std::mem::take(&mut marks.all)
    }
}

impl<T> From<Vec<T>> for Tracked<T> {
    fn from(list: Vec<T>) -> Self {
        let marks = Marks {
            all: true,
            places: Vec::new(),
        };
        Self {
            list,
            marks: Mutex::new(marks),
        }
    }
}

impl<T> Default for Tracked<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl<T> Deref for Tracked<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.list
    }
}

impl<T> DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        self.mark_all();
        &mut self.list
    }
}

impl<T, I: SliceIndex<[T]>> Index<I> for Tracked<T> {
    type Output = I::Output;

    fn index(&self, at: I) -> &I::Output {
        &self.list[at]
    }
}

impl<T> IndexMut<usize> for Tracked<T> {
    fn index_mut(&mut self, at: usize) -> &mut T {
        let marks = self.marks.get_mut();
        let marks = marks.unwrap_or_else(PoisonError::into_inner);
        if !marks.all && marks.places.last() != Some(&at) {
            if marks.places.len() > self.list.len() {
                marks.all = true;
                marks.places.clear();
            } else {
                marks.places.push(at);
            }
        }
        &mut self.list[at]
    }
}

impl<T> IntoIterator for Tracked<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a Tracked<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut Tracked<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// So many lists are kept, and so many steps between them are known.
const POOL: usize = 4;
const LOG: usize = 12;

/// The matrices of some moments.
#[derive(Default)]
pub(crate) struct Kept {
    /// Counts the lists.
    version: u64,
    /// The last one at the end. Their room is used again once nobody reads
    /// them.
    pool: Vec<Known>,
    /// What changed with each version: None, when it is not known.
    log: VecDeque<(u64, Option<Arc<Vec<usize>>>)>,
    /// Something without notes placed objects.
    unsure: bool,
    /// Those that walked or were placed by the runtime the last time.
    walked: Vec<usize>,
    /// Room: 1 for those to be worked out, 2 for those that are.
    stamps: Vec<u8>,
}

struct Known {
    version: u64,
    /// [`crate::stock::Stock::version`] then.
    stock: u64,
    worlds: Matrices,
}

impl Kept {
    /// What changed after one version until another.
    fn between(&self, from: u64, to: u64) -> Option<Vec<usize>> {
        let mut all = Vec::new();
        let mut wanted = from + 1;
        for (version, list) in &self.log {
            if (from + 1..=to).contains(version) {
                if *version != wanted {
                    return None;
                }
                all.extend_from_slice(list.as_deref()?);
                wanted += 1;
            }
        }
        (wanted == to + 1).then_some(all)
    }

    /// A list nobody reads any more, with its version.
    fn free(&mut self, count: usize, stock: u64) -> Option<(u64, Vec<Mat4>)> {
        // The last one is asked for again when nothing moves.
        let last = self.pool.len().checked_sub(1)?;
        let fits = |old: &mut Known| {
            old.stock == stock
                && old.worlds.len() == count
                && Arc::get_mut(&mut old.worlds).is_some()
        };
        let at = self.pool[..last].iter_mut().position(fits)?;
        let old = self.pool.remove(at);
        Some((old.version, Arc::try_unwrap(old.worlds).ok()?))
    }

    fn keep(&mut self, worlds: Vec<Mat4>, stock: u64, changed: Option<Vec<usize>>) -> Matrices {
        self.version += 1;
        let worlds = Arc::new(worlds);
        if self.pool.len() >= POOL {
            self.pool.remove(0);
        }
        self.pool.push(Known {
            version: self.version,
            stock,
            worlds: worlds.clone(),
        });
        if self.log.len() >= LOG {
            self.log.pop_front();
        }
        self.log.push_back((self.version, changed.map(Arc::new)));
        worlds
    }
}

/// To the bit, for a body may be nowhere (not a number).
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn same(a: &[Mat4], b: &[Mat4]) -> bool {
    let bits = |matrix: &Mat4| matrix.to_cols_array().map(f32::to_bits);
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || bits(a) == bits(b))
}

impl Stage {
    fn known_places(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The world matrices of all objects now.
    pub fn new_matrices(&self) -> Matrices {
        let mut kept = self.known_places();
        let (count, stock) = (self.objects.len(), self.stock.version);
        let marked = self.take_marked(&mut kept);
        let last = kept.pool.last();
        let last = last.filter(|last| last.stock == stock && last.worlds.len() == count);
        let last = last.map(|last| last.worlds.clone());
        // Half of them is as much work as all.
        let some = marked.filter(|marked| marked.len() * 2 <= count);
        let Some((last, marked)) = last.zip(some) else {
            let old = kept.free(count, stock).map(|(_, old)| old);
            let old = old.unwrap_or_else(|| self.resting_places());
            return kept.keep(self.all_matrices(old), stock, None);
        };
        if marked.is_empty() {
            return last;
        }
        let free = kept.free(count, stock);
        let free = free.and_then(|(version, mut old)| {
            for at in kept.between(version, kept.version)? {
                old[at] = last[at];
            }
            Some(old)
        });
        let mut worlds = free.unwrap_or_else(|| last.to_vec());
        let mut stamps = std::mem::take(&mut kept.stamps);
        self.some_matrices(&marked, &mut stamps, &mut worlds);
        kept.stamps = stamps;
        debug_assert!(
            same(&worlds, &self.world_matrices()),
            "objects that changed unseen"
        );
        kept.keep(worlds, stock, Some(marked))
    }

    /// Those that may be somewhere else than when this was asked last, with
    /// all below them; None: any.
    fn take_marked(&self, kept: &mut Kept) -> Option<Vec<usize>> {
        let mut marked = std::mem::take(&mut kept.walked);
        let mut sure = self.objects.take_marks(&mut marked);
        sure &= self.animated.take_marks(&mut marked);
        sure &= self.posed.take_marks(&mut marked);
        if let Ok(bodies) = self.world.components().column::<Body3d>(BODY_COMPONENT) {
            let (known, ids) = bodies.take_watched();
            sure &= known;
            marked.extend(ids.iter().filter_map(|id| self.by_entity.get(id)));
        }
        let agents = self.navigation.iter().flat_map(|own| own.agent_nodes());
        kept.walked
            .extend(agents.filter_map(|node| self.index.get(&node).copied()));
        let driven = self.self_driven.iter();
        kept.walked
            .extend(driven.filter_map(|id| self.by_entity.get(id).copied()));
        marked.extend_from_slice(&kept.walked);
        // These place what they like, and it may be back where it was after.
        let unsure = self.animation.is_some() || self.constraints.is_some();
        sure &= !std::mem::replace(&mut kept.unsure, unsure) && !unsure;
        if !sure {
            return None;
        }
        let count = self.objects.len();
        kept.stamps.resize(count, 0);
        let mut all = Vec::with_capacity(marked.len());
        let mut add = |at: usize, all: &mut Vec<usize>| {
            if at < count && kept.stamps[at] == 0 && !self.stock.waits(at) {
                kept.stamps[at] = 1;
                all.push(at);
            }
        };
        marked.into_iter().for_each(|at| add(at, &mut all));
        let mut next = 0;
        while let Some(&at) = all.get(next) {
            next += 1;
            for &child in &self.objects[at].children {
                add(child, &mut all);
            }
        }
        all.iter().for_each(|at| kept.stamps[*at] = 0);
        Some(all)
    }

    /// Work out the matrices of `some`, that hold all below each of them.
    fn some_matrices(&self, some: &[usize], stamps: &mut [u8], worlds: &mut [Mat4]) {
        let bodies = self.world.components().column::<Body3d>(BODY_COMPONENT);
        let bodies = bodies.expect("initialized physics");
        some.iter().for_each(|at| stamps[*at] = 1);
        let mut chain = Vec::new();
        for &start in some {
            // From the first parent that is known down.
            chain.clear();
            let mut current = Some(start);
            while let Some(at) = current.filter(|at| stamps[*at] == 1) {
                stamps[at] = 2;
                chain.push(at);
                current = self.objects[at].parent;
            }
            for &at in chain.iter().rev() {
                let object = &self.objects[at];
                let placed = self.driven_matrix(at, bodies.get(object.entity));
                worlds[at] = placed.unwrap_or_else(|| {
                    let local = self.local_of(at);
                    object.parent.map_or(local, |parent| worlds[parent] * local)
                });
            }
        }
        some.iter().for_each(|at| stamps[*at] = 0);
    }

    /// Which version these matrices are, if they are among the last ones.
    pub fn version_of(&self, worlds: &Matrices) -> Option<u64> {
        let kept = self.known_places();
        let known = kept.pool.iter().rev();
        let mut known = known.filter(|known| Arc::ptr_eq(&known.worlds, worlds));
        known.next().map(|known| known.version)
    }

    /// Objects, each once, that may be somewhere else, or something else, in
    /// one version than in an older one; None: any.
    pub fn changed_between(&self, from: Option<u64>, to: Option<u64>) -> Option<Vec<usize>> {
        let mut changed = self.known_places().between(from?, to?)?;
        changed.sort_unstable();
        changed.dedup();
        Some(changed)
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{game_with, scene, script, steps};
    use crate::*;

    /// Many things that stand, and one with a child that walks.
    fn street(source: &str) -> Game {
        let mut places = vec![
            (1, "Hero", None, [0.0; 3]),
            (2, "Hand", Some(1), [0.0, 1.0, 0.0]),
        ];
        places.extend((10..400).map(|id| (id, "Stone", None, [id as f32, 0.0, 5.0])));
        let scripts = [script(1, "Hero", source)];
        let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
        game.set_smooth(true);
        game
    }

    fn versions(game: &Game) -> Option<Vec<usize>> {
        let kept = game.stage.known_places();
        kept.between(kept.version - 1, kept.version)
    }

    #[test]
    fn a_tick_looks_only_at_what_moves() {
        let mut game = street("fn update(ctx) { if ctx.frame < 20 { ctx.x += 1.0; } }");
        steps(&mut game, 10);
        assert_eq!(versions(&game), Some(vec![0, 1]));
        game.frame(0.5, 0.0).unwrap();
        let x = |game: &Game, node| game.node_world(node).unwrap().w_axis.x;
        assert_eq!((x(&game, 1), x(&game, 2), x(&game, 20)), (9.5, 9.5, 20.0));
        steps(&mut game, 15);
        // Nothing moves: the same list goes on, and nothing is on its way.
        let (version, list) = (game.stage.known_places().version, game.stage.matrices());
        steps(&mut game, 5);
        assert_eq!(game.stage.known_places().version, version);
        assert!(std::sync::Arc::ptr_eq(&list, &game.stage.matrices()));
        game.frame(0.5, 0.0).unwrap();
        assert_eq!((x(&game, 1), x(&game, 2), x(&game, 20)), (19.0, 19.0, 20.0));
    }

    #[test]
    fn what_was_changed_by_hand_is_seen_at_once() {
        let mut game =
            street("fn update(ctx) { if ctx.frame == 9 { let stone = 30; stone.y = 7.0; } }");
        steps(&mut game, 12);
        assert_eq!(game.node_world(30).unwrap().w_axis.y, 7.0);
        game.stage.objects[5].matrix.w_axis.z = -3.0;
        steps(&mut game, 1);
        let node = game.stage.objects[5].node;
        assert_eq!(game.node_world(node).unwrap().w_axis.z, -3.0);
        game.reset().unwrap();
        steps(&mut game, 1);
        assert_eq!(game.node_world(30).unwrap().w_axis.y, 0.0);
        assert_eq!(game.node_world(node).unwrap().w_axis.z, 5.0);
    }
}
