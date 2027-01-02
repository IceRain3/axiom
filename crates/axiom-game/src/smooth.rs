//! What is seen between two ticks. The simulation goes on in steps of a
//! sixtieth; a frame shows every object on its way from where it was before
//! the last step to where it is after it. Only pictures and the scripts that
//! run once a frame (`frame_update`) see that: nothing of the simulation is
//! moved by it, and a host that does not ask for it sees the ticks.
use crate::stage::{check_matrix, Matrices, Stage};
use axiom_core::Result;
use glam::{Mat3, Mat4, Quat, Vec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Nothing goes this far in a tick unless it is somewhere else at once, or
/// it has gone at such a speed before.
const JUMP: f32 = 2.0;

/// What a script did to an object since the last tick, in a frame.
#[derive(Clone, Copy, Default)]
struct Touched {
    placed: bool,
    turned: bool,
}

/// Who an object was at a tick: another one is not on its way from it.
type Who = (u32, Option<usize>, bool);

/// So many objects are one piece of work for a core.
const PIECE: usize = 1024;

/// A matrix that can be mixed: scale, turn, place.
type Parts = (Vec3, Quat, Vec3);

/// A tick and what an object was to its parent then.
type Piece = (u32, Option<Parts>);

/// How far an object went in the world and to its parent, and in which tick:
/// of another one it says nothing.
type Stride = (u32, [f32; 2]);

/// See [`Stage::looks`].
type Look = (Who, Mat4, Piece, bool);

/// A [`Way`] with where it leads.
enum Go {
    There,
    Carried,
    World(Parts, Parts),
    Beside(Parts, Parts),
}

/// How an object goes from one tick to the next.
#[derive(Clone, Copy)]
enum Way {
    /// It is there at once, in the world or as it is to its parent.
    There,
    /// With its parent, to which it is as `Smooth::own` says.
    Carried,
    /// On its own in the world: the number of its way in `Smooth::ways`.
    World(u32),
    /// On its own relative to its parent, which may be on its way too.
    Beside(u32),
}

#[derive(Default)]
pub(crate) struct Smooth {
    pub on: bool,
    /// How far between the ticks the last frame is, 0…1.
    pub share: f32,
    /// World matrices after the tick before the last one, and after that.
    before: Matrices,
    now: Matrices,
    who: Vec<Who>,
    /// Room for the next `who`.
    old: Vec<Who>,
    /// What each object was to its parent after the last tick; no number
    /// where something else placed it.
    own: Vec<Mat4>,
    /// Room for the next `own`.
    next: Vec<Mat4>,
    /// `own` in parts, and the tick they are of: most bones move all the time.
    pieces: Vec<Piece>,
    /// Room for the next `pieces`.
    next_pieces: Vec<Piece>,
    /// Those that are somewhere else than they were, by pieces of work.
    moved: Vec<Vec<usize>>,
    /// From where to where those go that are on a way of their own.
    ways: Vec<(Parts, Parts)>,
    /// Where they are on it in this frame.
    mixed: Vec<Mat4>,
    tick: u32,
    /// What the host shows. Bones of characters outside of it go from tick to
    /// tick without the steps between.
    pub view: Option<Mat4>,
    unseen: Vec<bool>,
    /// How far each object went in the last tick, in the world and to its
    /// parent.
    stride: Vec<Stride>,
    /// The same in the tick before.
    last: Vec<Stride>,
    /// Those that are there at once whatever their way, and those that got
    /// another parent.
    odd: BTreeMap<usize, (bool, bool)>,
    /// Those that are somewhere else than before, parents first, and how
    /// each of them goes.
    moving: Vec<(usize, Option<usize>, Way)>,
    /// The place of an object among them, counted from one.
    slot: Vec<u32>,
    touched: BTreeMap<usize, Touched>,
    /// Where all objects are seen; those that do not move are where they
    /// are in `now`.
    seen: Matrices,
    /// A frame is being worked out.
    framing: bool,
    /// What scripts put somewhere else in this frame, with all below.
    aside: BTreeSet<usize>,
    shown: bool,
    /// Which matrices `now` is ([`Stage::version_of`]).
    version: Option<u64>,
    /// Nodes that scripts do not want smoothed.
    pub rough: BTreeSet<u32>,
    /// Objects that were teleported since the last tick.
    pub teleported: BTreeSet<usize>,
}

fn parts(matrix: Mat4) -> Option<Parts> {
    let parts = matrix.to_scale_rotation_translation();
    let size = parts.0.abs().max_element();
    if size.max(1.0) * 1e-3 > parts.0.abs().min_element() {
        // One without a size has no turn to tell the rest by.
        let again = Mat4::from_scale_rotation_translation(parts.0, parts.1, parts.2);
        let same = again.abs_diff_eq(matrix, 1e-3 * size.max(1.0));
        return same.then_some(parts);
    }
    // One that is sheared has no parts.
    let sides = Mat3::from_mat4(matrix);
    let sheared = |a: Vec3, b: Vec3, sizes: f32| a.dot(b).abs() > 1e-3 * sizes.abs();
    let (x, y, z) = (sides.x_axis, sides.y_axis, sides.z_axis);
    let even = !(sheared(x, y, parts.0.x * parts.0.y)
        || sheared(x, z, parts.0.x * parts.0.z)
        || sheared(y, z, parts.0.y * parts.0.z));
    (even && matrix.is_finite()).then_some(parts)
}

/// `share` of the way from one to the other.
fn mix(from: &Parts, to: &Parts, share: f32) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        from.0.lerp(to.0, share),
        from.1.slerp(to.1, share),
        from.2.lerp(to.2, share),
    )
}

