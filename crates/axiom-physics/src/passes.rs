//! The passes over the contacts and joints of a step: each corrects every push
//! once, until the speeds agree.
//!
//! What does not touch each other is a heap of its own and is solved by
//! itself, heaps beside each other on several threads. A large heap is cut
//! into strips: those are gone over beside each other, then what lies between
//! them. Where it is cut follows from the bodies alone, so that the result is
//! the same on any number of threads, one among them.
use crate::chains::Chain;
use crate::joint3d::Hold;
use crate::memory::Held;
use crate::{Body3d, MAX_ANGULAR_SPEED, MAX_SPEED};
use glam::{Mat3, Vec2, Vec3};
use rayon::prelude::*;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

#[derive(Clone, Copy, Default)]
pub(crate) struct Push {
    pub ra: Vec3,
    pub rb: Vec3,
    /// How deep the bodies are in each other there.
    pub deep: f32,
    /// Speed along the normal wanted at the point, at least.
    pub target: f32,
    pub effective: f32,
    /// How a push of 1 along the normal turns the bodies.
    pub turn_a: Vec3,
    pub turn_b: Vec3,
    pub normal: f32,
    /// The same along each of the two ways across the normal.
    pub across: [Across; 2],
}

impl Push {
    /// Along the normal and both ways across.
    fn all(&self) -> Vec3 {
        Vec3::new(self.normal, self.across[0].push, self.across[1].push)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Across {
    pub effective: f32,
    pub turn_a: Vec3,
    pub turn_b: Vec3,
    pub push: f32,
}

/// The speeds of a body while its contacts are solved.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Motion {
    pub velocity: Vec3,
    pub turning: Vec3,
}

impl Motion {
    pub(crate) fn of(body: &Body3d) -> Self {
        let turning = body.angular.map(|angular| angular.velocity);
        Self {
            velocity: Vec3::from_array(body.velocity),
            turning: Vec3::from_array(turning.unwrap_or_default()),
        }
    }

    /// Within what a body may have.
    pub(crate) fn limited(self) -> Self {
        let (speed, turning) = (Vec3::splat(MAX_SPEED), Vec3::splat(MAX_ANGULAR_SPEED));
        Self {
            velocity: self.velocity.clamp(-speed, speed),
            turning: self.turning.clamp(-turning, turning),
        }
    }

    pub(crate) fn give(self, body: &mut Body3d) {
        let own = self.limited();
        body.velocity = own.velocity.to_array();
        if let Some(angular) = &mut body.angular {
            angular.velocity = own.turning.to_array();
        }
    }

    pub(crate) fn at(&self, offset: Vec3) -> Vec3 {
        self.velocity + self.turning.cross(offset)
    }
}

/// How a body answers to pushes: its speed, axis by axis, and its turning.
#[derive(Clone, Copy, Default)]
pub(crate) struct Answers {
    pub weight: Vec3,
    pub turning: Mat3,
}

/// Where the speeds of a body are found: among those of its part, or, with
/// this bit, among those nothing in the passes changes.
pub(crate) const FIXED: u32 = 1 << 31;

/// Where the speeds of the bodies of a part of the work are.
pub(crate) trait Speeds {
    fn get(&self, slot: u32) -> Motion;
    fn put(&mut self, slot: u32, motion: Motion);
    fn answers(&self, slot: u32) -> Answers;
}

pub(crate) struct Bodies<'a> {
    pub own: &'a mut [Motion],
    pub answers: &'a [Answers],
    /// The first one's number.
    pub first: u32,
    pub fixed: &'a [Motion],
}

impl Speeds for Bodies<'_> {
    #[inline(always)]
    fn get(&self, slot: u32) -> Motion {
        if slot & FIXED == 0 {
            self.own[(slot - self.first) as usize]
        } else {
            self.fixed[(slot & !FIXED) as usize]
        }
    }

    #[inline(always)]
    fn put(&mut self, slot: u32, motion: Motion) {
        if slot & FIXED == 0 {
            self.own[(slot - self.first) as usize] = motion;
        }
    }

    fn answers(&self, slot: u32) -> Answers {
        if slot & FIXED == 0 {
            self.answers[(slot - self.first) as usize]
        } else {
            Answers::default()
        }
    }
}

/// Those of some strips beside each other.
struct Strips<'a> {
    own: Vec<&'a mut [Motion]>,
    /// The first body of each.
    starts: Vec<u32>,
    answers: &'a [Answers],
    fixed: &'a [Motion],
}

impl Strips<'_> {
    #[inline(always)]
    fn place(&self, slot: u32) -> (usize, usize) {
        let mut strip = self.starts.len() - 1;
        while strip > 0 && self.starts[strip] > slot {
            strip -= 1;
        }
        (strip, (slot - self.starts[strip]) as usize)
    }
}

