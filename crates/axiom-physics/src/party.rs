//! Bodies that joints hold together, apart from all others. What is done to
//! the joints alone is done to each such party by itself, on a copy of its
//! bodies, several of them at once: it is the same on any number of threads.
use crate::chains::{self, Chain};
use crate::joint3d::{Compiled, MOVED};
use crate::solver::{integrate, root};
use crate::Body3d;
use rayon::prelude::*;

/// Times the joints are gone over between two looks at the contacts.
const JOINT_PASSES: usize = 3;
/// Fewer joints than this are not worth other threads.
const ALONE: usize = 48;

struct Party {
    /// The dense indices of its bodies; joints and groups count from the
    /// first of these.
    members: Vec<usize>,
    /// Which joints of the step these are.
    places: Vec<usize>,
    joints: Vec<Compiled>,
    /// Those that hang together rigidly ([`chains::groups`]).
    groups: Vec<Vec<usize>>,
    bodies: Vec<Body3d>,
    /// Bodies that moved, and those contacts moved.
    before: Vec<bool>,
    struck: Vec<bool>,
    /// Bodies whose joints are not right yet.
    left: Vec<usize>,
    busy: bool,
    /// None of its bodies touches anything.
    free: bool,
    arrived: Vec<(usize, Body3d, Body3d)>,
}

/// All of them in a step.
pub(crate) struct Parties {
    all: Vec<Party>,
    joints: usize,
}

impl Parties {
    /// Of the joints that do not sleep.
    pub(crate) fn new(joints: &[Compiled], groups: &[Vec<usize>], bodies: &[Body3d]) -> Self {
        let mut all: Vec<Party> = Vec::new();
        if joints.is_empty() {
            return Self { all, joints: 0 };
        }
        let moves = |at: usize| bodies[at].inverse_mass > 0.0;
        let mut above: Vec<u32> = (0..bodies.len() as u32).collect();
        let awake = || joints.iter().enumerate().filter(|(_, joint)| !joint.asleep);
        for (_, joint) in awake() {
            if let (a, Some(b)) = joint.ends() {
                if moves(a) && moves(b) {
                    let (a, b) = (root(&mut above, a as u32), root(&mut above, b as u32));
                    above[a.max(b) as usize] = a.min(b);
                }
            }
        }
        let mut names = vec![usize::MAX; bodies.len()];
        // Of each joint: its party, and its place there.
        let mut homes = vec![(usize::MAX, 0); joints.len()];
        for (at, joint) in awake() {
            let (a, b) = joint.ends();
            let lead = if moves(a) { a } else { b.unwrap_or(a) };
            let name = &mut names[root(&mut above, lead as u32) as usize];
            if *name == usize::MAX {
                *name = all.len();
                all.push(Party {
                    members: Vec::new(),
                    places: Vec::new(),
                    joints: Vec::new(),
                    groups: Vec::new(),
                    bodies: Vec::new(),
                    before: Vec::new(),
                    struck: Vec::new(),
                    left: Vec::new(),
                    busy: false,
                    free: false,
                    arrived: Vec::new(),
                });
            }
            let party = &mut all[*name];
            homes[at] = (*name, party.places.len());
            party.places.push(at);
            party.members.extend([Some(a), b].into_iter().flatten());
        }
        for party in &mut all {
            party.members.sort_unstable();
            party.members.dedup();
            let own = |body: usize| party.members.binary_search(&body).unwrap_or(0);
            let joints = party.places.iter().map(|at| joints[*at].moved(own));
            party.joints = joints.collect();
        }
        for group in groups {
            let own = group.iter().map(|at| homes[*at].1).collect();
            all[homes[group[0]].0].groups.push(own);
        }
        let joints = homes.iter().filter(|home| home.0 != usize::MAX).count();
        Self { all, joints }
    }

    /// Do something to the parties, each by itself.
    fn each(&mut self, go: impl Fn(&mut Party) + Sync + Send) {
        if self.joints < ALONE || self.all.len() < 2 {
            self.all.iter_mut().for_each(go);
        } else {
            self.all.par_iter_mut().for_each(go);
        }
    }