/// Where the way begins and ends. What a script set in a frame is there.
fn ends(from: Mat4, to: Mat4, touched: Touched) -> Option<(Parts, Parts)> {
    let (mut from, to) = (parts(from)?, parts(to)?);
    if touched.turned {
        (from.0, from.1) = (to.0, to.1);
    }
    if touched.placed {
        from.2 = to.2;
    }
    Some((from, to))
}

/// Whether going this far in a tick is being somewhere else at once.
fn jumps(went: f32, last: f32) -> bool {
    went > JUMP && went > last * 3.0
}

impl Smooth {
    pub fn is_framing(&self) -> bool {
        self.framing
    }

    /// The whole world was moved: everything is on the same way as before,
    /// somewhere else.
    pub fn shift(&mut self, by: Vec3) {
        self.version = None;
        for matrices in [&mut self.before, &mut self.now, &mut self.seen] {
            for matrix in Arc::make_mut(matrices) {
                matrix.w_axis += by.extend(0.0);
            }
        }
    }
}

impl Stage {
    /// The parent an object follows: nothing else places it.
    fn followed(&self, index: usize) -> Option<usize> {
        self.objects[index]
            .parent
            .filter(|_| self.driven_matrix(index, self.body(index)).is_none())
    }

    /// A tick is over: frames after it go from the one before to it.
    pub fn remember(&mut self) {
        if !self.smooth.on {
            return;
        }
        let now = self.matrices();
        let count = now.len();
        // What it says of those that wait in a pool is old, and does not
        // count: they come back in another incarnation.
        self.mark_unseen(&now);
        let others = self.stock.take_changed();
        let version = self.version_of(&now);
        let known = !others && self.smooth.now.len() == count && self.smooth.who.len() == count;
        let changed = match known {
            true => self.changed_between(self.smooth.version, version),
            false => None,
        };
        self.smooth.version = version;
        let old = match &changed {
            Some(changed) => self.look_at_some(&now, changed),
            None => {
                let who = self.look_at_all(&now);
                std::mem::replace(&mut self.smooth.who, who)
            }
        };
        let smooth = &mut self.smooth;
        smooth.shown = false;
        smooth.touched.clear();
        smooth.odd.clear();
        std::mem::swap(&mut smooth.last, &mut smooth.stride);
        smooth.before = std::mem::replace(&mut smooth.now, now.clone());
        let teleported = std::mem::take(&mut smooth.teleported);
        // New objects were nowhere before.
        let known = smooth.before.len();
        if known != count {
            let before = Arc::make_mut(&mut smooth.before);
            before.truncate(count);
            before.extend(&now[known.min(count)..]);
            smooth.own.resize(count, Mat4::ZERO);
            smooth.slot.resize(count, 0);
            smooth.seen = now.clone();
        } else if others {
            smooth.seen = now.clone();
        } else {
            // The others are there already.
            let seen = Arc::make_mut(&mut smooth.seen);
            for (index, ..) in &smooth.moving {
                seen[*index] = now[*index];
            }
        }
        for (index, ..) in smooth.moving.drain(..) {
            if let Some(slot) = smooth.slot.get_mut(index) {
                *slot = 0;
            }
        }
        smooth.ways.clear();
        self.smooth.stride.resize(count, (0, [0.0; 2]));
        let wanted = std::mem::take(&mut self.smooth.moved);
        let mut order = Vec::with_capacity(wanted.iter().map(Vec::len).sum());
        for &index in wanted.iter().flatten() {
            self.queue(index, &mut order);
        }
        self.smooth.moved = wanted;
        self.smooth.moving.reserve(order.len());
        for index in order {
            // Something else than its parent places it.
            let driven = self.smooth.next[index].is_nan();
            let parent = self.objects[index].parent.filter(|_| !driven);
            let same = old.get(index).is_some_and(|old| {
                let new = &self.smooth.who[index];
                (old.0, old.2) == (new.0, new.2)
            });
            let moved = old.get(index).map(|old| old.1) != Some(self.smooth.who[index].1);
            let rough = &self.smooth.rough;
            let at_once = !same
                || (!teleported.is_empty() && teleported.contains(&index))
                || (!rough.is_empty() && rough.contains(&self.objects[index].node));
            if at_once || moved {
                self.smooth.odd.insert(index, (at_once, moved));
            }
            self.plan(index, parent, true);
        }
        self.smooth.old = old;
        let smooth = &mut self.smooth;
        match changed {
            Some(changed) => {
                for at in changed {
                    smooth.own[at] = smooth.next[at];
                    smooth.pieces[at] = smooth.next_pieces[at];
                }
            }
            None => {
                std::mem::swap(&mut smooth.own, &mut smooth.next);
                std::mem::swap(&mut smooth.pieces, &mut smooth.next_pieces);
            }
        }
    }