impl Speeds for Strips<'_> {
    #[inline(always)]
    fn get(&self, slot: u32) -> Motion {
        if slot & FIXED == 0 {
            let (strip, at) = self.place(slot);
            self.own[strip][at]
        } else {
            self.fixed[(slot & !FIXED) as usize]
        }
    }

    #[inline(always)]
    fn put(&mut self, slot: u32, motion: Motion) {
        if slot & FIXED == 0 {
            let (strip, at) = self.place(slot);
            self.own[strip][at] = motion;
        }
    }

    fn answers(&self, slot: u32) -> Answers {
        if slot & FIXED == 0 {
            self.answers[slot as usize]
        } else {
            Answers::default()
        }
    }
}

/// What the passes need of two touching bodies.
#[derive(Clone, Copy, Default)]
pub(crate) struct Contact {
    pub a: u32,
    pub b: u32,
    /// Its points among those of all contacts.
    pub from: u32,
    pub count: u32,
    pub normal: Vec3,
    /// Two ways across the normal.
    pub ways: [Vec3; 2],
    pub wa: f32,
    pub wb: f32,
    pub friction: f32,
}

impl Contact {
    pub(crate) fn points(&self) -> Range<usize> {
        self.from as usize..(self.from + self.count) as usize
    }

    /// Change the speeds by a push of `change` along `way`.
    #[inline(always)]
    fn give(&self, way: Vec3, change: f32, turns: (Vec3, Vec3), a: &mut Motion, b: &mut Motion) {
        a.velocity -= way * (change * self.wa);
        a.turning -= turns.0 * change;
        b.velocity += way * (change * self.wb);
        b.turning += turns.1 * change;
    }

    /// Begin with the pushes of the last step at the same places.
    fn recall(&self, points: &mut [Push], known: &[Held]) {
        let mut taken = 0u64;
        for push in points {
            let mut best = (0.04f32.powi(2), None);
            for (at, held) in known.iter().enumerate().take(64) {
                let away = held.place.distance_squared(push.ra);
                if taken & (1 << at) == 0 && away < best.0 && held.normal.dot(self.normal) > 0.95 {
                    best = (away, Some(at));
                }
            }
            let Some(at) = best.1 else {
                continue;
            };
            taken |= 1 << at;
            let held = &known[at];
            let most = held.push * self.friction;
            let tangent = held.tangent.clamp_length_max(most);
            push.normal = held.push;
            push.across[0].push = tangent.dot(self.ways[0]);
            push.across[1].push = tangent.dot(self.ways[1]);
        }
    }

    /// Give the bodies what the points begin with.
    fn begin(&self, points: &[Push], a: &mut Motion, b: &mut Motion) {
        for push in points.iter().filter(|push| push.normal != 0.0) {
            self.give(self.normal, push.normal, (push.turn_a, push.turn_b), a, b);
            for (way, across) in self.ways.iter().zip(&push.across) {
                self.give(*way, across.push, (across.turn_a, across.turn_b), a, b);
            }
        }
    }

    /// Correct the push at every point once; returns the largest change.
    fn pass(&self, points: &mut [Push], a: &mut Motion, b: &mut Motion) -> f32 {
        let mut changed = 0.0f32;
        for push in points {
            let speed = (b.at(push.rb) - a.at(push.ra)).dot(self.normal);
            let change = (push.target - speed) / push.effective;
            let total = (push.normal + change).max(0.0);
            let change = total - push.normal;
            if change != 0.0 {
                push.normal = total;
                changed = changed.max(change.abs());
                self.give(self.normal, change, (push.turn_a, push.turn_b), a, b);
            }
            // Friction, within what the point carries now.
            let [one, other] = &mut push.across;
            if push.normal == 0.0 && one.push == 0.0 && other.push == 0.0 {
                continue;
            }
            let slip = b.at(push.rb) - a.at(push.ra);
            // One give for both ways, or a sliding body would be held aslant.
            let slip = Vec2::new(slip.dot(self.ways[0]), slip.dot(self.ways[1]));
            let wanted = (Vec2::new(one.push, other.push)
                - slip / one.effective.max(other.effective))
            .clamp_length_max(push.normal * self.friction);
            let more = [wanted.x - one.push, wanted.y - other.push];
            (one.push, other.push) = (wanted.x, wanted.y);
            changed = changed.max(more[0].abs()).max(more[1].abs());
            self.give(self.ways[0], more[0], (one.turn_a, one.turn_b), a, b);
            self.give(self.ways[1], more[1], (other.turn_a, other.turn_b), a, b);
        }
        changed
    }
}

/// How a heap is solved.
#[derive(Clone, Copy, Default)]
pub(crate) struct Rule {
    /// How many passes it may take.
    pub most: usize,
    /// Few contacts and no joints: the passes may leap ahead.
    pub small: bool,
    /// Below this change it is done.
    pub least: f32,
}