    /// Hold the joints of bodies that touch nothing, for where the bodies are
    /// after `ahead` seconds. Returns the bodies that did not go straight:
    /// with the speed they have for now, and as they are at the end.
    pub(crate) fn hold_free(
        &mut self,
        bodies: &mut [Body3d],
        touched: &[(usize, usize)],
        (ahead, dt): (f32, f32),
    ) -> Vec<(usize, Body3d, Body3d)> {
        let mut arrived = Vec::new();
        if self.all.is_empty() {
            return arrived;
        }
        let mut reached = vec![false; bodies.len()];
        for &(a, b) in touched {
            (reached[a], reached[b]) = (true, true);
        }
        let now = &*bodies;
        self.each(|party| {
            // The world and fixed bodies join nothing together.
            let touches = |at: &usize| reached[*at] && now[*at].inverse_mass > 0.0;
            party.free = !party.groups.is_empty() && !party.members.iter().any(touches);
            if !party.free {
                return;
            }
            party.look(now);
            for group in &party.groups {
                let mut chain = Chain::new(group, &party.joints, &party.bodies);
                if ahead > 0.0 {
                    let gone = chain.go(&mut party.joints, &mut party.bodies, ahead, integrate);
                    party.arrived.extend(gone);
                    continue;
                }
                chain.solve(&mut party.bodies, ahead);
                chain.tell(&mut party.joints, dt);
            }
        });
        for party in self.all.iter_mut().filter(|party| party.free) {
            party.give(bodies);
            let members = &party.members;
            let gone = party.arrived.drain(..);
            arrived.extend(gone.map(|(at, now, end)| (members[at], now, end)));
        }
        arrived
    }

    /// Put right where the joints hold the bodies, of parties that moved
    /// (`before`). Those that are not right yet go into `left`.
    pub(crate) fn correct(
        &mut self,
        bodies: &mut [Body3d],
        (before, struck): (&mut [bool], &[bool]),
        left: &mut Vec<usize>,
        dt: f32,
    ) {
        if self.all.is_empty() {
            return;
        }
        let (now, moved) = (&*bodies, &*before);
        self.each(|party| {
            party.busy = party.members.iter().any(|at| moved[*at]);
            if party.busy {
                party.look(now);
                party.before.clear();
                party.struck.clear();
                party
                    .before
                    .extend(party.members.iter().map(|at| moved[*at]));
                party
                    .struck
                    .extend(party.members.iter().map(|at| struck[*at]));
                party.correct(dt);
            }
        });
        for party in self.all.iter_mut().filter(|party| party.busy) {
            party.give(bodies);
            for (at, moved) in party.members.iter().zip(&party.before) {
                before[*at] |= moved;
            }
            left.extend(party.left.drain(..).map(|at| party.members[at]));
        }
    }

    /// Tell the joints of the step what they had to bear.
    pub(crate) fn tell(&self, joints: &mut [Compiled]) {
        for party in &self.all {
            for (at, own) in party.places.iter().zip(&party.joints) {
                joints[*at].learn(own);
            }
        }
    }
}

impl Party {
    fn look(&mut self, bodies: &[Body3d]) {
        self.bodies.clear();
        self.bodies
            .extend(self.members.iter().map(|at| bodies[*at]));
    }

    fn give(&self, bodies: &mut [Body3d]) {
        for (at, body) in self.members.iter().zip(&self.bodies) {
            // Others may hang on a fixed one as well.
            if body.inverse_mass > 0.0 {
                bodies[*at] = *body;
            }
        }
    }

    fn correct(&mut self, dt: f32) {
        let Self {
            joints,
            groups,
            bodies,
            before,
            struck,
            left,
            ..
        } = self;
        // What a joint holds rigidly is put right for the whole chain: one
        // joint after another they would never get there.
        for group in groups.iter() {
            let moved = |at: &usize| {
                let (a, b) = joints[*at].ends();
                before[a] || b.is_some_and(|b| before[b])
            };
            let mut off = group.iter().map(|at| joints[*at].off(bodies));
            if group.iter().any(moved) && off.any(|off| off > MOVED) {
                let mut chain = Chain::new(group, joints, bodies);
                for at in chain.straighten(bodies, dt, integrate) {
                    before[at] = true;
                }
            }
        }
        // What contacts moved is only moved back: how deep a fast body got
        // would become its speed.
        for pass in 0..JOINT_PASSES {
            let mut busy = false;
            for joint in joints.iter_mut() {
                let (a, b) = joint.ends();
                let other = b.unwrap_or(a);
                let pace = if struck[a] || struck[other] {
                    f32::INFINITY
                } else {
                    dt
                };
                if (before[a] || before[other]) && joint.solve(bodies, pace) {
                    (before[a], before[other]) = (true, true);
                    busy = true;
                    if pass + 1 == JOINT_PASSES {
                        left.extend([a, other]);
                    }
                }
            }
            if !busy {
                break;
            }
        }
    }
}

/// The chains of some groups, with the bodies as they are now.
pub(crate) fn chains(groups: &[&Vec<usize>], joints: &[Compiled], bodies: &[Body3d]) -> Vec<Chain> {
    let new = |group: &&Vec<usize>| chains::Chain::new(group, joints, bodies);
    if groups.iter().map(|group| group.len()).sum::<usize>() < ALONE {
        groups.iter().map(new).collect()
    } else {
        groups.par_iter().map(new).collect()
    }
}