    /// Who each object is, what it is to its parent now and whether it is
    /// somewhere else than after the last tick.
    fn look_at_all(&mut self, now: &[Mat4]) -> Vec<Who> {
        let count = self.objects.len();
        let smooth = &mut self.smooth;
        smooth.tick = smooth.tick.wrapping_add(1).max(1);
        // What it says of those that wait in a pool is old, and does not
        // count: they come back in another incarnation.
        let mut who = std::mem::take(&mut smooth.old);
        let mut next = std::mem::take(&mut smooth.next);
        let mut pieces = std::mem::take(&mut smooth.next_pieces);
        let mut moved = std::mem::take(&mut smooth.moved);
        who.resize(count, (u32::MAX, None, false));
        next.resize(count, Mat4::ZERO);
        pieces.resize(count, (0, None));
        moved.resize_with(count.div_ceil(PIECE), Vec::new);
        let looks = self.looks(now);
        let stock = &self.stock;
        let work = |(piece, (((who, next), pieces), moved)): (usize, _)| {
            let (who, next): (&mut [Who], &mut [Mat4]) = (who, next);
            let (pieces, moved): (&mut [Piece], &mut Vec<usize>) = (pieces, moved);
            moved.clear();
            for at in 0..who.len() {
                let index = piece * PIECE + at;
                if stock.waits(index) {
                    continue;
                }
                let goes;
                (who[at], next[at], pieces[at], goes) = looks(index);
                if goes {
                    moved.push(index);
                }
            }
        };
        if count > PIECE {
            (who.par_chunks_mut(PIECE))
                .zip(next.par_chunks_mut(PIECE))
                .zip(pieces.par_chunks_mut(PIECE))
                .zip(moved.par_iter_mut())
                .enumerate()
                .for_each(work);
        } else if let Some(moved) = moved.first_mut() {
            work((0, (((&mut who[..], &mut next[..]), &mut pieces[..]), moved)));
        }
        drop(looks);
        let smooth = &mut self.smooth;
        (smooth.next, smooth.next_pieces, smooth.moved) = (next, pieces, moved);
        who
    }

    /// The same for some objects, when nothing happened to the others. Returns
    /// a list that says of them who they were before.
    fn look_at_some(&mut self, now: &[Mat4], some: &[usize]) -> Vec<Who> {
        let count = self.objects.len();
        let smooth = &mut self.smooth;
        smooth.tick = smooth.tick.wrapping_add(1).max(1);
        smooth.next.resize(count, Mat4::ZERO);
        smooth.next_pieces.resize(count, (0, None));
        smooth.pieces.resize(count, (0, None));
        let mut old = std::mem::take(&mut smooth.old);
        old.resize(count, (u32::MAX, None, false));
        let looks = self.looks(now);
        let wanted = some.iter().filter(|at| !self.stock.waits(**at));
        let found: Vec<(usize, Look)> = match some.len() > PIECE {
            true => {
                let wanted: Vec<usize> = wanted.copied().collect();
                let all = wanted.par_iter().with_min_len(PIECE / 4);
                all.map(|at| (*at, looks(*at))).collect()
            }
            false => wanted.map(|at| (*at, looks(*at))).collect(),
        };
        drop(looks);
        let smooth = &mut self.smooth;
        smooth.moved.truncate(1);
        smooth.moved.resize_with(1, Vec::new);
        smooth.moved[0].clear();
        for (at, (who, own, piece, moved)) in found {
            old[at] = std::mem::replace(&mut smooth.who[at], who);
            (smooth.next[at], smooth.next_pieces[at]) = (own, piece);
            if moved {
                smooth.moved[0].push(at);
            }
        }
        old
    }

    /// Who an object is, what it is to its parent, that in parts when it will
    /// be on its way from there or to it, and whether it is somewhere else
    /// than after the last tick.
    fn looks<'a>(&'a self, now: &'a [Mat4]) -> impl Fn(usize) -> Look + Sync + 'a {
        let smooth = &self.smooth;
        let components = self.world.components();
        let bodies = components
            .column::<axiom_physics::Body3d>(axiom_physics::BODY_COMPONENT)
            .ok()
            .filter(|bodies| !bodies.is_empty());
        let others = self.navigation.is_some() || self.animation.is_some();
        move |index| {
            let object = &self.objects[index];
            let times = self.incarnations.get(index).copied().unwrap_or_default();
            let who = (times, object.parent, self.alive(index));
            // It was nowhere before when it is new.
            let was = smooth.now.get(index);
            let moved = was.is_some_and(|was| *was != now[index]);
            let body = bodies.and_then(|bodies| bodies.get(object.entity));
            let driven = object.parent.is_some()
                && (body.is_some() || others)
                && self.driven_matrix(index, body).is_some();
            let own = match driven {
                true => Mat4::NAN,
                false => self.local_of(index),
            };
            let goes = !driven
                && object.parent.is_some()
                && smooth.unseen.get(index) != Some(&true)
                && smooth.own.get(index).is_some_and(|was| *was != own);
            let piece = match goes {
                true => (smooth.tick, parts(own)),
                false => (0, None),
            };
            (who, own, piece, moved)
        }
    }

    /// Find the characters that are nowhere near what is shown.
    fn mark_unseen(&mut self, now: &[Mat4]) {
        let mut unseen = std::mem::take(&mut self.smooth.unseen);
        unseen.clear();
        // Nobody asks when it is empty.
        if let Some(view) = self.smooth.view.filter(|_| !self.animators.is_empty()) {
            unseen.resize(self.objects.len(), false);
            let (index, objects) = (&self.index, &self.objects);
            let find = |node: u32, at: usize| match objects.get(at) {
                Some(object) if object.node == node => Some(at),
                _ => index.get(&node).copied(),
            };
            self.animators.places(find, |places| {
                let known = || places.iter().filter_map(|at| now.get(*at as usize));
                let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
                for matrix in known() {
                    let place = matrix.w_axis.truncate();
                    (min, max) = (min.min(place), max.max(place));
                }
                // Meshes go farther than the bones they hang on. One that is
                // larger still is only shown as of the last tick.
                let more = Vec3::splat((max - min).max_element() * 0.5 + 0.5);
                if !crate::meshes::maybe_visible(view, Mat4::IDENTITY, min - more, max + more) {
                    for at in places.iter().skip(1) {
                        if let Some(unseen) = unseen.get_mut(*at as usize) {
                            *unseen = true;
                        }
                    }
                }
            });
        }
        self.smooth.unseen = unseen;
    }