/// More contacts than this (joints count as some) are a large heap.
const LARGE: usize = 400;
/// About how many of them a strip has, and how many strips there are at most.
const STRIP: usize = 250;
const MOST_STRIPS: usize = 24;
/// Less work than this (contacts times passes) is not worth other threads.
const WORTH: usize = 1500;

/// Contacts, joints and chains that are gone over one after another, and the
/// bodies they are of.
#[derive(Clone, Default)]
struct Group {
    bodies: Range<usize>,
    contacts: Range<usize>,
    points: Range<usize>,
    holds: Range<usize>,
    chains: Range<usize>,
}

/// A heap: whole in one group, or the strips, then what lies between each and
/// the next (from even ones, then from odd ones), then what is wider.
struct Work {
    rule: Rule,
    strips: Vec<Group>,
    between: [Vec<Group>; 2],
    wide: Option<Group>,
    size: usize,
}

thread_local! {
    /// Memory of former steps: to ask for it anew each time costs as much as
    /// to fill it.
    static SPARE: RefCell<Vec<Vec<Push>>> = const { RefCell::new(Vec::new()) };
}

/// A list with anything in it.
pub(crate) fn spare() -> Vec<Push> {
    SPARE.with(|spare| spare.borrow_mut().pop().unwrap_or_default())
}

fn keep(pushes: Vec<Push>) {
    SPARE.with(|spare| {
        let mut spare = spare.borrow_mut();
        if spare.len() < 2 {
            spare.push(pushes);
        }
    });
}

/// What is solved in a step, by heaps.
pub(crate) struct Plan {
    pub contacts: Vec<Contact>,
    pub pushes: Vec<Push>,
    /// Which contact each of them was.
    pub order: Vec<u32>,
    pub motions: Vec<Motion>,
    pub answers: Vec<Answers>,
    pub fixed: Vec<Motion>,
    /// The place of each body among the motions.
    pub slots: Vec<u32>,
    works: Vec<Work>,
}

/// The mutable slices a group works on.
struct Task<'a> {
    bodies: Bodies<'a>,
    contacts: &'a [Contact],
    pushes: &'a mut [Push],
    first_push: usize,
    holds: &'a mut [Hold],
    chains: &'a mut [Chain],
}

/// A piece of a slice whose beginning was given away already.
fn take<'a, T>(rest: &mut &'a mut [T], from: &mut usize, wanted: &Range<usize>) -> &'a mut [T] {
    let slice = std::mem::take(rest);
    let (_, slice) = slice.split_at_mut(wanted.start - *from);
    let (own, left) = slice.split_at_mut(wanted.len());
    (*rest, *from) = (left, wanted.end);
    own
}

/// The slices of groups that share nothing, in their order.
fn tasks<'a>(
    groups: impl Iterator<Item = &'a Group>,
    (contacts, answers, fixed): (&'a [Contact], &'a [Answers], &'a [Motion]),
    (pushes, motions): (&'a mut [Push], &'a mut [Motion]),
    joints: Option<(&'a mut [Hold], &'a mut [Chain])>,
) -> Vec<Task<'a>> {
    let with = joints.is_some();
    let (holds, chains) = joints.unwrap_or_default();
    let only = |own: &Range<usize>| if with { own.clone() } else { 0..0 };
    let (mut pushes, mut motions, mut holds, mut chains) = (pushes, motions, holds, chains);
    let mut from = [0; 4];
    let [push_at, body_at, hold_at, chain_at] = &mut from;
    groups
        .map(|group| Task {
            bodies: Bodies {
                own: take(&mut motions, body_at, &group.bodies),
                answers: &answers[group.bodies.clone()],
                first: group.bodies.start as u32,
                fixed,
            },
            contacts: &contacts[group.contacts.clone()],
            pushes: take(&mut pushes, push_at, &group.points),
            first_push: group.points.start,
            holds: take(&mut holds, hold_at, &only(&group.holds)),
            chains: take(&mut chains, chain_at, &only(&group.chains)),
        })
        .collect()
}

impl Task<'_> {
    /// Once over the contacts, up or down; the largest change.
    fn contacts(&mut self, up: bool) -> f32 {
        over(
            self.contacts,
            self.pushes,
            self.first_push,
            &mut self.bodies,
            up,
        )
    }

    /// Once over the joints.
    fn joints(&mut self) -> f32 {
        let mut changed = 0.0f32;
        for hold in self.holds.iter_mut() {
            changed = changed.max(hold.pass(&mut self.bodies));
        }
        for chain in self.chains.iter_mut() {
            changed = changed.max(chain.pass_speeds(&mut self.bodies));
        }
        changed
    }

    /// A whole heap.
    fn solve(&mut self, rule: Rule) {
        let mut leaps = rule.small.then(|| Leaps::new(self.pushes.len()));
        for pass in 0..rule.most.max(1) {
            if let Some(leaps) = &mut leaps {
                let last = leaps.last.iter_mut().zip(self.pushes.iter());
                last.for_each(|(last, push)| *last = push.all());
            }
            let changed = self.contacts(pass % 2 == 0).max(self.joints());
            if changed < rule.least || pass + 1 >= rule.most {
                break;
            }
            if let Some(leaps) = &mut leaps {
                leaps.leap(self);
            }
        }
    }
}