    /// Put an object that moves behind those above it that do.
    fn queue(&mut self, index: usize, order: &mut Vec<usize>) {
        let from = order.len();
        let mut current = Some(index);
        while let Some(at) = current {
            let still = self.smooth.before[at] == self.smooth.now[at];
            if self.smooth.slot[at] != 0 || (still && !self.smooth.touched.contains_key(&at)) {
                break;
            }
            // Its place is told below.
            self.smooth.slot[at] = u32::MAX;
            order.push(at);
            current = self.objects[at].parent;
        }
        order[from..].reverse();
    }

    /// Find out how an object goes from the last tick but one to the last;
    /// `fresh`: right after that, and not after a script changed something.
    fn plan(&mut self, index: usize, parent: Option<usize>, fresh: bool) {
        let smooth = &self.smooth;
        let (at_once, other_parent) = smooth.odd.get(&index).copied().unwrap_or_default();
        let (a, b) = (smooth.before[index], smooth.now[index]);
        let touched = smooth.touched.get(&index).copied().unwrap_or_default();
        let last = match smooth.last.get(index) {
            Some((tick, last)) if *tick == smooth.tick.wrapping_sub(1) => *last,
            _ => [0.0; 2],
        };
        let went = a.w_axis.distance(b.w_axis);
        // Constraints put it elsewhere than its parent and its place say.
        let plain = self.constraints.is_none();
        let free = |at_once: bool| match ends(a, b, touched) {
            Some((from, to)) if !at_once => Go::World(from, to),
            _ => Go::There,
        };
        let (way, aside) = match parent {
            None => (free(at_once || jumps(went, last[0])), 0.0),
            Some(_) if fresh && plain && smooth.unseen.get(index) == Some(&true) => {
                (Go::Carried, 0.0)
            }
            Some(parent) => {
                let own = match fresh {
                    true => smooth.next[index],
                    false => self.local_of(index),
                };
                let kept = plain && !other_parent && !smooth.touched.contains_key(&index);
                // What it was and is to its parent is known: no need to find
                // that out of where it is in the world.
                let known = fresh && kept && !at_once && smooth.own[index].is_finite();
                if kept && smooth.own[index] == own {
                    (Go::Carried, 0.0)
                } else {
                    let (from, to) = match known {
                        true => (smooth.own[index], own),
                        false => (
                            smooth.before[parent].inverse() * a,
                            smooth.now[parent].inverse() * b,
                        ),
                    };
                    let aside = smooth.now[parent]
                        .transform_vector3((to.w_axis - from.w_axis).truncate())
                        .length();
                    // Its parent is somewhere else at once and it is not: it
                    // was put back to where it was in the world.
                    let slot = smooth.slot[parent];
                    let above = smooth.moving.get((slot as usize).wrapping_sub(1));
                    let leapt = above.is_some_and(|(_, _, way)| matches!(way, Way::There));
                    let back = went < aside && (leapt || jumps(aside, last[1]));
                    let own = other_parent || back;
                    let way = if at_once {
                        Go::There
                    } else if own {
                        free(jumps(went, last[0]))
                    } else if known {
                        let piece = |pieces: &[Piece], tick: u32, whole: Mat4| {
                            let piece = pieces.get(index).filter(|piece| piece.0 == tick);
                            piece.map_or_else(|| parts(whole), |piece| piece.1)
                        };
                        let tick = smooth.tick;
                        let from = piece(&smooth.pieces, tick.wrapping_sub(1), from);
                        let to = piece(&smooth.next_pieces, tick, to);
                        match from.zip(to) {
                            Some((from, to)) if !jumps(aside, last[1]) => Go::Beside(from, to),
                            _ => Go::There,
                        }
                    } else {
                        match ends(from, to, touched) {
                            Some((from, to)) if !jumps(aside, last[1]) => Go::Beside(from, to),
                            _ => Go::There,
                        }
                    };
                    (way, aside)
                }
            }
        };
        let smooth = &mut self.smooth;
        smooth.stride[index] = (smooth.tick, [went, aside]);
        let number = smooth.ways.len() as u32;
        let way = match way {
            Go::There => Way::There,
            Go::Carried => Way::Carried,
            Go::World(from, to) => {
                smooth.ways.push((from, to));
                Way::World(number)
            }
            Go::Beside(from, to) => {
                smooth.ways.push((from, to));
                Way::Beside(number)
            }
        };
        match smooth.slot[index] {
            0 | u32::MAX => {
                smooth.moving.push((index, parent, way));
                smooth.slot[index] = smooth.moving.len() as u32;
            }
            slot => smooth.moving[slot as usize - 1] = (index, parent, way),
        }
    }