/// Makes the passes agree sooner: after each, the pushes go on a little the
/// way they went (nonsmooth nonlinear conjugate gradients). High stacks need
/// a small part of the passes then. Not worth it for large heaps.
struct Leaps {
    /// What the last pass changed at every point, and the way they go on.
    last: Vec<Vec3>,
    way: Vec<Vec3>,
    /// The sum of the squares of the changes before.
    before: f32,
}

impl Leaps {
    fn new(points: usize) -> Self {
        Self {
            last: vec![Vec3::ZERO; points],
            way: vec![Vec3::ZERO; points],
            before: 0.0,
        }
    }

    fn leap(&mut self, task: &mut Task) {
        let mut now = 0.0f32;
        for (last, push) in self.last.iter_mut().zip(task.pushes.iter()) {
            *last = push.all() - *last;
            now += last.length_squared();
        }
        let share = now / self.before;
        let share = if share < 1.0 { share } else { 0.0 };
        for contact in task.contacts {
            let (mut a, mut b) = (task.bodies.get(contact.a), task.bodies.get(contact.b));
            for point in contact.points() {
                let point = point - task.first_push;
                let way = &mut self.way[point];
                if share > 0.0 {
                    let more = *way * share;
                    let push = &mut task.pushes[point];
                    push.normal += more.x;
                    push.across[0].push += more.y;
                    push.across[1].push += more.z;
                    let turns = (push.turn_a, push.turn_b);
                    contact.give(contact.normal, more.x, turns, &mut a, &mut b);
                    for (along, (across, more)) in contact
                        .ways
                        .iter()
                        .zip(push.across.iter().zip([more.y, more.z]))
                    {
                        let turns = (across.turn_a, across.turn_b);
                        contact.give(*along, more, turns, &mut a, &mut b);
                    }
                }
                *way = *way * share + self.last[point];
            }
            task.bodies.put(contact.a, a);
            task.bodies.put(contact.b, b);
        }
        self.before = now;
    }
}

/// A contact between two bodies (`a` and `b` are their dense indices), and its
/// points, by number.
type Contacts<'a> = &'a (dyn Fn(usize) -> (&'a Contact, &'a [Push]) + Sync);

/// What the plan is made for.
pub(crate) struct Given<'a> {
    pub bodies: &'a [Body3d],
    pub contact: Contacts<'a>,
    /// The pushes of the last step it begins with.
    pub known: &'a (dyn Fn(usize) -> &'a [Held] + Sync),
    /// The order contacts are gone over in, and the heap of each.
    pub high: Vec<u32>,
    pub heaps: &'a [u32],
    pub rules: Vec<Rule>,
    /// Bodies that joints hold together: the first one of each such group of
    /// every body, and the heap of that; nothing without joints.
    pub tied: &'a [u32],
    pub heap_of: &'a [u32],
}

impl Plan {
    /// Cut the work up. Joints and chains are brought into its order.
    pub(crate) fn new(given: Given, holds: &mut [Hold], chains: &mut [Chain]) -> Self {
        let Given {
            bodies,
            contact,
            known,
            high,
            heaps,
            rules,
            tied,
            heap_of,
        } = given;
        let moves = |at: usize| bodies[at].inverse_mass > 0.0;
        let pairs: Vec<(usize, usize)> = (0..heaps.len())
            .map(|at| (contact(at).0.a as usize, contact(at).0.b as usize))
            .collect();
        // Which heap each body that takes part is in.
        const NOBODY: u32 = u32::MAX;
        let mut of = vec![NOBODY; bodies.len()];
        for ((a, b), heap) in pairs.iter().zip(heaps) {
            for at in [*a, *b].into_iter().filter(|at| moves(*at)) {
                of[at] = *heap;
            }
        }
        let ends = holds.iter().flat_map(Hold::bodies);
        let ends: Vec<usize> = ends.chain(chains.iter().flat_map(Chain::bodies)).collect();
        for &at in ends.iter().filter(|at| moves(**at)) {
            of[at] = heap_of[at];
        }
        let mut size = vec![0usize; rules.len()];
        heaps.iter().for_each(|heap| size[*heap as usize] += 1);
        for hold in holds.iter() {
            size[heap_of[hold.moving] as usize] += 2;
        }
        for chain in chains.iter() {
            size[heap_of[chain.body] as usize] += 4 * chain.size();
        }
        // The strip of each body, of large heaps.
        let strips: Vec<usize> = size
            .iter()
            .map(|size| match *size > LARGE {
                true => (*size / STRIP).clamp(2, MOST_STRIPS),
                false => 1,
            })
            .collect();
        let mut strip = vec![0u32; bodies.len()];
        if strips.iter().any(|count| *count > 1) {
            cut((bodies, tied), &of, &strips, &mut strip);
        }
        // Bodies by heap and strip.
        let mut order: Vec<u32> = (0..bodies.len() as u32)
            .filter(|at| of[*at as usize] != NOBODY)
            .collect();
        order.sort_by_key(|at| (of[*at as usize], strip[*at as usize]));
        let mut slots = vec![NOBODY; bodies.len()];
        for (slot, at) in order.iter().enumerate() {
            slots[*at as usize] = slot as u32;
        }
        let mut motions: Vec<Motion> = Vec::with_capacity(order.len());
        motions.extend(order.iter().map(|at| Motion::of(&bodies[*at as usize])));
        // The first is the world.
        let mut fixed = vec![Motion::default()];
        let mut slot_of = |at: usize| {
            if slots[at] == NOBODY {
                slots[at] = FIXED | fixed.len() as u32;
                fixed.push(Motion::of(&bodies[at]));
            }
            slots[at]
        };
        for (a, b) in &pairs {
            slot_of(*a);
            slot_of(*b);
        }
        ends.iter().for_each(|at| _ = slot_of(*at));
        let mut answers = vec![Answers::default(); motions.len()];
        for &at in &ends {
            let slot = slots[at];
            if slot & FIXED == 0 {
                answers[slot as usize] = bodies[at].answers();
            }
        }
        // Contacts by heap, then by where they are: in a strip, or between.
        let place = |a: usize, b: usize| {
            let (a, b) = match (moves(a), moves(b)) {
                (true, true) => (strip[a].min(strip[b]), strip[a].max(strip[b])),
                (true, false) => (strip[a], strip[a]),
                _ => (strip[b], strip[b]),
            };
            match b - a {
                0 => (0, a),
                1 => (1 + a % 2, a),
                _ => (3, 0),
            }
        };
        let keys: Vec<(u32, (u32, u32))> = pairs
            .iter()
            .zip(heaps)
            .map(|((a, b), heap)| (*heap, place(*a, *b)))
            .collect();
        let mut by = high;
        by.sort_by_key(|at| keys[*at as usize]);
        let mut sorted = Vec::with_capacity(pairs.len());
        let mut count = 0;
        for at in &by {
            let ((a, b), (contact, _)) = (&pairs[*at as usize], contact(*at as usize));
            let from = count;
            count += contact.count;
            sorted.push(Contact {
                a: slots[*a],
                b: slots[*b],
                from,
                ..*contact
            });
        }
        // The points in the same order: the passes go over them many times.
        // What is in them from before is written over.
        let mut points = spare();
        points.resize(count as usize, Push::default());
        let mut rest = &mut points[..];
        let least = if by.len() > 256 { 128 } else { by.len().max(1) };
        let mut parts = Vec::with_capacity(by.len() / least + 1);
        for (by, sorted) in by.chunks(least).zip(sorted.chunks(least)) {
            let size = sorted.iter().map(|own| own.count as usize).sum();
            let (own, left) = std::mem::take(&mut rest).split_at_mut(size);
            rest = left;
            parts.push((by, own));
        }
        parts.into_par_iter().for_each(|(by, mut own)| {
            for at in by {
                let (contact, from) = contact(*at as usize);
                let (to, left) = own.split_at_mut(from.len());
                to.copy_from_slice(from);
                contact.recall(to, known(*at as usize));
                own = left;
            }
        });
        let home = |at: usize| (heap_of[at], strip[at]);
        holds.sort_by_key(|hold| home(hold.moving));
        chains.sort_by_key(|chain| home(chain.body));
        holds.iter_mut().for_each(|hold| hold.place(&slots));
        chains.iter_mut().for_each(|chain| chain.place(&slots));
        // Put the groups together: everything is in the order of the heaps.
        let mut bodies_at = 0;
        let mut works = Vec::with_capacity(rules.len());
        let (mut at, mut hold_at, mut chain_at) = (0, 0, 0);
        for (heap, rule) in rules.into_iter().enumerate() {
            let heap_id = heap as u32;
            let mut take_contacts = |place: (u32, u32)| {
                let from = at;
                while at < by.len() && keys[by[at] as usize] == (heap_id, place) {
                    at += 1;
                }
                let first =
                    |at: usize| sorted.get(at).map_or(points.len(), |own| own.from as usize);
                (from..at, first(from)..first(at))
            };
            let mut of_strips: Vec<Group> = Vec::with_capacity(strips[heap]);
            for own in 0..strips[heap] as u32 {
                let (contacts, points) = take_contacts((0, own));
                let from = (bodies_at, hold_at, chain_at);
                while order
                    .get(bodies_at)
                    .is_some_and(|at| (of[*at as usize], strip[*at as usize]) == (heap_id, own))
                {
                    bodies_at += 1;
                }
                while holds
                    .get(hold_at)
                    .is_some_and(|hold| home(hold.moving) == (heap_id, own))
                {
                    hold_at += 1;
                }
                while chains
                    .get(chain_at)
                    .is_some_and(|own_| home(own_.body) == (heap_id, own))
                {
                    chain_at += 1;
                }
                of_strips.push(Group {
                    bodies: from.0..bodies_at,
                    contacts,
                    points,
                    holds: from.1..hold_at,
                    chains: from.2..chain_at,
                });
            }
            let mut between = [Vec::new(), Vec::new()];
            for odd in 0..2u32 {
                for own in (odd..(strips[heap] as u32).saturating_sub(1)).step_by(2) {
                    let (contacts, points) = take_contacts((1 + odd, own));
                    if contacts.is_empty() {
                        continue;
                    }
                    let (left, right) = (&of_strips[own as usize], &of_strips[own as usize + 1]);
                    between[odd as usize].push(Group {
                        bodies: left.bodies.start..right.bodies.end,
                        contacts,
                        points,
                        ..Default::default()
                    });
                }
            }
            let (contacts, points) = take_contacts((3, 0));
            let wide = (!contacts.is_empty()).then(|| Group {
                bodies: of_strips[0].bodies.start..of_strips[strips[heap] - 1].bodies.end,
                contacts,
                points,
                ..Default::default()
            });
            works.push(Work {
                rule,
                strips: of_strips,
                between,
                wide,
                size: size[heap],
            });
        }
        Self {
            contacts: sorted,
            pushes: points,
            order: by,
            motions,
            answers,
            fixed,
            slots,
            works,
        }
    }