    /// A frame begins, `share` of a tick after the last one: until
    /// [`Stage::end_frame`] objects are where they are seen.
    pub fn begin_frame(&mut self, share: f32) {
        let smooth = &mut self.smooth;
        smooth.share = share.clamp(0.0, 1.0);
        smooth.shown = false;
        if !smooth.on || smooth.now.len() != self.objects.len() {
            return;
        }
        smooth.framing = true;
        if smooth.moving.is_empty() {
            return;
        }
        let share = smooth.share;
        let seen = Arc::make_mut(&mut smooth.seen);
        let halfway = |(from, to): &(Parts, Parts)| mix(from, to, share);
        smooth.mixed.clear();
        match smooth.ways.len() > PIECE {
            true => (smooth.ways.par_iter().with_min_len(PIECE / 2))
                .map(halfway)
                .collect_into_vec(&mut smooth.mixed),
            false => smooth.mixed.extend(smooth.ways.iter().map(halfway)),
        }
        let mixed = |way: &u32| smooth.mixed[*way as usize];
        for (index, parent, way) in &smooth.moving {
            seen[*index] = match (way, parent) {
                (Way::World(way), _) => mixed(way),
                (Way::Beside(way), Some(parent)) => seen[*parent] * mixed(way),
                (Way::Carried, Some(parent)) => seen[*parent] * smooth.own[*index],
                (Way::There, Some(parent)) => {
                    seen[*parent] * (smooth.now[*parent].inverse() * smooth.now[*index])
                }
                _ => smooth.now[*index],
            };
        }
    }

    /// The matrix of an object during a frame; `None` outside of one.
    pub(crate) fn seen_world(&self, index: usize) -> Option<Mat4> {
        let smooth = &self.smooth;
        if !smooth.framing {
            return None;
        }
        let mut below = Mat4::IDENTITY;
        let mut current = index;
        // Up to one that is on its way, or that is where it is by itself.
        for _ in 0..=self.objects.len() {
            let moves = smooth.slot.get(current).is_some_and(|slot| *slot != 0);
            if moves && !smooth.aside.contains(&current) {
                return Some(smooth.seen[current] * below);
            }
            if let Some(world) = self.driven_matrix(current, self.body(current)) {
                return Some(world * below);
            }
            below = self.local_of(current) * below;
            match self.objects[current].parent {
                Some(parent) => current = parent,
                None => return Some(below),
            }
        }
        Some(below)
    }