    /// Begin with the pushes of the last step, of contacts that recalled them.
    pub(crate) fn begin(
        &mut self,
        recalled: impl Fn(usize) -> bool,
        (holds, limits): (&mut [Hold], &[crate::joint3d::Pushed]),
    ) {
        let mut bodies = Bodies {
            own: &mut self.motions,
            answers: &self.answers,
            first: 0,
            fixed: &self.fixed,
        };
        for (contact, at) in self.contacts.iter().zip(&self.order) {
            if recalled(*at as usize) {
                let (mut a, mut b) = (bodies.get(contact.a), bodies.get(contact.b));
                contact.begin(&self.pushes[contact.points()], &mut a, &mut b);
                bodies.put(contact.a, a);
                bodies.put(contact.b, b);
            }
        }
        if !limits.is_empty() {
            for hold in holds {
                hold.recall(&mut bodies, limits);
            }
        }
    }

    /// It is not needed any more.
    pub(crate) fn spare(self) {
        keep(self.pushes);
    }

    pub(crate) fn motion(&self, body: usize) -> Option<Motion> {
        let slot = self.slots[body];
        (slot & FIXED == 0).then(|| self.motions[slot as usize])
    }

    /// Solve every heap.
    pub(crate) fn solve(&mut self, holds: &mut [Hold], chains: &mut [Chain]) {
        let Self {
            contacts,
            pushes,
            motions,
            answers,
            fixed,
            works,
            ..
        } = self;
        let shared = (&contacts[..], &answers[..], &fixed[..]);
        let whole = |work: &&Work| work.strips.len() == 1;
        let small: Vec<&Work> = works.iter().filter(whole).collect();
        let work: usize = small.iter().map(|work| work.size * work.rule.most).sum();
        let groups = small.iter().map(|work| &work.strips[0]);
        let mut all: Vec<(Task, &&Work)> =
            tasks(groups, shared, (pushes, motions), Some((holds, chains)))
                .into_iter()
                .zip(&small)
                .collect();
        if work > WORTH && all.len() > 1 {
            let least = (all.len() / 64).max(1);
            all.par_iter_mut()
                .with_min_len(least)
                .for_each(|(task, work)| task.solve(work.rule));
        } else {
            all.iter_mut()
                .for_each(|(task, work)| task.solve(work.rule));
        }
        drop(all);
        for work in works.iter().filter(|work| !whole(work)) {
            work.solve(shared, (pushes, motions), (holds, chains));
        }
    }
}

/// What several threads go over together, group by group: whoever is free
/// takes the next one. Nobody waits for a thread that has not come yet, so
/// that one thread does it all when others are busy.
struct Turns {
    /// Which groups are to be gone over and the next one of them: `turn`,
    /// then the kind (8 bits), then the number (16 bits).
    now: AtomicU64,
    done: AtomicUsize,
    /// The largest change of this pass, as its bits.
    changed: AtomicU32,
}

const KIND: u64 = 16;
const TURN: u64 = 24;
const OVER: u64 = u64::MAX;
/// Past the last group of any kind.
const NOTHING: u64 = 0xffff;

impl Turns {
    /// Go over all groups of a kind, with who else is there.
    fn lead(&self, turn: u64, kind: u64, count: usize, go: &(impl Fn(u64, usize) -> f32 + Sync)) {
        if count == 0 {
            return;
        }
        self.done.store(0, Ordering::Relaxed);
        self.now
            .store(turn << TURN | kind << KIND, Ordering::Release);
        while self.take(self.now.load(Ordering::Acquire), count, go) {}
        let mut waited = 0u32;
        while self.done.load(Ordering::Acquire) < count {
            rest(&mut waited);
        }
    }

    /// Do one; false when there is none left.
    fn take(&self, now: u64, count: usize, go: &(impl Fn(u64, usize) -> f32 + Sync)) -> bool {
        let at = (now & 0xffff) as usize;
        if at >= count {
            return false;
        }
        let (own, other) = (Ordering::AcqRel, Ordering::Relaxed);
        if self.now.compare_exchange(now, now + 1, own, other).is_ok() {
            let changed = go(now >> KIND & 0xff, at);
            // None of them is below zero: their bits are in their order.
            self.changed.fetch_max(changed.to_bits(), Ordering::Relaxed);
            self.done.fetch_add(1, Ordering::Release);
        }
        true
    }

    fn help(&self, count: impl Fn(u64) -> usize, go: &(impl Fn(u64, usize) -> f32 + Sync)) {
        let mut waited = 0u32;
        loop {
            let now = self.now.load(Ordering::Acquire);
            if now == OVER {
                break;
            }
            if self.take(now, count(now >> KIND & 0xff), go) {
                waited = 0;
            } else {
                rest(&mut waited);
            }
        }
    }
}

/// Wait a moment, and let others have the processor when it takes long.
fn rest(waited: &mut u32) {
    *waited += 1;
    if *waited < 2000 {
        std::hint::spin_loop();
    } else {
        std::thread::yield_now();
    }
}

/// What a group changes alone.
struct Own<'a> {
    pushes: &'a mut [Push],
    holds: &'a mut [Hold],
    chains: &'a mut [Chain],
}

impl Work {
    /// The passes over a large heap.
    fn solve(
        &self,
        (contacts, answers, fixed): (&[Contact], &[Answers], &[Motion]),
        (pushes, motions): (&mut [Push], &mut [Motion]),
        (holds, chains): (&mut [Hold], &mut [Chain]),
    ) {
        let joined = self
            .strips
            .iter()
            .any(|own| !(own.holds.is_empty() && own.chains.is_empty()));
        // Every strip has its bodies, every group its points. Nobody ever
        // waits at these locks: groups gone over at once share nothing.
        let kinds: [&[Group]; 4] = [
            &self.strips,
            &self.between[0],
            &self.between[1],
            self.wide.as_slice(),
        ];
        let (mut pushes, mut holds, mut chains) = (pushes, holds, chains);
        let [mut push_at, mut hold_at, mut chain_at] = [0; 3];
        let points: Vec<Vec<Mutex<Own>>> = kinds
            .iter()
            .map(|groups| {
                let own = groups.iter().map(|group| {
                    let held = at_least(&group.holds, hold_at);
                    let chained = at_least(&group.chains, chain_at);
                    Mutex::new(Own {
                        pushes: take(&mut pushes, &mut push_at, &group.points),
                        holds: take(&mut holds, &mut hold_at, &held),
                        chains: take(&mut chains, &mut chain_at, &chained),
                    })
                });
                own.collect()
            })
            .collect();
        let (mut motions, mut body_at) = (motions, 0);
        let speeds: Vec<Mutex<&mut [Motion]>> = self
            .strips
            .iter()
            .map(|strip| Mutex::new(take(&mut motions, &mut body_at, &strip.bodies)))
            .collect();
        let held = |at: usize| speeds[at].lock().unwrap_or_else(PoisonError::into_inner);
        // `kind`: of the groups above and, by another bit, down; or joints.
        let go = |kind: u64, at: usize| -> f32 {
            let (joints, up, kind) = (kind == JOINTS, kind & 4 == 0, (kind & 3) as usize);
            let kind = if joints { 0 } else { kind };
            let group = &kinds[kind][at];
            let mut own = points[kind][at]
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let first = self
                .strips
                .partition_point(|strip| strip.bodies.end <= group.bodies.start);
            let last = self
                .strips
                .partition_point(|strip| strip.bodies.start < group.bodies.end);
            let first = first.min(last.saturating_sub(1));
            let mut all: Vec<_> = (first..last).map(held).collect();
            let mut bodies = Strips {
                own: all.iter_mut().map(|own| &mut ***own).collect(),
                starts: self.strips[first..last]
                    .iter()
                    .map(|own| own.bodies.start as u32)
                    .collect(),
                answers,
                fixed,
            };
            if joints {
                let Own { holds, chains, .. } = &mut *own;
                let holds = holds.iter_mut().map(|hold| hold.pass(&mut bodies));
                let changed = holds.fold(0.0, f32::max);
                let chains = chains
                    .iter_mut()
                    .map(|chain| chain.pass_speeds(&mut bodies));
                return chains.fold(changed, f32::max);
            }
            over(
                &contacts[group.contacts.clone()],
                own.pushes,
                group.points.start,
                &mut bodies,
                up,
            )
        };
        let turns = Turns {
            // Nothing to take before the first turn begins.
            now: AtomicU64::new(NOTHING),
            done: AtomicUsize::new(0),
            changed: AtomicU32::new(0),
        };
        let count = |kind: u64| match kind {
            JOINTS => kinds[0].len(),
            kind => kinds[(kind & 3) as usize].len(),
        };
        let lead = || {
            let mut turn = 1;
            let mut one = |kind: u64| {
                turns.lead(turn, kind, count(kind), &go);
                turn += 1;
            };
            for pass in 0..self.rule.most.max(1) {
                turns.changed.store(0, Ordering::Relaxed);
                match pass % 2 {
                    0 => [0, 1, 2, 3].into_iter().for_each(&mut one),
                    _ => [7, 6, 5, 4].into_iter().for_each(&mut one),
                }
                if joined {
                    one(JOINTS);
                }
                if f32::from_bits(turns.changed.load(Ordering::Relaxed)) < self.rule.least {
                    break;
                }
            }
            turns.now.store(OVER, Ordering::Release);
        };
        let threads = rayon::current_num_threads().min(self.strips.len());
        if threads < 2 {
            lead();
            return;
        }
        rayon::scope(|scope| {
            for _ in 1..threads {
                scope.spawn(|_| turns.help(count, &go));
            }
            lead();
        });
    }
}