    /// Do something with where the objects are for the simulation.
    pub fn in_tick<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let framing = std::mem::take(&mut self.smooth.framing);
        let done = work(self);
        self.smooth.framing = framing;
        done
    }

    /// A script puts an object somewhere during a frame. What it left as it
    /// was seen stays on its way: one that is only turned goes on moving.
    pub(crate) fn place_seen(&mut self, index: usize, world: Mat4) -> Result<()> {
        check_matrix(world)?;
        let seen = self.seen_world(index).unwrap_or(world);
        let far =
            |a: glam::Vec4, b: glam::Vec4| !a.abs_diff_eq(b, 1e-5 * (1.0 + b.abs().max_element()));
        let placed = far(world.w_axis, seen.w_axis);
        let turned = !Mat3::from_mat4(world).abs_diff_eq(Mat3::from_mat4(seen), 1e-5);
        self.in_tick(|stage| {
            let now = stage.world_of(index);
            let mut target = if turned { world } else { now };
            target.w_axis = if placed { world.w_axis } else { now.w_axis };
            stage.set_world(index, target)
        })?;
        let below = self.subtree(index);
        let smooth = &mut self.smooth;
        let touched = smooth.touched.entry(index).or_default();
        touched.placed |= placed;
        touched.turned |= turned;
        smooth.aside.extend(below);
        if let Some(place) = Arc::make_mut(&mut smooth.seen).get_mut(index) {
            *place = world;
            // This one is known again; those below follow it.
            smooth.aside.remove(&index);
            if smooth.slot[index] == 0 {
                smooth.moving.push((index, None, Way::There));
                smooth.slot[index] = smooth.moving.len() as u32;
            }
        }
        Ok(())
    }

    /// The frame is over: remember what it shows. Whether a script moved
    /// something for the simulation too.
    pub fn end_frame(&mut self) -> bool {
        if !self.smooth.framing {
            return false;
        }
        // Joined or gone during the frame: the next tick knows them.
        let known = self.smooth.now.len();
        let whole = known == self.objects.len();
        let changed: BTreeSet<usize> = self
            .smooth
            .touched
            .keys()
            .flat_map(|index| self.subtree(*index))
            .filter(|index| *index < known)
            .collect();
        if changed.is_empty() {
            self.smooth.framing = false;
            self.smooth.shown = whole;
            return false;
        }
        let seen: Vec<(usize, Option<Mat4>)> = changed
            .iter()
            .map(|index| (*index, self.seen_world(*index)))
            .collect();
        self.smooth.framing = false;
        self.smooth.aside.clear();
        let now: Vec<Mat4> = changed.iter().map(|index| self.world_of(*index)).collect();
        let smooth = &mut self.smooth;
        let shown = Arc::make_mut(&mut smooth.seen);
        for (index, world) in seen {
            shown[index] = world.unwrap_or(shown[index]);
        }
        let places = Arc::make_mut(&mut smooth.now);
        for (index, world) in changed.iter().zip(now) {
            places[*index] = world;
        }
        // Those that did not move before come behind their parents.
        let mut order: Vec<usize> = changed.into_iter().collect();
        order.sort_by_key(|index| self.depth(*index));
        let late = order
            .iter()
            .any(|index| matches!(self.smooth.slot[*index], 0) || self.parent_later(*index));
        for &index in &order {
            let was = self.smooth.stride[index];
            self.plan(index, self.followed(index), false);
            self.smooth.stride[index] = was;
        }
        if late {
            self.sort_moving();
        }
        self.smooth.shown = whole;
        true
    }

    fn depth(&self, index: usize) -> usize {
        let mut depth = 0;
        let mut current = self.objects[index].parent;
        while let Some(parent) = current {
            depth += 1;
            if depth > self.objects.len() {
                break;
            }
            current = self.objects[parent].parent;
        }
        depth
    }

    /// Whether the parent of a moving object comes after it.
    fn parent_later(&self, index: usize) -> bool {
        let slot = |index: usize| self.smooth.slot[index];
        self.objects[index]
            .parent
            .is_some_and(|parent| slot(parent) > slot(index))
    }

    fn sort_moving(&mut self) {
        let mut moving = std::mem::take(&mut self.smooth.moving);
        moving.sort_by_cached_key(|(index, ..)| self.depth(*index));
        for (at, (index, ..)) in moving.iter().enumerate() {
            self.smooth.slot[*index] = at as u32 + 1;
        }
        self.smooth.moving = moving;
    }

    /// World matrices as the last frame shows them, for whoever draws.
    pub fn shown(&self) -> Matrices {
        if self.smooth.shown {
            self.smooth.seen.clone()
        } else {
            self.matrices()
        }
    }

    pub fn is_shown(&self) -> bool {
        self.smooth.shown
    }

    pub fn set_shown(&mut self, shown: bool) {
        self.smooth.shown = shown;
    }

    /// Something was moved from outside: it is seen where it is.
    pub fn forget_shown(&mut self) {
        self.smooth.shown = false;
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{body, game_with, scene, script, steps, text};
    use crate::*;

    fn x(game: &Game, node: u32) -> f32 {
        game.node_world(node).unwrap().w_axis.x
    }

    fn smooth(source: &str) -> Game {
        let places = [
            (1, "Mover", None, [0.0; 3]),
            (2, "Child", Some(1), [0.0, 0.0, 2.0]),
            (3, "Camera", None, [0.0; 3]),
        ];
        let mut game = game_with(
            &scene(&places),
            vec![],
            &[script(1, "Mover", source)],
            |_| Ok(()),
        );
        game.set_smooth(true);
        game
    }

    const DT: f32 = 1.0 / 240.0;

    #[test]
    fn frames_show_objects_on_their_way() {
        let mut game = smooth("fn update(ctx) { ctx.x += 1.0; ctx.yaw += 30.0; }");
        steps(&mut game, 3);
        let mut seen = Vec::new();
        for share in [0.0, 0.25, 0.5, 0.75, 1.0] {
            game.frame(share, DT).unwrap();
            seen.push(x(&game, 1));
            // The child stays at its distance while its parent turns.
            let [mover, child] = [1, 2].map(|node| game.node_world(node).unwrap().w_axis);
            assert!((mover.distance(child) - 2.0).abs() < 1e-3);
            let drawn = game.render_objects().find(|object| object.node == 1);
            assert!(drawn.is_none_or(|object| object.matrix.w_axis.x == x(&game, 1)));
        }
        assert_eq!(seen, [2.0, 2.25, 2.5, 2.75, 3.0]);
        // The simulation knows nothing of it.
        steps(&mut game, 1);
        game.frame(1.0, DT).unwrap();
        assert_eq!(x(&game, 1), 4.0);
        // A host that does not ask sees the ticks.
        game.set_smooth(false);
        steps(&mut game, 1);
        game.frame(0.0, DT).unwrap();
        assert_eq!(x(&game, 1), 5.0);
    }

    #[test]
    fn what_jumps_is_there_at_once() {
        for source in [
            "fn update(ctx) { if ctx.frame == 3 { ctx.x = 50.0; } }",
            "fn update(ctx) { if ctx.frame == 3 { ctx.teleport(vec3(0.5, 0, 0)); } }",
            "fn start(ctx) { ctx.smooth = false; } fn update(ctx) { ctx.x += 0.5; }",
        ] {
            let mut game = smooth(source);
            steps(&mut game, 3);
            let there = x(&game, 1);
            assert!(there >= 0.5);
            game.frame(0.5, DT).unwrap();
            assert_eq!(x(&game, 1), there, "{source}");
            assert_eq!(x(&game, 2), there, "its children too: {source}");
        }
        // One that is fast all the time is not a jump.
        let mut game = smooth("fn update(ctx) { ctx.x += 5.0; }");
        steps(&mut game, 5);
        game.frame(0.5, DT).unwrap();
        assert_eq!(x(&game, 1), 22.5);
    }

    #[test]
    fn scripts_run_in_every_frame_and_lose_no_mouse() {
        let mut game = smooth(
            r#"fn start(ctx) { ctx.state.seen = 0.0; ctx.state.ticked = 0.0; ctx.state.calls = 0; ctx.state.time = 0.0; ctx.state.downs = 0; }
            fn update(ctx) { ctx.state.ticked += ctx.mouse_dx; ctx.x += 1.0; }
            fn frame_update(ctx) {
                ctx.state.calls += 1; ctx.state.time += ctx.dt; ctx.state.seen += ctx.mouse_dx;
                if ctx.key_down("E") { ctx.state.downs += 1; }
                ctx.yaw = ctx.state.seen;
                let eye = ctx.find("Camera");
                eye.position = ctx.position + vec3(0, 2, 0);
            }"#,
        );
        steps(&mut game, 2);
        let mut moved = 0.0;
        for frame in 0..40 {
            moved += 3.0;
            game.set_pointer(events::PointerInput {
                motion: [3.0, 0.0],
                inside: true,
                ..Default::default()
            });
            if frame == 5 {
                game.set_key("E", true);
            }
            if frame % 4 == 3 {
                steps(&mut game, 1);
            }
            let share = (frame % 4) as f32 / 4.0 + 0.25;
            game.frame(share % 1.0, DT).unwrap();
            // The camera goes with what is seen, not a tick behind.
            assert!((x(&game, 3) - x(&game, 1)).abs() < 1e-4, "frame {frame}");
        }
        assert_eq!(text(&game, 1, "calls"), "40");
        assert_eq!(text(&game, 1, "downs"), "1");
        assert_eq!(text(&game, 1, "seen"), format!("{moved:.1}"));
        assert_eq!(text(&game, 1, "ticked"), format!("{moved:.1}"));
        let time: f32 = text(&game, 1, "time").parse().unwrap();
        assert!((time - 40.0 * DT).abs() < 1e-4);
        // Turning in frames did not hold the mover back: a metre a tick.
        steps(&mut game, 1);
        game.frame(1.0, DT).unwrap();
        assert!((x(&game, 1) - 13.0).abs() < 1e-3, "{}", x(&game, 1));
    }

    /// A body that is turned in frames falls as it would by itself.
    #[test]
    fn frames_leave_the_simulation_alone() {
        let run = |source: &str, frames: bool| {
            let places = [(1, "Body", None, [0.0, 50.0, 0.0])];
            let mut game = game_with(
                &scene(&places),
                vec![body(1, true)],
                &[script(1, "Body", source)],
                |_| Ok(()),
            );
            game.set_smooth(frames);
            for _ in 0..60 {
                steps(&mut game, 1);
                if frames {
                    for share in [0.1, 0.4, 0.9] {
                        game.frame(share, DT).unwrap();
                    }
                }
            }
            game.set_smooth(false);
            game.node_world(1).unwrap().w_axis.y
        };
        let alone = run("fn update(ctx) {}", false);
        assert!(alone < 46.0, "it falls: {alone}");
        assert_eq!(run("fn update(ctx) {}", true), alone);
        let turned = run("fn frame_update(ctx) { ctx.yaw += 1.0; }", true);
        assert!((turned - alone).abs() < 1e-3, "{turned} {alone}");
    }

    #[test]
    fn a_mistake_in_a_frame_is_told_like_others() {
        let mut game = smooth("fn frame_update(ctx) { ctx.nonsense(); }");
        steps(&mut game, 1);
        let error = game.frame(0.5, DT).unwrap_err();
        assert!(error.0.contains("nonsense"), "{error}");
        game.set_script_errors_stop(false);
        game.frame(0.5, DT).unwrap();
        game.frame(0.5, DT).unwrap();
        assert_eq!(game.drain_script_logs().len(), 1, "switched off");
    }

    /// The origin of a large world is put back by hand: the parent jumps and
    /// its child is put back to where it was.
    #[test]
    fn a_child_that_stays_while_its_parent_jumps_is_seen_to_stay() {
        for jump in [96.0, 1.0] {
            let mut game = smooth(&format!(
                r#"fn start(ctx) {{ ctx.state.back = 0.0; ctx.state.own = 3.0; }}
                fn update(ctx) {{
                    let child = ctx.child("Child");
                    ctx.x -= 0.07;
                    if ctx.frame % 10 == 0 {{
                        ctx.state.back += {jump:?};
                        if {jump:?} > 2.0 {{ ctx.x += {jump:?}; }} else {{ ctx.teleport(ctx.position + vec3({jump:?}, 0, 0)); }}
                    }}
                    child.local_position = vec3(3.0 - ctx.state.back, 0, 0);
                }}"#
            ));
            for tick in 1..=45 {
                steps(&mut game, 1);
                let end = 3.0 - 0.07 * tick as f32;
                for share in [0.0, 0.3, 0.7, 1.0] {
                    game.frame(share, DT).unwrap();
                    let seen = x(&game, 2);
                    assert!(
                        tick == 1 || (end - 1e-3..end + 0.071).contains(&seen),
                        "tick {tick}, {share}: {seen}, not {end}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_object_that_changes_its_parent_goes_on_its_way() {
        let mut game = smooth(
            r#"fn update(ctx) {
                let child = ctx.find("Child");
                child.x += 0.5;
                if ctx.frame == 5 { child.parent = ctx.find("Camera"); }
                if ctx.frame == 8 { child.parent = (); }
            }"#,
        );
        for tick in 1..=12 {
            steps(&mut game, 1);
            game.frame(0.5, DT).unwrap();
            assert!(
                (x(&game, 2) - (0.5 * tick as f32 - 0.25)).abs() < 1e-4,
                "{tick}"
            );
        }
    }

    /// The plan of a tick shows what working everything out anew in every
    /// frame would.
    #[test]
    fn the_plan_shows_the_same_as_mixing_every_matrix() {
        let places = [
            (1, "Root", None, [0.0; 3]),
            (2, "Arm", Some(1), [2.0, 0.0, 0.0]),
            (3, "Hand", Some(2), [1.0, 1.0, 0.0]),
            (4, "Still", None, [5.0, 0.0, 0.0]),
            (5, "On still", Some(4), [0.0, 1.0, 0.0]),
            (6, "Finger", Some(3), [0.5, 0.0, 0.0]),
        ];
        let source = r#"fn update(ctx) {
            if ctx.frame % 7 < 5 { ctx.x += 0.3; ctx.yaw += 20.0; }
            let hand = ctx.find("Hand");
            if ctx.frame % 3 != 0 { hand.local_rotation = vec3(0, 0, ctx.frame * 9); }
            let other = ctx.find("On still");
            if ctx.frame % 4 == 1 { other.y += 0.2; }
        }"#;
        let scripts = [script(1, "Root", source)];
        let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
        game.set_smooth(true);
        let parent = [None, Some(0), Some(1), None, Some(3), Some(2)];
        let ticked = |game: &Game| game.stage.matrices().to_vec();
        let mut before = ticked(&game);
        for tick in 0..60 {
            steps(&mut game, 1);
            let now = ticked(&game);
            for share in [0.2, 0.9] {
                game.frame(share, DT).unwrap();
                let mut expected: Vec<Mat4> = Vec::new();
                for (at, parent) in parent.iter().enumerate() {
                    let of = |all: &[Mat4]| match parent {
                        Some(parent) => all[*parent].inverse() * all[at],
                        None => all[at],
                    };
                    let [a, b] = [of(&before), of(&now)].map(|m| m.to_scale_rotation_translation());
                    let own = Mat4::from_scale_rotation_translation(
                        a.0.lerp(b.0, share),
                        a.1.slerp(b.1, share),
                        a.2.lerp(b.2, share),
                    );
                    expected.push(parent.map_or(own, |parent| expected[parent] * own));
                }
                for (at, expected) in expected.iter().enumerate() {
                    let seen = game.node_world(at as u32 + 1).unwrap();
                    assert!(seen.abs_diff_eq(*expected, 1e-4), "tick {tick}, {at}");
                }
            }
            before = now;
        }
    }

    /// `cargo test --release -p axiom-game --lib frame_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn frame_costs() {
        for (what, moves) in [("still", false), ("all moving", true)] {
            let places: Vec<_> = (1..=4000)
                .map(|node| {
                    (
                        node,
                        "Thing",
                        (node > 1).then_some(1),
                        [node as f32, 0.0, 0.0],
                    )
                })
                .collect();
            let source = if moves {
                "fn update(ctx) { ctx.x += 0.1; }"
            } else {
                ""
            };
            let scripts = [script(1, "Thing", source)];
            let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
            game.set_smooth(true);
            steps(&mut game, 3);
            let start = std::time::Instant::now();
            for _ in 0..100 {
                game.frame(0.5, DT).unwrap();
                std::hint::black_box(game.render_objects().count());
            }
            let frame = start.elapsed() / 100;
            let start = std::time::Instant::now();
            steps(&mut game, 100);
            let tick = start.elapsed() / 100;
            eprintln!("4000 objects, {what}: {frame:?} a frame, {tick:?} a tick");
        }
    }

    #[test]
    fn a_sheared_matrix_has_no_parts() {
        use super::parts;
        use glam::Quat;
        let turn = Quat::from_euler(glam::EulerRot::XYZ, 0.4, 1.2, -2.0);
        for scale in [[1.0; 3], [2.0, 0.5, 30.0], [-1.0, 1.0, 1.0], [1e-3; 3]] {
            let whole = Mat4::from_scale_rotation_translation(scale.into(), turn, Vec3::ONE * 9.0);
            let (size, turn, place) = parts(whole).unwrap();
            let again = Mat4::from_scale_rotation_translation(size, turn, place);
            assert!(again.abs_diff_eq(whole, 1e-3), "{scale:?}");
        }
        let turned = Mat4::from_quat(Quat::from_rotation_z(0.5));
        let sheared = Mat4::from_scale(Vec3::new(1.0, 3.0, 1.0)) * turned;
        assert!(parts(sheared).is_none());
        assert!(parts(Mat4::NAN).is_none());
    }

    /// Many objects are shared out among the cores: each is where it is when
    /// it is one of a few.
    #[test]
    fn a_crowd_moves_as_one_does() {
        let run = |count: u32| {
            let places: Vec<_> = (1..=count)
                .map(|id| {
                    let parent = (id % 3 != 1).then(|| id - 1);
                    (id, "One", parent, [0.0, 0.0, 1.0])
                })
                .collect();
            let code = "fn update(ctx) { for id in 1..=ctx.globals.most ?? 9 {
                if id % 3 != 0 { id.x += 0.01 * (id % 50); id.yaw += 2.0; } } }";
            let code = code.replace("ctx.globals.most ?? 9", &count.to_string());
            let scripts = [script(1, "One", &code)];
            let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
            game.set_smooth(true);
            steps(&mut game, 3);
            game.frame(0.3, DT).unwrap();
            (1..=count)
                .map(|id| game.node_world(id).unwrap())
                .collect::<Vec<_>>()
        };
        let (few, many) = (run(30), run(3000));
        assert_eq!(few[..], many[..30]);
        // Those that go alike are alike wherever they are among the rest.
        for at in 0..2700 {
            assert_eq!(many[at], many[at + 300], "{at}");
        }
    }
}