/// Number of the turn over the joints.
const JOINTS: u64 = 8;

/// A range that does not begin before `from`: groups without joints have none.
fn at_least(own: &Range<usize>, from: usize) -> Range<usize> {
    if own.is_empty() {
        from..from
    } else {
        own.clone()
    }
}

/// Once over contacts, up or down; the largest change.
fn over(
    contacts: &[Contact],
    pushes: &mut [Push],
    first_push: usize,
    bodies: &mut impl Speeds,
    up: bool,
) -> f32 {
    let mut changed = 0.0f32;
    let mut one = |contact: &Contact| {
        let (mut a, mut b) = (bodies.get(contact.a), bodies.get(contact.b));
        let own = contact.points();
        let own = own.start - first_push..own.end - first_push;
        changed = changed.max(contact.pass(&mut pushes[own], &mut a, &mut b));
        bodies.put(contact.a, a);
        bodies.put(contact.b, b);
    };
    match up {
        true => contacts.iter().for_each(&mut one),
        false => contacts.iter().rev().for_each(&mut one),
    }
    changed
}

/// Give the bodies of large heaps strips of about as many of them, along the
/// way the heap is longest. Bodies that joints hold together stay together.
fn cut((bodies, tied): (&[Body3d], &[u32]), of: &[u32], strips: &[usize], strip: &mut [u32]) {
    let large = |at: usize| strips.get(of[at] as usize).is_some_and(|count| *count > 1);
    let place = |at: usize| Vec3::from_array(bodies[at].position);
    let mut ends = vec![(Vec3::INFINITY, Vec3::NEG_INFINITY); strips.len()];
    for at in (0..bodies.len()).filter(|at| large(*at)) {
        let (low, high) = &mut ends[of[at] as usize];
        (*low, *high) = (low.min(place(at)), high.max(place(at)));
    }
    let along = |heap: u32| {
        let (low, high) = ends[heap as usize];
        let size = high - low;
        // Not up and down: what lies on each other is best gone over in one.
        usize::from(size.z > size.x) * 2
    };
    let first = |at: usize| tied.get(at).map_or(at, |first| *first as usize);
    let mut all: Vec<(u32, f32, u32, u32)> = (0..bodies.len())
        .filter(|at| large(*at))
        .map(|at| {
            let lead = first(at);
            (of[at], place(lead)[along(of[at])], lead as u32, at as u32)
        })
        .collect();
    all.sort_unstable_by(|a, b| {
        let heap = a.0.cmp(&b.0);
        heap.then(a.1.total_cmp(&b.1))
            .then((a.2, a.3).cmp(&(b.2, b.3)))
    });
    for heap in all.chunk_by(|a, b| a.0 == b.0) {
        let count = strips[heap[0].0 as usize];
        let (mut own, mut lead) = (0, heap[0].2);
        for (at, body) in heap.iter().enumerate() {
            // A new strip begins with a new group.
            if body.2 != lead {
                (own, lead) = ((at * count / heap.len()) as u32, body.2);
            }
            strip[body.3 as usize] = own;
        }
    }
}
