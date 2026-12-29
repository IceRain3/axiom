//! Pairs from the index of bodies and sequential contact impulses.
use crate::chains::{self, Chain};
use crate::geometry;
use crate::index::{BodyIndex, Bounds};
use crate::joints::Constraint;
use crate::memory::{self, Held, Memory, AWAKE};
use crate::parts::{self, Links};
use crate::shapes::{self, Shapes};
use crate::{
    ccd, convex, joint3d, Body3d, ColliderShape, ASLEEP, GRAVITY, MAX_ANGULAR_SPEED, MAX_POSITION,
    MAX_SPEED,
};
use axiom_runtime::IdMap;
use glam::{Mat3, Quat, Vec2, Vec3};
use std::collections::HashSet;

const ITERATIONS: usize = 4;
/// Joint passes per iteration: joints converge slower than contacts.
const JOINT_PASSES: usize = 3;
const RESTITUTION_THRESHOLD: f32 = 0.5;

fn clamp_velocity(v: Vec3) -> Vec3 {
    v.clamp(Vec3::splat(-MAX_SPEED), Vec3::splat(MAX_SPEED))
}

fn keep_in_bounds(body: &mut Body3d) {
    for axis in 0..3 {
        if body.position[axis].abs() > MAX_POSITION {
            body.position[axis] = body.position[axis].clamp(-MAX_POSITION, MAX_POSITION);
            body.velocity[axis] = 0.0;
        }
    }
}

#[cfg(test)]
pub(crate) fn step(bodies: &mut [Body3d], dt: f32) {
    step_with_joints(bodies, dt, &[]);
}

#[cfg(test)]
pub(crate) fn step_with_joints(bodies: &mut [Body3d], dt: f32, joints: &[Constraint]) {
    step_alone(bodies, dt, joints, &mut [], &Shapes::default());
}

/// A step of bodies nobody keeps an index of.
#[cfg(test)]
pub(crate) fn step_alone(
    bodies: &mut [Body3d],
    dt: f32,
    distance: &[Constraint],
    joints: &mut [joint3d::Compiled],
    shapes: &Shapes,
) {
    let mut index = BodyIndex::default();
    index.sync(bodies, &Default::default());
    let ids: Vec<u32> = (1..=bodies.len() as u32).collect();
    let ties = Ties {
        distance,
        joints,
        parts: Vec::new(),
    };
    let mut memory = Memory::default();
    step_full((&ids, bodies), dt, ties, shapes, &mut index, &mut memory);
}

/// What holds bodies together.
pub(crate) struct Ties<'a> {
    pub distance: &'a [Constraint],
    pub joints: &'a mut [joint3d::Compiled],
    pub parts: Vec<parts::Compiled>,
}

/// One fixed step: velocities (gravity, drag, joint drives), positions,
/// then iterations of joints and contacts.
pub(crate) fn step_full(
    (ids, bodies): (&[u32], &mut [Body3d]),
    dt: f32,
    ties: Ties,
    shapes: &Shapes,
    index: &mut BodyIndex,
    memory: &mut Memory,
) {
    let Ties {
        distance,
        joints,
        parts,
    } = ties;
    let links = Links::new(parts, bodies.len());
    links.weigh(bodies, shapes);
    let mut heap_of = memory.begin(ids, bodies, shapes);
    // Bodies moved from outside begin the step where they were, so that
    // what lies on them goes with them, and end it where they were put.
    let carried: Vec<(usize, [f32; 3], Turn)> = bodies
        .iter()
        .enumerate()
        .filter(|(_, body)| {
            body.inverse_mass == 0.0
                && (body.velocity != [0.0; 3]
                    || body
                        .angular
                        .is_some_and(|angular| angular.velocity != [0.0; 3]))
        })
        .map(|(index, body)| {
            let turn = body.angular.map(|angular| angular.orientation);
            (index, body.position, turn)
        })
        .collect();
    for &(index, ..) in &carried {
        let body = &mut bodies[index];
        body.position =
            (Vec3::from_array(body.position) - Vec3::from_array(body.velocity) * dt).to_array();
        integrate_rotation(body, -dt);
    }
    let turning = !joints.is_empty() || !links.is_empty();
    let mut jointed = vec![false; if turning { bodies.len() } else { 0 }];
    joint3d::mark_jointed(joints, &mut jointed);
    // Round bodies on joints are solved with all that holds them.
    let hung = jointed.clone();
    let ignored = joint3d::ignored_pairs(joints);
    // Bodies on ropes stay awake.
    let mut tied = vec![false; bodies.len()];
    for joint in distance {
        for at in joint.bodies() {
            tied[at] = true;
        }
    }
    for owner in links.owners() {
        jointed[owner] = true;
    }
    wake_from_outside(
        (ids, bodies),
        (&tied, joints, &links),
        shapes,
        index,
        memory,
        &mut heap_of,
    );
    let (dynamic, mut pairs) = loop {
        let dynamic: Vec<usize> = index
            .movers
            .iter()
            .copied()
            .filter(|at| bodies[*at].inverse_mass > 0.0 && heap_of[*at] == AWAKE)
            .collect();
        let mut pairs = Pairs::new(bodies.len(), &dynamic, &links, &carried, &heap_of);
        pairs.begin(bodies, index);
        if !wake_touched(
            &pairs,
            bodies,
            (&links, &ignored),
            shapes,
            memory,
            &mut heap_of,
        ) {
            break (dynamic, pairs);
        }
        index.kept = Some((pairs.met, pairs.counts));
    };
    for joint in joints.iter_mut() {
        let (a, b) = joint.ends();
        let awake = |at: usize| heap_of[at] == AWAKE;
        joint.asleep = !awake(a) || b.is_some_and(|b| !awake(b));
    }
    let groups = chains::groups(joints, bodies);
    for &at in &dynamic {
        let body = &mut bodies[at];
        let mut velocity =
            Vec3::from_array(body.velocity) + Vec3::Y * GRAVITY * body.gravity_scale * dt;
        if body.damping > 0.0 {
            velocity /= 1.0 + body.damping * dt;
        }
        body.velocity = clamp_velocity(velocity).to_array();
        if body.angular_damping > 0.0 {
            if let Some(angular) = &mut body.angular {
                angular.velocity = (Vec3::from_array(angular.velocity)
                    / (1.0 + body.angular_damping * dt))
                    .to_array();
            }
        }
        body.enforce_locks();
    }
    for joint in joints.iter_mut().filter(|joint| !joint.asleep) {
        joint.drive(bodies, dt);
    }
    let mut scratch = Vec::new();
    // Owners of colliders that touched during the step.
    let mut touched: Vec<(usize, usize)> = Vec::new();
    let known = memory.take_held();
    if joints.is_empty() {
        memory.pushed().clear();
    }
    let (mut held, mut apart) = (Vec::new(), Vec::new());
    if !dynamic.is_empty()
        && (!shapes.is_empty() || !joints.is_empty() || bodies.iter().any(Body3d::oriented_box))
    {
        pairs.sort(bodies, &index.extents, CONTACT_GAP);
        (held, apart) = settle(
            (ids, bodies),
            (&pairs.sorted, &index.extents),
            (&links, shapes),
            (joints, &groups),
            (&ignored, &hung),
            (dt, &mut scratch),
            (&known, &mut touched, memory.pushed()),
        );
        // Bodies that leap or are swept may end up anywhere.
        apart.retain(|apart| {
            let fast = |at: usize| bodies[at].ccd || leaps(&bodies[at], dt);
            !fast(apart.first) && !fast(apart.second)
        });
        for apart in &apart {
            pairs.solved[apart.pair] = true;
        }
    }
    // Joints of bodies that touch nothing: so that they are kept after the
    // bodies have moved.
    let arrived = hold_free((joints, &groups), bodies, &touched, (dt, dt));
    let mut near = Vec::new();
    // How much of their way the bodies go that look ahead: found for all of
    // them before anybody moves.
    let ahead: Vec<(usize, f32)> = dynamic
        .iter()
        .filter(|at| bodies[**at].ccd)
        .map(|at| {
            (
                *at,
                way_free(*at, (bodies, index), (&links, &ignored), shapes, dt),
            )
        })
        .collect();
    for &at in &dynamic {
        let mut body = bodies[at];
        if body.ccd {
            let free = ahead.iter().find(|(own, _)| *own == at);
            let free = free.map_or(1.0, |(_, free)| *free);
            let way = Vec3::from_array(body.velocity) * dt;
            if body.shape == ColliderShape::Sphere {
                sweep_body(&mut body, (bodies, index), &mut near, dt * free);
            } else {
                body.position = (Vec3::from_array(body.position) + way * free).to_array();
            }
            if free < 1.0 {
                // A little into it: the contact takes the speed.
                let inside = way.normalize_or_zero() * (core_radius(&body) * 0.05);
                body.position = (Vec3::from_array(body.position) + inside).to_array();
            }
        } else if leaps(&body, dt) {
            leap(&mut body, (bodies, index), &mut near, dt);
        } else {
            let velocity = Vec3::from_array(body.velocity);
            body.position = (Vec3::from_array(body.position) + velocity * dt).to_array();
        }
        keep_in_bounds(&mut body);
        if body.shape != ColliderShape::Sphere || jointed.get(at).copied().unwrap_or(false) {
            integrate_rotation(&mut body, dt);
        }
        bodies[at] = body;
    }

    for (at, before, end) in arrived {
        let body = &mut bodies[at];
        // Else something was in the way.
        if body.velocity == before.velocity {
            body.position = end.position;
            body.velocity = end.velocity;
            body.angular = end.angular;
        }
    }

    let moved: Vec<usize> = carried.iter().map(|(at, ..)| links.owner(*at)).collect();
    for (index, position, turn) in carried {
        bodies[index].position = position;
        if let (Some(angular), Some(turn)) = (&mut bodies[index].angular, turn) {
            angular.orientation = turn;
        }
    }

    // Sorted anew each solver iteration because positional correction can
    // change the candidate intervals. After the first one only the pairs of
    // bodies that were moved since are looked at again.
    let mut before = vec![true; bodies.len()];
    let mut now = vec![false; bodies.len()];
    // By contacts, in this step.
    let mut struck = vec![false; bodies.len()];
    let mut left = Vec::new();
    for iteration in 0..ITERATIONS {
        for joint in distance {
            joint.solve(bodies);
        }
        // What a joint holds rigidly is put right for the whole chain: one
        // joint after another they would never get there.
        for group in &groups {
            let moved = |at: &usize| {
                let (a, b) = joints[*at].ends();
                before[a] || b.is_some_and(|b| before[b])
            };
            if group.iter().any(moved)
                && group
                    .iter()
                    .any(|at| joints[*at].off(bodies) > joint3d::MOVED)
            {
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
            for joint in joints.iter_mut().filter(|joint| !joint.asleep) {
                let (a, b) = joint.ends();
                let other = b.unwrap_or(a);
                let struck = struck[a] || struck[other];
                let pace = if struck { f32::INFINITY } else { dt };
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
        for (at, tied) in tied.iter().enumerate() {
            before[at] |= tied;
        }
        if iteration > 0 && !before.contains(&true) {
            break;
        }
        links.pose(bodies);
        pairs.refresh(bodies, index);
        pairs.sort(bodies, &index.extents, 0.0);
        for &(_, _, a, b, _) in &pairs.sorted {
            let (left, right) = if a < b { (a, b) } else { (b, a) };
            let owners = (links.owner(left), links.owner(right));
            if owners.0 == owners.1
                || !(before[owners.0] || before[owners.1] || now[owners.0] || now[owners.1])
            {
                continue;
            }
            let pair = (owners.0.min(owners.1), owners.0.max(owners.1));
            if !ignored.is_empty() && ignored.binary_search(&pair).is_ok() {
                continue;
            }
            let met = if owners != (left, right) {
                links.resolve(bodies, (left, right), shapes, &mut scratch)
            } else if !close(bodies, &index.extents, left, right, 0.0) {
                false
            } else {
                let (before, after) = bodies.split_at_mut(right);
                let tied = joined_round((&before[left], left), (&after[0], right), &hung);
                if tied || shapes::general(&before[left], &after[0]) {
                    let pair = (&mut before[left], &mut after[0]);
                    resolve_general(pair, tied, shapes, &mut scratch)
                } else {
                    resolve(&mut before[left], &mut after[0])
                }
            };
            if met {
                (now[owners.0], now[owners.1]) = (true, true);
                touched.push(pair);
            }
        }
        for apart in &apart {
            let (a, b) = (apart.first, apart.second);
            if (before[a] || before[b] || now[a] || now[b]) && apart.part(bodies) {
                (now[a], now[b]) = (true, true);
            }
        }
        for (struck, now) in struck.iter_mut().zip(&now) {
            *struck |= now;
        }
        // Joints that are not right yet go on.
        for at in left.drain(..) {
            now[at] = true;
        }
        std::mem::swap(&mut before, &mut now);
        now.fill(false);
    }

    hold_free((joints, &groups), bodies, &touched, (0.0, dt));
    for &at in &dynamic {
        let body = &mut bodies[at];
        keep_in_bounds(body);
        body.limit_speed();
        if body.shape == ColliderShape::Sphere && !jointed.get(at).copied().unwrap_or(false) {
            integrate_rotation(body, dt);
        }
    }
    links.pose(bodies);
    fall_asleep(
        (ids, bodies),
        (&dynamic, &moved),
        (&touched, held),
        (&tied, joints, &links),
        shapes,
        index,
        memory,
    );
    // The index leaves the step knowing where everything is.
    for &at in &pairs.moving {
        index.follow(at, &bodies[at], 0.0);
    }
    index.kept = Some((pairs.met, pairs.counts));
}

/// Hold the joints of bodies that touch nothing, for where the bodies are
/// after `ahead` seconds. Returns the bodies that did not go straight: with
/// the speed they have for now, and as they are at the end.
fn hold_free(
    (joints, groups): (&mut [joint3d::Compiled], &[Vec<usize>]),
    bodies: &mut [Body3d],
    touched: &[(usize, usize)],
    (ahead, dt): (f32, f32),
) -> Vec<(usize, Body3d, Body3d)> {
    let mut arrived = Vec::new();
    if joints.is_empty() {
        return arrived;
    }
    let mut reached = vec![false; bodies.len()];
    for &(a, b) in touched {
        (reached[a], reached[b]) = (true, true);
    }
    let mut free = vec![true; joints.len()];
    for at in joint3d::reached(joints, bodies, &mut reached) {
        free[at] = false;
    }
    for group in groups.iter().filter(|group| free[group[0]]) {
        let mut chain = Chain::new(group, joints, bodies);
        if ahead > 0.0 {
            arrived.extend(chain.go(joints, bodies, ahead, integrate));
            continue;
        }
        chain.solve(bodies, ahead);
        chain.tell(joints, dt);
    }
    arrived
}

/// The joints of sleeping heaps by the heap and the component, without what
/// they bore.
fn joints_of(
    joints: &[joint3d::Compiled],
    heap_of: &[u32],
    heaps: usize,
) -> Vec<Vec<(u32, joint3d::Joint3d)>> {
    let mut of = vec![Vec::new(); heaps];
    for joint in joints {
        let (a, b) = joint.ends();
        let mut heaps = [heap_of[a], b.map_or(AWAKE, |b| heap_of[b])];
        if heaps[0] == heaps[1] {
            heaps[1] = AWAKE;
        }
        for heap in heaps.into_iter().filter(|heap| *heap != AWAKE) {
            let settings = joint3d::Joint3d {
                force: 0.0,
                torque: 0.0,
                ..*joint.settings()
            };
            of[heap as usize].push((joint.owner(), settings));
        }
    }
    for joints in &mut of {
        joints.sort_by_key(|(owner, _)| *owner);
    }
    of
}

/// Wake the heaps that were joined to something, and those something new or
/// moved touches now.
fn wake_from_outside(
    (ids, bodies): (&[u32], &mut [Body3d]),
    (tied, joints, links): (&[bool], &[joint3d::Compiled], &Links),
    shapes: &Shapes,
    index: &mut BodyIndex,
    memory: &mut Memory,
    heap_of: &mut [u32],
) {
    let changed = index.take_changed();
    if memory.sleeping() == 0 {
        return;
    }
    let mut wanted = vec![false; memory.sleeping()];
    for (heap, _) in heap_of.iter().zip(tied).filter(|(_, tied)| **tied) {
        if *heap != AWAKE {
            wanted[*heap as usize] = true;
        }
    }
    let joined = joints_of(joints, heap_of, wanted.len());
    for (heap, joints) in joined.iter().enumerate() {
        wanted[heap] |= memory.joined_anew(heap, joints);
    }
    for at in changed {
        let dynamic = bodies[links.owner(at)].inverse_mass > 0.0;
        if dynamic || heap_of[at] != AWAKE {
            continue;
        }
        let around = Bounds::around(
            Vec3::from_array(bodies[at].position),
            index.extents[at] + Vec3::splat(CONTACT_GAP),
        );
        index.each(&around, |other| {
            let heap = heap_of[other];
            if heap != AWAKE
                && !wanted[heap as usize]
                && !memory.knows(heap, ids[at])
                && memory::meet(&bodies[at], &bodies[other], shapes, CONTACT_GAP)
            {
                wanted[heap as usize] = true;
            }
        });
    }
    if wanted.contains(&true) {
        memory.wake(&wanted, bodies, heap_of);
    }
}

/// Wake the heaps bodies that are awake touch; tells whether there were any.
fn wake_touched(
    pairs: &Pairs,
    bodies: &mut [Body3d],
    (links, ignored): (&Links, &[(usize, usize)]),
    shapes: &Shapes,
    memory: &mut Memory,
    heap_of: &mut [u32],
) -> bool {
    if memory.sleeping() == 0 {
        return false;
    }
    let mut wanted = vec![false; memory.sleeping()];
    for &(a, b) in &pairs.met {
        let (a, b) = (a as usize, b as usize);
        let heap = match (heap_of[a], heap_of[b]) {
            (AWAKE, heap) | (heap, AWAKE) if heap != AWAKE => heap as usize,
            _ => continue,
        };
        let (one, other) = (links.owner(a), links.owner(b));
        let awake = if heap_of[a] == AWAKE { one } else { other };
        // What is fixed was looked at already.
        if wanted[heap] || bodies[awake].inverse_mass == 0.0 {
            continue;
        }
        let (left, right) = (&bodies[a], &bodies[b]);
        if !left.trigger
            && !right.trigger
            && left.collision.allows(right.collision)
            && ignored
                .binary_search(&(one.min(other), one.max(other)))
                .is_err()
            && memory::meet(left, right, shapes, CONTACT_GAP)
        {
            wanted[heap] = true;
        }
    }
    let any = wanted.contains(&true);
    if any {
        memory.wake(&wanted, bodies, heap_of);
    }
    any
}

/// Boxes of stacks that do nothing for a while but sway about one place, on
/// a base that stands: so high ones may, as the last errors of the passes are
/// longest at their tops. What topples leaves its place.
fn swaying_on_the_spot(
    ids: &[u32],
    bodies: &[Body3d],
    dynamic: &[usize],
    touched: &[(usize, usize)],
    sways: &mut IdMap<(u8, Vec3)>,
) -> HashSet<usize> {
    let speed = |v: [f32; 3]| Vec3::from_array(v).length();
    let turning = |at: usize| {
        let angular = bodies[at].angular;
        angular.map_or(0.0, |angular| speed(angular.velocity))
    };
    let slow = |at: usize| speed(bodies[at].velocity) < SLEEP_SPEED && turning(at) < SLEEP_SPEED;
    let sway = |at: usize| {
        bodies[at].shape == ColliderShape::Box
            && speed(bodies[at].velocity) < SWAY_SPEED
            && turning(at) < SLEEP_SPEED
    };
    if !dynamic.iter().any(|at| !slow(*at) && sway(*at)) && sways.is_empty() {
        return HashSet::new();
    }
    let fixed = |at: usize| bodies[at].inverse_mass == 0.0;
    let mut above = heaps_of(touched, bodies);
    let mut other = vec![false; bodies.len()];
    for &at in dynamic.iter().filter(|at| !sway(**at)) {
        other[root(&mut above, at as u32) as usize] = true;
    }
    for &(a, b) in touched {
        let base = if fixed(a) { b } else { a };
        let moves = speed(bodies[base].velocity) >= REST_SPEED;
        if (fixed(a) || fixed(b)) && !fixed(base) && moves {
            other[root(&mut above, base as u32) as usize] = true;
        }
    }
    let before = std::mem::take(sways);
    let mut long = HashSet::new();
    for &at in dynamic {
        if other[root(&mut above, at as u32) as usize] {
            continue;
        }
        let place = Vec3::from_array(bodies[at].position);
        let known = before.get(&ids[at]).copied();
        let known = known.filter(|(_, from)| from.distance(place) < SWAY_WAY);
        let (ticks, from) = known.unwrap_or((0, place));
        let ticks = (ticks + 1).min(SWAY_TICKS);
        sways.insert(ids[at], (ticks, from));
        if ticks == SWAY_TICKS {
            long.insert(at);
        }
    }
    long
}

/// Count how long bodies lie still, and put heaps to sleep where all do.
fn fall_asleep(
    (ids, bodies): (&[u32], &mut [Body3d]),
    (dynamic, carried): (&[usize], &[usize]),
    (touched, held): (&[(usize, usize)], Vec<Held>),
    (tied, joints, links): (&[bool], &[joint3d::Compiled], &Links),
    shapes: &Shapes,
    index: &BodyIndex,
    memory: &mut Memory,
) {
    let mut supported = vec![false; bodies.len()];
    let mut riding: Vec<u32> = Vec::new();
    for &(a, b) in touched {
        (supported[a], supported[b]) = (true, true);
    }
    // What is joined to something fixed hangs on it, what is joined to
    // something that lies does so with it, and what a motor turns goes on.
    let mut hung = vec![false; if joints.is_empty() { 0 } else { bodies.len() }];
    joint3d::mark_jointed(joints, &mut hung);
    let mut runs = vec![false; hung.len()];
    let mut heap_pairs = touched.to_vec();
    let awake = joints.iter().filter(|joint| !joint.asleep);
    for joint in awake {
        let (a, b) = joint.ends();
        let fixed = |at: usize| bodies[at].inverse_mass == 0.0;
        if fixed(a) || b.is_none_or(fixed) {
            supported[a] = true;
            b.into_iter().for_each(|b| supported[b] = true);
        }
        runs[a] |= joint.runs();
        b.into_iter().for_each(|b| runs[b] |= joint.runs());
        heap_pairs.extend(b.map(|b| (a, b)));
    }
    if !joints.is_empty() {
        let mut above = heaps_of(&heap_pairs, bodies);
        let mut whole = vec![false; bodies.len()];
        for &at in dynamic.iter().filter(|at| supported[**at]) {
            whole[root(&mut above, at as u32) as usize] = true;
        }
        for &at in dynamic {
            supported[at] = whole[root(&mut above, at as u32) as usize];
        }
    }
    let touched = &heap_pairs[..];
    // What lies on something that is moved goes with it, however slowly.
    let mut above: Vec<u32> = Vec::new();
    for &at in carried {
        for &(a, b) in touched.iter().filter(|(a, b)| *a == at || *b == at) {
            if above.is_empty() {
                above = heaps_of(touched, bodies);
            }
            let other = if a == at { b } else { a };
            let heap = root(&mut above, other as u32);
            riding.push(heap);
        }
    }
    let slow = |speed: [f32; 3]| Vec3::from_array(speed).length() < SLEEP_SPEED;
    let patient = swaying_on_the_spot(ids, bodies, dynamic, touched, &mut memory.sways);
    let mut any = false;
    for &at in dynamic {
        let body = &mut bodies[at];
        // On joints a thin limb may turn about itself for long, though next
        // to nothing moves: there its energy counts.
        let still = if hung.get(at).copied().unwrap_or(false) {
            body.motion() * 2.0 * body.inverse_mass < SLEEP_SPEED * SLEEP_SPEED
        } else {
            slow(body.velocity) && body.angular.is_none_or(|angular| slow(angular.velocity))
        };
        let still = (still || patient.contains(&at))
            && supported[at]
            && !tied[at]
            && !runs.get(at).copied().unwrap_or(false)
            && (riding.is_empty() || !riding.contains(&root(&mut above, at as u32)));
        body.rest = if still {
            (body.rest + 1).min(ASLEEP)
        } else {
            0
        };
        any |= body.rest == ASLEEP;
    }
    if !any {
        memory.set_held(held);
        return;
    }
    let mut above = heaps_of(touched, bodies);
    let mut awake = vec![false; bodies.len()];
    for &at in dynamic {
        if bodies[at].rest < ASLEEP {
            awake[root(&mut above, at as u32) as usize] = true;
        }
    }
    let mut number = vec![AWAKE; bodies.len()];
    let mut heaps: Vec<Vec<usize>> = Vec::new();
    let mut heap_of = vec![AWAKE; bodies.len()];
    for &at in dynamic {
        let root = root(&mut above, at as u32) as usize;
        if awake[root] {
            continue;
        }
        if number[root] == AWAKE {
            number[root] = heaps.len() as u32;
            heaps.push(Vec::new());
        }
        heap_of[at] = number[root];
        heaps[number[root] as usize].push(at);
        bodies[at].rest = ASLEEP + 1;
        stop(&mut bodies[at]);
    }
    if heaps.is_empty() {
        memory.set_held(held);
        return;
    }
    for part in links.bodies() {
        let heap = heap_of[links.owner(part)];
        if heap != AWAKE {
            heap_of[part] = heap;
            heaps[heap as usize].push(part);
        }
    }
    // The pushes of a heap sleep with it.
    let places: IdMap<u32> = heap_of
        .iter()
        .enumerate()
        .filter(|(_, heap)| **heap != AWAKE)
        .map(|(at, heap)| (ids[at], *heap))
        .collect();
    let mut pushes: Vec<Vec<Held>> = vec![Vec::new(); heaps.len()];
    let mut rest = Vec::new();
    for held in held {
        let heap = places
            .get(&held.pair.0)
            .or_else(|| places.get(&held.pair.1));
        match heap {
            Some(heap) => pushes[*heap as usize].push(held),
            None => rest.push(held),
        }
    }
    memory.set_held(rest);
    let joined = joints_of(joints, &heap_of, heaps.len());
    // What they are joined to and does not sleep with them.
    let mut ends: Vec<Vec<usize>> = vec![Vec::new(); heaps.len()];
    for joint in joints {
        if let (a, Some(b)) = joint.ends() {
            for (own, other) in [(a, b), (b, a)] {
                if heap_of[own] != AWAKE && heap_of[other] == AWAKE {
                    ends[heap_of[own] as usize].push(other);
                }
            }
        }
    }
    let kept = heaps
        .into_iter()
        .zip(pushes)
        .zip(joined.into_iter().zip(ends));
    for (heap, ((members, held), (joined, mut around))) in kept.enumerate() {
        for &at in &members {
            let near = Bounds::around(
                Vec3::from_array(bodies[at].position),
                index.extents[at] + Vec3::splat(CONTACT_GAP),
            );
            index.each(&near, |other| {
                if heap_of[other] != heap as u32
                    && memory::meet(&bodies[at], &bodies[other], shapes, CONTACT_GAP)
                {
                    around.push(other);
                }
            });
        }
        around.sort_unstable();
        around.dedup();
        memory.sleep(&members, &around, (held, joined), (ids, bodies, shapes));
    }
}

/// What moves and touches is one heap: the first body of the heap of each.
fn heaps_of(touched: &[(usize, usize)], bodies: &[Body3d]) -> Vec<u32> {
    let mut above: Vec<u32> = (0..bodies.len() as u32).collect();
    for &(a, b) in touched {
        if bodies[a].inverse_mass > 0.0 && bodies[b].inverse_mass > 0.0 {
            let (a, b) = (root(&mut above, a as u32), root(&mut above, b as u32));
            above[a.max(b) as usize] = a.min(b);
        }
    }
    above
}

fn stop(body: &mut Body3d) {
    body.velocity = [0.0; 3];
    if let Some(angular) = &mut body.angular {
        angular.velocity = [0.0; 3];
    }
}

fn root(above: &mut [u32], mut at: u32) -> u32 {
    while above[at as usize] != at {
        above[at as usize] = above[above[at as usize] as usize];
        at = above[at as usize];
    }
    at
}

/// Whether the boxes around two bodies (half sizes `extents`) are at most
/// `gap` apart: cheap, and tells most pairs that never touch.
fn close(bodies: &[Body3d], extents: &[Vec3], a: usize, b: usize, gap: f32) -> bool {
    let away = Vec3::from_array(bodies[a].position) - Vec3::from_array(bodies[b].position);
    // The rest is for rounding.
    let reach = extents[a] + extents[b] + Vec3::splat(gap + 1e-3);
    away.y.abs() <= reach.y && away.z.abs() <= reach.z
}

/// What may touch during a step: only pairs with a body of mass (or a part
/// of one), so fixed bodies cost nothing by being many.
struct Pairs {
    /// Bodies that change place during the step.
    moving: Vec<usize>,
    /// Whether contacts of a body are of interest by themselves.
    counts: Vec<bool>,
    /// Pairs whose boxes in the index meet. These have some room, so the
    /// pairs hold until a body leaves its own.
    met: Vec<(u32, u32)>,
    /// Those of them that are kept apart by their points of contact.
    solved: Vec<bool>,
    /// Whether a body left its box in this refresh.
    left: Vec<bool>,
    /// Those near enough along X: the left ends of both and the bodies, by
    /// these. Contacts are answered in this order.
    sorted: Vec<Near>,
}

impl Pairs {
    fn new<T>(
        count: usize,
        dynamic: &[usize],
        links: &Links,
        carried: &[(usize, T, Turn)],
        heap_of: &[u32],
    ) -> Self {
        let mut counts = vec![false; count];
        let mut moving = Vec::with_capacity(dynamic.len() + carried.len());
        let parts = links.bodies().filter(|at| heap_of[*at] == AWAKE);
        for at in dynamic.iter().copied().chain(parts) {
            if !std::mem::replace(&mut counts[at], true) {
                moving.push(at);
            }
        }
        let carried = carried.iter().map(|(at, ..)| *at);
        moving.extend(carried.filter(|at| !counts[*at]));
        Self {
            moving,
            counts,
            met: Vec::new(),
            solved: Vec::new(),
            left: vec![false; count],
            sorted: Vec::new(),
        }
    }

    /// Begin with the pairs the last step left.
    fn begin(&mut self, bodies: &[Body3d], index: &mut BodyIndex) {
        let mut gone: Vec<usize> = Vec::new();
        match index.kept.take() {
            Some((met, mut counted)) => {
                self.met = met;
                counted.resize(self.counts.len(), false);
                for (at, counts) in self.counts.iter().enumerate() {
                    if *counts && !counted[at] {
                        gone.push(at);
                    }
                }
                for &at in &self.moving {
                    index.follow(at, &bodies[at], CONTACT_GAP + 2e-3);
                }
                // Among them those that just left their boxes.
                gone.extend(index.take_replaced());
                gone.retain(|at| *at < bodies.len());
                gone.sort_unstable();
                gone.dedup();
            }
            None => {
                index.take_replaced();
                for &at in &self.moving {
                    index.follow(at, &bodies[at], CONTACT_GAP + 2e-3);
                    gone.push(at);
                }
            }
        }
        let counts = &self.counts;
        self.met
            .retain(|(a, b)| counts[*a as usize] || counts[*b as usize]);
        self.solved = vec![false; self.met.len()];
        self.look(gone, index);
    }

    /// Take in where the bodies are now.
    fn refresh(&mut self, bodies: &[Body3d], index: &mut BodyIndex) {
        let mut gone = Vec::new();
        for &at in &self.moving {
            // `close` lets this much through.
            if index.follow(at, &bodies[at], CONTACT_GAP + 2e-3) {
                gone.push(at);
            }
        }
        index.take_replaced();
        self.look(gone, index);
    }

    /// Find the pairs of these bodies again.
    fn look(&mut self, gone: Vec<usize>, index: &BodyIndex) {
        if gone.is_empty() {
            return;
        }
        for &at in &gone {
            self.left[at] = true;
        }
        let Self {
            met,
            solved,
            left,
            counts,
            ..
        } = self;
        let mut kept = 0;
        // They stay solved when they are found again.
        let mut known: Vec<(u32, u32)> = Vec::new();
        for at in 0..met.len() {
            let (a, b) = met[at];
            if !left[a as usize] && !left[b as usize] {
                met[kept] = met[at];
                solved[kept] = solved[at];
                kept += 1;
            } else if solved[at] {
                known.push((a.min(b), a.max(b)));
            }
        }
        known.sort_unstable();
        met.truncate(kept);
        solved.truncate(kept);
        for &at in &gone {
            let Some(room) = index.room(at) else {
                continue;
            };
            index.each(&room, |other| {
                // Of two that left, the pair is found from both.
                let twice = left[other] && other <= at;
                if other != at && !twice && (counts[at] || counts[other]) {
                    let pair = (at.min(other) as u32, at.max(other) as u32);
                    met.push(pair);
                    solved.push(known.binary_search(&pair).is_ok());
                }
            });
        }
        for at in gone {
            left[at] = false;
        }
    }

    /// The pairs at most `gap` apart along X, from left to right.
    fn sort(&mut self, bodies: &[Body3d], extents: &[Vec3], gap: f32) {
        self.sorted.clear();
        let open = self.met.iter().zip(&self.solved).enumerate();
        self.sorted
            .extend(open.filter_map(|(pair, (&(a, b), &solved))| {
                if solved {
                    return None;
                }
                let (a, b) = (a as usize, b as usize);
                let from = |at: usize| bodies[at].position[0] - extents[at].x;
                let (min_a, min_b) = (from(a), from(b));
                let swap = min_b.total_cmp(&min_a).then(b.cmp(&a)).is_lt();
                let (a, b, min_a, min_b) = if swap {
                    (b, a, min_b, min_a)
                } else {
                    (a, b, min_a, min_b)
                };
                let max_a = bodies[a].position[0] + extents[a].x;
                (min_b <= max_a + gap).then_some((min_a, min_b, a, b, pair))
            }));
        self.sorted.sort_unstable_by(|x, y| {
            let first = x.0.total_cmp(&y.0).then(x.2.cmp(&y.2));
            first.then(x.1.total_cmp(&y.1)).then(x.3.cmp(&y.3))
        });
    }
}

type Turn = Option<[f32; 4]>;

/// The left ends of two bodies along X, their dense indices, and which pair
/// of [`Pairs::met`] it is.
type Near = (f32, f32, usize, usize, usize);

/// Pairs with a capsule or a static mesh: each contact moves the bodies
/// apart (by inverse mass) and exchanges an impulse at its point. A mesh
/// gives one contact per touching triangle, each found at the current
/// positions so neighbouring coplanar triangles do not push twice.
/// Whether at least one of two colliders is round and one of their bodies
/// hangs on a joint: their speeds are solved in [`settle`] too. Solved after
/// it, contacts and joints would undo each other's work for ever, and a
/// ragdoll would never lie still.
fn joined_round(a: (&Body3d, usize), b: (&Body3d, usize), hung: &[bool]) -> bool {
    let on = |at: usize| hung.get(at).copied().unwrap_or(false);
    let round = |body: &Body3d| {
        matches!(body.shape, ColliderShape::Sphere | ColliderShape::Capsule) && !body.ccd
    };
    (on(a.1) || on(b.1)) && !a.0.ccd && !b.0.ccd && (round(a.0) || round(b.0))
}

/// Where two colliders touch, one of them round: a capsule may lie on both of
/// its ends. The normals are from `a` to `b`.
fn round_planes(a: &Body3d, b: &Body3d, shapes: &Shapes, scratch: &mut Vec<u32>) -> Vec<Plane> {
    let mut planes: Vec<Plane> = Vec::new();
    let mut add = |normal: Vec3, point: Vec3, depth: f32| {
        let known = planes
            .iter_mut()
            .find(|plane| plane.normal.dot(normal) > 0.999);
        let Some(plane) = known else {
            planes.push(Plane {
                normal,
                points: vec![(point, depth)],
                ..Default::default()
            });
            return;
        };
        let near = |other: &&mut (Vec3, f32)| other.0.distance_squared(point) < 1e-4;
        match plane.points.iter_mut().find(near) {
            Some(other) if other.1 >= depth => {}
            Some(other) => *other = (point, depth),
            None => plane.points.push((point, depth)),
        }
    };
    let parts = |body: &Body3d| {
        let mut parts = vec![*body];
        if body.shape == ColliderShape::Capsule {
            let (low, high, radius) = shapes::round(body);
            parts.extend([low, high].map(|end| Body3d {
                shape: ColliderShape::Sphere,
                position: end.to_array(),
                half_extents: [radius; 3],
                ..*body
            }));
        }
        parts
    };
    if let (true, _) | (_, true) = (shapes::is_mesh(a.shape), shapes::is_mesh(b.shape)) {
        let (shape, place, sign) = if shapes::is_mesh(a.shape) {
            (b, a, 1.0)
        } else {
            (a, b, -1.0)
        };
        let Some(mesh) = shapes.get(place.mesh) else {
            return planes;
        };
        shapes::mesh_candidates(shape, place, mesh, CONTACT_GAP, scratch);
        for part in parts(shape) {
            for &triangle in scratch.iter() {
                let reach = (CONTACT_GAP, shapes);
                let contact = shapes::mesh_triangle_contact(&part, place, mesh, triangle, reach);
                if let Some(contact) = contact {
                    add(contact.normal * sign, contact.point, contact.depth);
                }
            }
        }
        return planes;
    }
    for part in parts(a) {
        if let Some(contact) = shapes::contact(&part, b, shapes, CONTACT_GAP) {
            add(contact.normal, contact.point, contact.depth);
        }
    }
    for part in parts(b).iter().skip(1) {
        if let Some(contact) = shapes::contact(a, part, shapes, CONTACT_GAP) {
            add(contact.normal, contact.point, contact.depth);
        }
    }
    planes
}

/// `settled`: their speeds are solved in [`settle`].
fn resolve_general(
    (a, b): (&mut Body3d, &mut Body3d),
    settled: bool,
    shapes: &Shapes,
    scratch: &mut Vec<u32>,
) -> bool {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return false;
    }
    let mut met = false;
    let a_mesh = shapes::is_mesh(a.shape);
    if a_mesh || shapes::is_mesh(b.shape) {
        let (shape, mesh_body) = if a_mesh { (b, &*a) } else { (a, &*b) };
        let Some(mesh) = shapes.get(mesh_body.mesh) else {
            return false;
        };
        let mut fixed = *mesh_body;
        shapes::mesh_candidates(shape, mesh_body, mesh, 0.0, scratch);
        for &triangle in scratch.iter() {
            let Some(contact) =
                shapes::mesh_triangle_contact(shape, mesh_body, mesh, triangle, (0.0, shapes))
            else {
                continue;
            };
            let settled = settled || shapes::is_flat(shape.shape);
            let slop = if settled { SLOP } else { 0.0 };
            if contact.depth <= slop {
                continue;
            }
            met = true;
            // Normal from the mesh toward the shape: the mesh is "a".
            if settled {
                // Its speed is solved in `settle`.
                move_apart(
                    &mut fixed,
                    shape,
                    contact.normal * way_out(contact.depth),
                    shape.inverse_mass,
                );
            } else {
                apply_contact(&mut fixed, shape, contact, shape.inverse_mass);
            }
        }
        return met;
    }
    if let Some(contact) = shapes::contact(a, b, shapes, 0.0) {
        if settled || shapes::is_flat(a.shape) && shapes::is_flat(b.shape) {
            if contact.depth > SLOP {
                met = true;
                move_apart(a, b, contact.normal * way_out(contact.depth), mass);
            }
        } else if contact.depth > 0.0 {
            met = true;
            apply_contact(a, b, contact, mass);
        }
    }
    met
}

pub(crate) fn apply_contact(a: &mut Body3d, b: &mut Body3d, contact: shapes::Contact, mass: f32) {
    let correction = contact.normal * contact.depth;
    a.position = (Vec3::from_array(a.position)
        - correction * (a.inverse_mass / mass) * a.linear_mask())
    .to_array();
    b.position = (Vec3::from_array(b.position)
        + correction * (b.inverse_mass / mass) * b.linear_mask())
    .to_array();
    resolve_at_point(a, b, contact.normal, contact.point, mass);
    a.enforce_locks();
    b.enforce_locks();
}

fn integrate(body: &mut Body3d, seconds: f32) {
    let way = Vec3::from_array(body.velocity) * seconds;
    body.position = (Vec3::from_array(body.position) + way).to_array();
    integrate_rotation(body, seconds);
}

fn integrate_rotation(body: &mut Body3d, dt: f32) {
    if let Some(angular) = body.angular {
        let delta = Quat::from_scaled_axis(Vec3::from_array(angular.velocity) * dt);
        body.turn_to(delta * Quat::from_array(angular.orientation));
    }
}

fn resolve(a: &mut Body3d, b: &mut Body3d) -> bool {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return false;
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let Some((normal, depth)) = contact(a, b) else {
        return false;
    };
    if a.oriented_box() || b.oriented_box() {
        if a.shape == ColliderShape::Box && b.shape == ColliderShape::Box {
            // Their speeds are solved in `settle`.
            if depth <= SLOP {
                return false;
            }
            move_apart(a, b, normal * way_out(depth), mass);
        } else {
            let point = geometry::contact_point(a, b, normal, depth);
            let contact = shapes::Contact {
                normal,
                depth,
                point,
            };
            apply_contact(a, b, contact, mass);
        }
        return true;
    }
    if a.weight.is_some() || b.weight.is_some() {
        // Its middle is not where the mass is.
        let round = |body: &Body3d| body.shape == ColliderShape::Sphere;
        let point = match (round(a), round(b)) {
            (true, _) => pa + normal * (a.half_extents[0] - depth * 0.5),
            (_, true) => pb - normal * (b.half_extents[0] - depth * 0.5),
            _ => geometry::contact_point(a, b, normal, depth),
        };
        let contact = shapes::Contact {
            normal,
            depth,
            point,
        };
        apply_contact(a, b, contact, mass);
        return true;
    }
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let correction = normal * depth;
    a.position = (pa - correction * weight_a * a.linear_mask()).to_array();
    b.position = (pb + correction * weight_b * b.linear_mask()).to_array();

    resolve_velocity(a, b, normal, mass);
    a.enforce_locks();
    b.enforce_locks();
    true
}

/// Turning boxes may be this deep in each other: pushed out to the last bit
/// they would lose touch and find it again, step after step.
pub(crate) const SLOP: f32 = 0.0005;

const WAY_OUT: f32 = 0.4;

/// How far to move turning boxes apart that are `depth` in each other. In a
/// heap every box is pushed by several others: going all the way at once
/// they would push each other to and fro for ever.
pub(crate) fn way_out(depth: f32) -> f32 {
    let deep = (depth - SLOP).max(0.0);
    if deep > CONTACT_GAP {
        deep - CONTACT_GAP * (1.0 - WAY_OUT)
    } else {
        deep * WAY_OUT
    }
}

/// Points of touching boxes this far apart take part in the contact: a box
/// then lands on its whole face instead of rocking from corner to corner.
const CONTACT_GAP: f32 = 0.02;

/// Move two bodies apart by `correction` (from `a` to `b`), the lighter more.
pub(crate) fn move_apart(a: &mut Body3d, b: &mut Body3d, correction: Vec3, mass: f32) {
    let (wa, wb) = (a.inverse_mass / mass, b.inverse_mass / mass);
    let (pa, pb) = (Vec3::from_array(a.position), Vec3::from_array(b.position));
    a.position = (pa - correction * wa * a.linear_mask()).to_array();
    b.position = (pb + correction * wb * b.linear_mask()).to_array();
}

#[derive(Clone, Copy, Default)]
struct Push {
    ra: Vec3,
    rb: Vec3,
    /// How deep the bodies are in each other there.
    deep: f32,
    /// Speed along the normal wanted at the point, at least.
    target: f32,
    effective: f32,
    /// How a push of 1 along the normal turns the bodies.
    turn_a: Vec3,
    turn_b: Vec3,
    normal: f32,
    /// The same along each of the two ways across the normal.
    across: [Across; 2],
}

impl Push {
    /// Along the normal and both ways across.
    fn all(&self) -> Vec3 {
        Vec3::new(self.normal, self.across[0].push, self.across[1].push)
    }
}

#[derive(Clone, Copy, Default)]
struct Across {
    effective: f32,
    turn_a: Vec3,
    turn_b: Vec3,
    push: f32,
}

/// The speeds of a body while its contacts are solved.
#[derive(Clone, Copy, Default)]
struct Motion {
    velocity: Vec3,
    turning: Vec3,
}

impl Motion {
    fn of(body: &Body3d) -> Self {
        let turning = body.angular.map(|angular| angular.velocity);
        Self {
            velocity: Vec3::from_array(body.velocity),
            turning: Vec3::from_array(turning.unwrap_or_default()),
        }
    }

    fn give(self, body: &mut Body3d) {
        body.velocity = clamp_velocity(self.velocity).to_array();
        if let Some(angular) = &mut body.angular {
            let most = Vec3::splat(MAX_ANGULAR_SPEED);
            angular.velocity = self.turning.clamp(-most, most).to_array();
        }
    }

    fn at(&self, offset: Vec3) -> Vec3 {
        self.velocity + self.turning.cross(offset)
    }
}

/// How bodies answer to a torque, for a share of the weight of 1: found
/// once a step for each.
#[derive(Default)]
struct Inertias(Vec<Option<Mat3>>);

impl Inertias {
    fn of(&mut self, at: usize, body: &Body3d) -> Mat3 {
        if self.0.len() <= at {
            self.0.resize(at + 1, None);
        }
        *self.0[at].get_or_insert_with(|| {
            let answer = |axis| body.angular_response(axis, 1.0).to_array();
            Mat3::from_cols_array_2d(&Vec3::AXES.map(answer))
        })
    }
}

/// The points where two bodies touch, with what pushes them there.
struct Touching {
    /// Dense indices of the bodies, and of the colliders.
    first: usize,
    second: usize,
    colliders: (usize, usize),
    /// See [`Near`]; of two boxes.
    pair: Option<usize>,
    /// How high it is.
    height: f32,
    /// Its points among those of all contacts.
    from: usize,
    count: usize,
    normal: Vec3,
    /// Two ways across the normal.
    ways: [Vec3; 2],
    wa: f32,
    wb: f32,
    friction: f32,
}

impl Touching {
    fn new(
        a: &Body3d,
        b: &Body3d,
        normal: Vec3,
        points: &[(Vec3, f32)],
        (mass, dt): (f32, f32),
        (turn_a, turn_b): (Mat3, Mat3),
        pushes: &mut Vec<Push>,
    ) -> Self {
        let (wa, wb) = (a.inverse_mass / mass, b.inverse_mass / mass);
        let (pa, pb) = (a.centre_of_mass(), b.centre_of_mass());
        let restitution = a.bounce_with(b);
        let (inertia_a, inertia_b) = (turn_a * wa, turn_b * wb);
        let from = pushes.len();
        let ways: [Vec3; 2] = normal.any_orthonormal_pair().into();
        for &(point, deep) in points.iter().take(geometry::MAX_POINTS) {
            let (ra, rb) = (point - pa, point - pb);
            let speed = (surface_velocity(b, rb) - surface_velocity(a, ra)).dot(normal);
            let fast = speed < -RESTITUTION_THRESHOLD;
            // Boxes just moved apart may be a rounding error away.
            let target = match (deep >= -0.001, fast) {
                (true, true) => -speed * restitution,
                (true, false) => deep.min(0.0) / dt,
                // A slow one may close the gap by the next tick, not more.
                (false, false) => deep / dt,
                // A fast one hits first: it is stopped when it touches, so
                // that scripts hear of the collision and of its speed.
                (false, true) => f32::MIN,
            };
            let answer = |along: Vec3| {
                let turn_a = inertia_a * ra.cross(along);
                let turn_b = inertia_b * rb.cross(along);
                let effective = 1.0
                    + turn_a.cross(ra).dot(along).max(0.0)
                    + turn_b.cross(rb).dot(along).max(0.0);
                (turn_a, turn_b, effective)
            };
            let (turn_a, turn_b, effective) = answer(normal);
            let across = ways.map(|way| {
                let (turn_a, turn_b, effective) = answer(way);
                Across {
                    effective,
                    turn_a,
                    turn_b,
                    push: 0.0,
                }
            });
            pushes.push(Push {
                ra,
                rb,
                deep,
                target,
                effective,
                turn_a,
                turn_b,
                normal: 0.0,
                across,
            });
        }
        let height = points.iter().map(|(point, _)| point.y).sum::<f32>();
        Self {
            first: 0,
            second: 0,
            colliders: (0, 0),
            pair: None,
            height: height / points.len() as f32,
            from,
            count: pushes.len() - from,
            normal,
            ways,
            wa,
            wb,
            friction: a.friction_with(b),
        }
    }

    /// How a weight at `centre` (X and Z) is shared by the points, so that it
    /// turns nothing: 1 in all, nothing below 0. `origin` is the place of
    /// the first body.
    fn shares(&self, points: &[Push], origin: Vec3, centre: Vec3) -> [f32; geometry::MAX_POINTS] {
        let even = 1.0 / self.count as f32;
        let flat = |push: &Push| {
            let point = origin + push.ra;
            Vec2::new(point.x, point.z)
        };
        let middle = points.iter().map(flat).sum::<Vec2>() * even;
        let (mut xx, mut xz, mut zz) = (0.0, 0.0, 0.0);
        for push in points {
            let away = flat(push) - middle;
            xx += away.x * away.x;
            xz += away.x * away.y;
            zz += away.y * away.y;
        }
        let mut shares = [0.0; geometry::MAX_POINTS];
        let area = xx * zz - xz * xz;
        let off = Vec2::new(centre.x, centre.z) - middle;
        let slope = if area > 1e-4 * (xx + zz).powi(2) {
            Vec2::new(zz * off.x - xz * off.y, xx * off.y - xz * off.x) / area
        } else {
            Vec2::ZERO
        };
        let mut sum = 0.0;
        for (share, push) in shares.iter_mut().zip(points) {
            *share = (even + slope.dot(flat(push) - middle)).max(0.0);
            sum += *share;
        }
        shares.map(|share| share / sum.max(1e-6))
    }

    /// Begin with `push` (momentum) shared between the points; returns it by
    /// place, as `share_weight` counts it.
    fn start(
        &self,
        a: &mut Body3d,
        b: &mut Body3d,
        points: &mut [Push],
        (shares, push): (&[f32; geometry::MAX_POINTS], f32),
        mass: f32,
    ) -> Vec3 {
        let origin = a.centre_of_mass();
        let mut sum = Vec3::ZERO;
        for (point, share) in points.iter_mut().zip(shares) {
            point.normal = push * share * mass;
            apply_change(a, point.ra, -self.normal * point.normal, self.wa);
            apply_change(b, point.rb, self.normal * point.normal, self.wb);
            let place = origin + point.ra;
            sum += Vec3::new(place.x, 1.0, place.z) * (push * share);
        }
        sum
    }

    /// Begin with the pushes of the last step at the same places.
    fn recall(&self, points: &mut [Push], known: &[Held], a: &mut Motion, b: &mut Motion) {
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
            self.give(self.normal, push.normal, (push.turn_a, push.turn_b), a, b);
            for (way, across) in self.ways.iter().zip(&push.across) {
                self.give(*way, across.push, (across.turn_a, across.turn_b), a, b);
            }
        }
    }

    /// Change the speeds by a push of `change` along `way`.
    #[inline(always)]
    fn give(&self, way: Vec3, change: f32, turns: (Vec3, Vec3), a: &mut Motion, b: &mut Motion) {
        a.velocity -= way * (change * self.wa);
        a.turning -= turns.0 * change;
        b.velocity += way * (change * self.wb);
        b.turning += turns.1 * change;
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
            let slip = Vec2::from_array(self.ways.map(|way| slip.dot(way)));
            let wanted = (Vec2::new(one.push, other.push)
                - slip / one.effective.max(other.effective))
            .clamp_length_max(push.normal * self.friction);
            for ((way, across), wanted) in self.ways.iter().zip([one, other]).zip(wanted.to_array())
            {
                let change = wanted - across.push;
                across.push = wanted;
                changed = changed.max(change.abs());
                self.give(*way, change, (across.turn_a, across.turn_b), a, b);
            }
        }
        changed
    }
}

/// Which body of a contact lies on the other: (the upper one, the lower).
fn stands(first: usize, second: usize, normal: Vec3) -> Option<(usize, usize)> {
    if normal.y > 0.7 {
        Some((second, first))
    } else if normal.y < -0.7 {
        Some((first, second))
    } else {
        None
    }
}

/// First guess of the pushes in piles (contacts by height): every box hands
/// its weight and what lies on it down to what it lies on. The passes find
/// the exact pushes; without this the lower boxes of a stack would hear of
/// the upper ones too slowly.
fn share_weight(
    bodies: &mut [Body3d],
    piles: &[Touching],
    pushes: &mut [Push],
    dt: f32,
    wanted: impl Fn(usize) -> bool,
) {
    let mut supports = vec![0u32; bodies.len()];
    for (_, touching) in piles.iter().enumerate().filter(|(at, _)| wanted(*at)) {
        if let Some((upper, _)) = stands(touching.first, touching.second, touching.normal) {
            supports[upper] += 1;
        }
    }
    // Momentum down that is to be stopped, by body, and that times where it
    // is (X and Z).
    let mut load: Vec<Vec3> = bodies
        .iter()
        .map(|body| match body.inverse_mass {
            0.0 => Vec3::ZERO,
            inverse => {
                let pull = -GRAVITY * body.gravity_scale.max(0.0) * dt;
                let down = (-body.velocity[1]).clamp(0.0, pull) / inverse;
                let centre = body.centre_of_mass();
                Vec3::new(centre.x, 1.0, centre.z) * down
            }
        })
        .collect();
    for (_, touching) in piles.iter().enumerate().rev().filter(|(at, _)| wanted(*at)) {
        let (first, second) = (touching.first, touching.second);
        let Some((upper, lower)) = stands(first, second, touching.normal) else {
            continue;
        };
        let part = load[upper] / supports[upper] as f32;
        if part.y <= 0.0 {
            continue;
        }
        let (mut a, mut b) = (bodies[first], bodies[second]);
        let points = &mut pushes[touching.from..touching.from + touching.count];
        let shares = touching.shares(points, a.centre_of_mass(), part / part.y);
        let mass = a.inverse_mass + b.inverse_mass;
        load[lower] += touching.start(&mut a, &mut b, points, (&shares, part.y), mass);
        (bodies[first], bodies[second]) = (a, b);
    }
}

/// A lying box slower than this (m/s, and radians a second) rests. What is
/// left of its speed then is an error of the passes, and would let stacks
/// creep apart in a minute.
const REST_SPEED: f32 = 0.02;

/// A heap in which nobody is faster than this for half a second falls
/// asleep, as a whole.
const SLEEP_SPEED: f32 = 0.1;

/// Most passes over the contacts of a heap in a step. A large one gets
/// fewer: it comes to the right pushes over some steps, as it begins with
/// those of the last one.
const SETTLE_PASSES: usize = 40;
const FEWEST_PASSES: usize = 6;
/// The same for a heap with joints.
const JOINED_PASSES: usize = 40;
/// A small heap in which nobody is faster than this gets many more: what the
/// passes leave wrong would sway a stack whose boxes lie aside of each other,
/// and once it is right the heap sleeps and costs nothing.
const CALM_SPEED: f32 = 0.8;
/// Boxes on each other that are slower than this sway at most.
const SWAY_SPEED: f32 = 0.4;
/// How long and about how large a place they sway until they may sleep.
const SWAY_TICKS: u8 = 90;
const SWAY_WAY: f32 = 0.08;
/// How many contacts such a heap has at most, its passes, and how many
/// contacts times passes there are for all of them in a step.
const CALM_CONTACTS: usize = 64;
const CALM_PASSES: usize = 240;
const MOST_CALM_PASSES: usize = 1000;
const CALM_BUDGET: usize = 20_000;

fn passes(contacts: u32) -> usize {
    (4000 / contacts.max(1) as usize).clamp(FEWEST_PASSES, SETTLE_PASSES)
}

/// Contacts by the bodies they are of: what does not touch each other is
/// settled by itself, and need not wait for the worst.
struct Heaps {
    /// The heap of each contact.
    of: Vec<u32>,
    changed: Vec<f32>,
    done: Vec<bool>,
    /// How many passes each may take.
    most: Vec<usize>,
    /// Which have few contacts, and no joints.
    small: Vec<bool>,
    /// Whose bodies are slow already: they may take more, to lie still soon.
    calm: Vec<bool>,
    /// Which have joints: these are right once and for all in each pass.
    joined: Vec<bool>,
}

impl Heaps {
    /// `ends`: the bodies of joints, which tie together what does not touch.
    /// Also returns the heap of every body.
    fn new(
        piles: &[Touching],
        bodies: &[Body3d],
        ends: &[(usize, Option<usize>)],
    ) -> (Self, Vec<u32>) {
        let mut above: Vec<u32> = (0..bodies.len() as u32).collect();
        // Fixed bodies pass nothing on.
        let moves = |at: usize| bodies[at].inverse_mass > 0.0;
        let touching = piles.iter().map(|pile| (pile.first, pile.second));
        let joined = ends.iter().filter_map(|(a, b)| Some((*a, (*b)?)));
        for (first, second) in touching.chain(joined) {
            if moves(first) && moves(second) {
                let a = root(&mut above, first as u32);
                let b = root(&mut above, second as u32);
                above[a.max(b) as usize] = a.min(b);
            }
        }
        let mut names = vec![u32::MAX; bodies.len()];
        let mut count = 0;
        let of = piles.iter().map(|touching| {
            let body = if moves(touching.first) {
                touching.first
            } else {
                touching.second
            };
            let name = &mut names[root(&mut above, body as u32) as usize];
            if *name == u32::MAX {
                *name = count;
                count += 1;
            }
            *name
        });
        let of: Vec<u32> = of.collect();
        let mut contacts = vec![0; count as usize];
        for heap in &of {
            contacts[*heap as usize] += 1;
        }
        let mut heap_of = Vec::new();
        let mut joined = vec![false; count as usize];
        let mut most: Vec<usize> = contacts.into_iter().map(passes).collect();
        if !ends.is_empty() {
            let bodies = 0..bodies.len() as u32;
            let heaps = bodies.map(|at| names[root(&mut above, at) as usize]);
            heap_of = heaps.collect();
            let ends = ends.iter().flat_map(|(a, b)| [Some(*a), *b]).flatten();
            for at in ends.filter(|at| moves(*at)) {
                most[heap_of[at] as usize] = JOINED_PASSES;
                joined[heap_of[at] as usize] = true;
            }
        }
        let heaps = Self {
            of,
            changed: vec![0.0; count as usize],
            done: vec![false; count as usize],
            most,
            small: vec![false; count as usize],
            calm: vec![false; count as usize],
            joined,
        };
        (heaps, heap_of)
    }

    /// Give small heaps that are nearly still more passes, as many as there
    /// is time for.
    fn take_time(&mut self, piles: &[Touching], bodies: &[Body3d]) {
        let mut contacts = vec![0usize; self.done.len()];
        self.calm.fill(true);
        for (touching, heap) in piles.iter().zip(&self.of) {
            let heap = *heap as usize;
            contacts[heap] += 1;
            let speed = |at: usize| {
                let body = &bodies[at];
                let turning = body.angular.map_or([0.0; 3], |angular| angular.velocity);
                let turning = Vec3::from_array(turning).length_squared();
                Vec3::from_array(body.velocity)
                    .length_squared()
                    .max(turning)
            };
            let speed = speed(touching.first).max(speed(touching.second));
            self.calm[heap] &= speed < CALM_SPEED * CALM_SPEED;
        }
        let (mut left, mut given) = (CALM_BUDGET, 0);
        for (heap, calm) in self.calm.iter_mut().enumerate() {
            self.small[heap] = !self.joined[heap] && contacts[heap] <= CALM_CONTACTS;
            *calm &= self.small[heap];
            let wanted = contacts[heap] * CALM_PASSES;
            if *calm && wanted <= left {
                left -= wanted;
                self.most[heap] = CALM_PASSES;
                given += contacts[heap];
            }
        }
        // The last ones share what is left: a high stack wants it.
        let more = left / given.max(1);
        let calm = self.most.iter_mut().zip(&self.calm);
        for (most, _) in calm.filter(|(most, calm)| **calm && **most == CALM_PASSES) {
            *most = (*most + more).min(MOST_CALM_PASSES);
        }
    }

    /// Mark what changed little in this pass, or had enough of them;
    /// whether that is all.
    fn settled(&mut self, pass: usize) -> bool {
        for (at, done) in self.done.iter_mut().enumerate() {
            let least = if self.joined[at] {
                1e-3
            } else if self.calm[at] {
                2e-4
            } else {
                1e-4
            };
            *done |= self.changed[at] < least || pass + 1 >= self.most[at];
        }
        self.done.iter().all(|done| *done)
    }
}

/// Where a box touches triangles of one plane of a mesh.
#[derive(Default)]
struct Plane {
    normal: Vec3,
    points: Vec<(Vec3, f32)>,
    /// A face of the mesh is this way, not only an edge.
    face: bool,
}

/// Leave out what pushes along an edge between two faces that hold the box
/// already: what keeps it from both keeps it from the edge. Meshes of
/// blocks have many such edges, and each would be one more contact to
/// solve.
fn drop_edges(planes: &mut Vec<Plane>) {
    let faces: Vec<Vec3> = planes
        .iter()
        .filter(|plane| plane.face)
        .map(|plane| plane.normal)
        .collect();
    let between = |normal: Vec3| {
        faces.iter().enumerate().any(|(at, &a)| {
            faces[at + 1..].iter().any(|&b| {
                // normal = a * x + b * y with neither below zero.
                let along = a.dot(b);
                let area = 1.0 - along * along;
                if area < 1e-3 {
                    return false;
                }
                let (to_a, to_b) = (normal.dot(a), normal.dot(b));
                let x = (to_a - along * to_b) / area;
                let y = (to_b - along * to_a) / area;
                x > 0.0 && y > 0.0 && (a * x + b * y - normal).length_squared() < 1e-3
            })
        })
    };
    planes.retain(|plane| plane.face || !between(plane.normal));
}

/// The speeds of turning boxes that lie on something, before they move.
///
/// All their contacts are solved together: each pass corrects the push at
/// every point, where it may become smaller again but never a pull, until
/// the speeds agree in the whole pile. A box then lies flat (one point, or
/// pushes that only grow, would turn it) and the lower boxes of a stack
/// carry the upper ones.
fn settle(
    (ids, bodies): (&[u32], &mut [Body3d]),
    (pairs, extents): (&[Near], &[Vec3]),
    (links, shapes): (&Links, &Shapes),
    (joints, groups): (&mut [joint3d::Compiled], &[Vec<usize>]),
    (ignored, hung): (&[(usize, usize)], &[bool]),
    (dt, scratch): (f32, &mut Vec<u32>),
    // `pushed`: what limits pushed with in the last step; then in this one.
    (known, touched, pushed): (&[Held], &mut Vec<(usize, usize)>, &mut Vec<joint3d::Pushed>),
) -> (Vec<Held>, Vec<Apart>) {
    let limits = std::mem::take(pushed);
    let mut piles: Vec<Touching> = Vec::new();
    let mut pushes: Vec<Push> = Vec::new();
    let mut inertias = Inertias::default();
    for &(_, _, a, b, pair) in pairs {
        if !close(bodies, extents, a, b, CONTACT_GAP) {
            continue;
        }
        let (left, right) = (a.min(b), a.max(b));
        let (first, second) = (links.owner(left), links.owner(right));
        let (own_a, own_b) = (&bodies[left], &bodies[right]);
        let solid = |body: &Body3d| shapes::is_flat(body.shape) || shapes::is_mesh(body.shape);
        // Round bodies that do not turn: only what holds them on a slope.
        let upright = |body: &Body3d| {
            !solid(body)
                && body.inverse_mass > 0.0
                && !body.ccd
                && (body.angular.is_none() || body.angular_mask() == Vec3::ZERO)
        };
        let round = (upright(own_a) && solid(own_b)) || (upright(own_b) && solid(own_a));
        let tied = joined_round((own_a, first), (own_b, second), hung);
        if first == second
            || !(round || tied || solid(own_a) && solid(own_b))
            || !(round
                || tied
                || own_a.oriented_box()
                || own_b.oriented_box()
                || own_a.shape == ColliderShape::Convex
                || own_b.shape == ColliderShape::Convex
                || shapes::is_mesh(own_a.shape)
                || shapes::is_mesh(own_b.shape))
            || own_a.trigger
            || own_b.trigger
            || !own_a.collision.allows(own_b.collision)
            || ignored
                .binary_search(&(first.min(second), first.max(second)))
                .is_ok()
        {
            continue;
        }
        let (mut body_a, mut body_b) = (bodies[first], bodies[second]);
        let mass = body_a.inverse_mass + body_b.inverse_mass;
        if mass == 0.0 {
            continue;
        }
        body_a.feel_like(own_a);
        body_b.feel_like(own_b);
        let boxes = shapes::is_flat(own_a.shape) && shapes::is_flat(own_b.shape);
        let turns = (
            inertias.of(first, &bodies[first]),
            inertias.of(second, &bodies[second]),
        );
        let mut keep = |normal: Vec3, points: &[(Vec3, f32)]| {
            let touching = Touching::new(
                &body_a,
                &body_b,
                normal,
                points,
                (mass, dt),
                turns,
                &mut pushes,
            );
            piles.push(Touching {
                first,
                second,
                colliders: (left, right),
                pair: boxes.then_some(pair),
                ..touching
            });
            touched.push((first.min(second), first.max(second)));
        };
        let mesh_a = shapes::is_mesh(own_a.shape);
        if tied {
            for plane in round_planes(own_a, own_b, shapes, scratch) {
                keep(plane.normal, &plane.points);
            }
        } else if round {
            let contact = shapes::contact(own_a, own_b, shapes, CONTACT_GAP);
            if let Some(contact) = contact.filter(|contact| contact.normal.y.abs() < 0.999) {
                keep(contact.normal, &[(contact.point, contact.depth)]);
            }
        } else if mesh_a || shapes::is_mesh(own_b.shape) {
            let (shape, mesh_body, sign) = if mesh_a {
                (own_b, own_a, 1.0)
            } else {
                (own_a, own_b, -1.0)
            };
            let Some(mesh) = shapes.get(mesh_body.mesh) else {
                continue;
            };
            shapes::mesh_candidates(shape, mesh_body, mesh, CONTACT_GAP, scratch);
            // Triangles of one plane are one contact.
            let mut planes: Vec<Plane> = Vec::new();
            for &triangle in scratch.iter() {
                let Some(contact) = shapes::mesh_triangle_contact(
                    shape,
                    mesh_body,
                    mesh,
                    triangle,
                    (CONTACT_GAP, shapes),
                ) else {
                    continue;
                };
                let known = planes
                    .iter()
                    .position(|plane| plane.normal.dot(contact.normal) > 0.9999);
                let at = known.unwrap_or_else(|| {
                    planes.push(Plane {
                        normal: contact.normal,
                        ..Default::default()
                    });
                    planes.len() - 1
                });
                planes[at].face |= mesh.faces(triangle, contact.normal);
                shapes::box_triangle_points(
                    shape,
                    mesh_body,
                    mesh,
                    triangle,
                    &contact,
                    (CONTACT_GAP, shapes),
                    &mut planes[at].points,
                );
            }
            drop_edges(&mut planes);
            for mut plane in planes {
                outermost(plane.normal, &mut plane.points);
                keep(plane.normal * sign, &plane.points);
            }
        } else if own_a.shape == ColliderShape::Convex || own_b.shape == ColliderShape::Convex {
            let one = convex::Placed::new(own_a, shapes);
            if let (Some((one, _)), Some((other, _))) = (one, convex::Placed::new(own_b, shapes)) {
                if let Some(touch) = convex::touch(&one, &other, CONTACT_GAP) {
                    keep(touch.normal, &touch.points);
                }
            }
        } else if let Some((normal, depth)) = geometry::oriented_contact(own_a, own_b, CONTACT_GAP)
        {
            let manifold = geometry::box_manifold(own_a, own_b, normal, depth, CONTACT_GAP);
            keep(normal, manifold.points());
        }
    }
    if piles.is_empty() && joints.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Up from the ground, then down from the top, and again.
    piles.sort_by(|a, b| a.height.total_cmp(&b.height));
    // The points in the same order: the passes go over them many times.
    let found = std::mem::take(&mut pushes);
    pushes.reserve(found.len());
    for touching in &mut piles {
        let from = pushes.len();
        pushes.extend_from_slice(&found[touching.from..touching.from + touching.count]);
        touching.from = from;
    }
    if known.is_empty() {
        share_weight(bodies, &piles, &mut pushes, dt, |_| true);
    }
    // Joints of bodies that touch something are part of the pile: solved
    // after it, they would push the bodies back into each other.
    let mut joined = vec![false; if joints.is_empty() { 0 } else { bodies.len() }];
    if !joints.is_empty() {
        for touching in &piles {
            joined[touching.first] = true;
            joined[touching.second] = true;
        }
    }
    let reached = joint3d::reached(joints, bodies, &mut joined);
    let mut holds = joint3d::holds(joints, bodies, &reached, dt);
    let mut mine = vec![false; joints.len()];
    reached.iter().for_each(|at| mine[*at] = true);
    let mut chains: Vec<Chain> = groups
        .iter()
        .filter(|group| mine[group[0]])
        .map(|group| Chain::new(group, joints, bodies))
        .collect();
    let ends: Vec<_> = reached.iter().map(|at| joints[*at].ends()).collect();
    let (mut heaps, heap_of) = Heaps::new(&piles, bodies, &ends);
    heaps.take_time(&piles, bodies);
    // Those there is no time for begin from the weights, not from what was
    // not right in the last step either: errors would add up to a sway.
    let calm = heaps.calm.iter().zip(&heaps.most);
    let fresh: Vec<bool> = calm
        .map(|(calm, most)| *calm && *most < CALM_PASSES)
        .collect();
    if !known.is_empty() && fresh.contains(&true) {
        share_weight(bodies, &piles, &mut pushes, dt, |at| {
            fresh[heaps.of[at] as usize]
        });
    }
    let mut motions = vec![Motion::default(); bodies.len()];
    for touching in &piles {
        for at in [touching.first, touching.second] {
            motions[at] = Motion::of(&bodies[at]);
        }
    }
    let held = holds.iter().flat_map(joint3d::Hold::bodies);
    for at in held.chain(chains.iter().flat_map(Chain::bodies)) {
        motions[at] = Motion::of(&bodies[at]);
    }
    for (at, touching) in piles.iter().enumerate() {
        if fresh[heaps.of[at] as usize] {
            continue;
        }
        let pair = (ids[touching.colliders.0], ids[touching.colliders.1]);
        let from = known.partition_point(|held| held.pair < pair);
        let to = known[from..].partition_point(|held| held.pair == pair) + from;
        if from < to {
            let points = &mut pushes[touching.from..touching.from + touching.count];
            let (mut a, mut b) = (motions[touching.first], motions[touching.second]);
            touching.recall(points, &known[from..to], &mut a, &mut b);
            (motions[touching.first], motions[touching.second]) = (a, b);
        }
    }
    for hold in holds.iter_mut().filter(|_| !limits.is_empty()) {
        for at in hold.bodies() {
            motions[at].give(&mut bodies[at]);
        }
        hold.recall(bodies, &limits);
        for at in hold.bodies() {
            motions[at] = Motion::of(&bodies[at]);
        }
    }
    let chain_bodies = chains.iter().map(|chain| {
        let mut own: Vec<usize> = chain.bodies().collect();
        own.sort_unstable();
        own.dedup();
        own
    });
    let chain_bodies: Vec<Vec<usize>> = chain_bodies.collect();
    let mut leaps = Leaps::new(pushes.len(), heaps.done.len());
    for pass in 0usize.. {
        heaps.changed.fill(0.0);
        for step in 0..piles.len() {
            let at = if pass % 2 == 0 {
                step
            } else {
                piles.len() - 1 - step
            };
            let heap = heaps.of[at] as usize;
            if heaps.done[heap] {
                continue;
            }
            let touching = &piles[at];
            let (mut a, mut b) = (motions[touching.first], motions[touching.second]);
            let points = &mut pushes[touching.from..touching.from + touching.count];
            let own = touching.from..touching.from + touching.count;
            let small = heaps.small[heap];
            if small {
                let last = leaps.last[own.clone()].iter_mut();
                last.zip(points.iter())
                    .for_each(|(last, push)| *last = push.all());
            }
            let changed = touching.pass(points, &mut a, &mut b);
            if small {
                for (last, push) in leaps.last[own].iter_mut().zip(points.iter()) {
                    *last = push.all() - *last;
                    leaps.now[heap] += last.length_squared();
                }
            }
            heaps.changed[heap] = heaps.changed[heap].max(changed);
            (motions[touching.first], motions[touching.second]) = (a, b);
        }
        for hold in &mut holds {
            let heap = heap_of[hold.moving] as usize;
            if heaps.done[heap] {
                continue;
            }
            for at in hold.bodies() {
                motions[at].give(&mut bodies[at]);
            }
            heaps.changed[heap] = heaps.changed[heap].max(hold.pass(bodies));
            for at in hold.bodies() {
                motions[at] = Motion::of(&bodies[at]);
            }
        }
        for (chain, own) in chains.iter_mut().zip(&chain_bodies) {
            let heap = heap_of[chain.body] as usize;
            if heaps.done[heap] {
                continue;
            }
            for &at in own {
                motions[at].give(&mut bodies[at]);
            }
            let changed = chain.pass(bodies, 0.0);
            heaps.changed[heap] = heaps.changed[heap].max(changed);
            for &at in own {
                motions[at] = Motion::of(&bodies[at]);
            }
        }
        if heaps.settled(pass) {
            break;
        }
        leaps.leap(&heaps, &piles, &mut pushes, &mut motions);
    }
    // Joined bodies that touch nothing themselves.
    for &at in chain_bodies.iter().flatten() {
        motions[at].give(&mut bodies[at]);
    }
    for chain in &chains {
        chain.tell(joints, dt);
    }
    for &at in &reached {
        joints[at].settled = true;
    }
    pushed.extend(holds.iter().flat_map(joint3d::Hold::pushed));
    pushed.sort_unstable_by_key(|(key, _)| *key);
    let mut held = Vec::with_capacity(pushes.len());
    for touching in &piles {
        for at in [touching.first, touching.second] {
            let body = &mut bodies[at];
            if body.inverse_mass == 0.0 {
                continue;
            }
            motions[at].give(body);
            body.enforce_locks();
            let slow = |speed: Vec3| speed.length() < REST_SPEED;
            if body.rest >= ASLEEP && slow(motions[at].velocity) && slow(motions[at].turning) {
                stop(body);
            }
        }
        let pair = (ids[touching.colliders.0], ids[touching.colliders.1]);
        let points = &pushes[touching.from..touching.from + touching.count];
        held.extend(
            points
                .iter()
                .filter(|push| push.normal > 0.0)
                .map(|push| Held {
                    pair,
                    normal: touching.normal,
                    place: push.ra,
                    push: push.normal,
                    tangent: touching.ways[0] * push.across[0].push
                        + touching.ways[1] * push.across[1].push,
                }),
        );
    }
    let apart = piles.iter().filter_map(|touching| {
        let points = &pushes[touching.from..touching.from + touching.count];
        Apart::new(touching, points, bodies, dt)
    });
    let apart = apart.collect();
    (held, apart)
}

/// Makes the passes agree sooner: after each, the pushes go on a little the
/// way they went (nonsmooth nonlinear conjugate gradients). High stacks need
/// a small part of the passes then. Not worth it for
/// large heaps.
struct Leaps {
    /// What the last pass changed at every point, and the way they go on.
    last: Vec<Vec3>,
    way: Vec<Vec3>,
    /// The sum of the squares of the changes of each heap, and that before.
    now: Vec<f32>,
    before: Vec<f32>,
}

impl Leaps {
    fn new(points: usize, heaps: usize) -> Self {
        Self {
            last: vec![Vec3::ZERO; points],
            way: vec![Vec3::ZERO; points],
            now: vec![0.0; heaps],
            before: vec![0.0; heaps],
        }
    }

    fn leap(
        &mut self,
        heaps: &Heaps,
        piles: &[Touching],
        pushes: &mut [Push],
        motions: &mut [Motion],
    ) {
        let shares = self.now.iter().zip(&self.before).enumerate();
        let shares: Vec<f32> = shares
            .map(|(heap, (now, before))| {
                let share = now / before;
                let on = heaps.small[heap] && !heaps.done[heap] && share < 1.0;
                if on {
                    share
                } else {
                    0.0
                }
            })
            .collect();
        for (at, touching) in piles.iter().enumerate() {
            let heap = heaps.of[at] as usize;
            if heaps.done[heap] || !heaps.small[heap] {
                continue;
            }
            let share = shares[heap];
            let (mut a, mut b) = (motions[touching.first], motions[touching.second]);
            for point in touching.from..touching.from + touching.count {
                let way = &mut self.way[point];
                if share > 0.0 {
                    let more = *way * share;
                    let push = &mut pushes[point];
                    push.normal += more.x;
                    push.across[0].push += more.y;
                    push.across[1].push += more.z;
                    touching.give(
                        touching.normal,
                        more.x,
                        (push.turn_a, push.turn_b),
                        &mut a,
                        &mut b,
                    );
                    for (along, (across, more)) in touching
                        .ways
                        .iter()
                        .zip(push.across.iter().zip([more.y, more.z]))
                    {
                        touching.give(*along, more, (across.turn_a, across.turn_b), &mut a, &mut b);
                    }
                }
                *way = *way * share + self.last[point];
            }
            (motions[touching.first], motions[touching.second]) = (a, b);
        }
        std::mem::swap(&mut self.now, &mut self.before);
        self.now.fill(0.0);
    }
}

/// Two boxes in contact while their positions are corrected: they only move
/// then, so that how deep they are in each other follows from where they are.
struct Apart {
    first: usize,
    second: usize,
    pair: usize,
    normal: Vec3,
    /// How deep they would be with both bodies in the origin.
    deep: f32,
}

impl Apart {
    /// `bodies` have the speeds of this step and the places of the last one.
    fn new(touching: &Touching, points: &[Push], bodies: &[Body3d], dt: f32) -> Option<Self> {
        let (a, b) = (&bodies[touching.first], &bodies[touching.second]);
        let turned = |body: &Body3d| {
            body.angular.map_or(Quat::IDENTITY, |angular| {
                Quat::from_scaled_axis(Vec3::from_array(angular.velocity) * dt)
            })
        };
        let (qa, qb) = (turned(a), turned(b));
        // The deepest point after the bodies have turned.
        let deep = points
            .iter()
            .map(|push| {
                let arms = (qa * push.ra - push.ra) - (qb * push.rb - push.rb);
                push.deep + arms.dot(touching.normal)
            })
            .fold(f32::NEG_INFINITY, f32::max);
        let start = a.centre_of_mass() - b.centre_of_mass();
        Some(Self {
            first: touching.first,
            second: touching.second,
            pair: touching.pair?,
            normal: touching.normal,
            deep: deep - start.dot(touching.normal),
        })
    }

    /// Whether they had to be moved.
    fn part(&self, bodies: &mut [Body3d]) -> bool {
        let (low, high) = (self.first.min(self.second), self.first.max(self.second));
        let (left, right) = bodies.split_at_mut(high);
        let (mut a, mut b) = (&mut left[low], &mut right[0]);
        if self.first > self.second {
            std::mem::swap(&mut a, &mut b);
        }
        let depth = self.deep + (a.centre_of_mass() - b.centre_of_mass()).dot(self.normal);
        if depth <= SLOP {
            return false;
        }
        let mass = a.inverse_mass + b.inverse_mass;
        move_apart(a, b, self.normal * way_out(depth), mass);
        true
    }
}

/// The part of its way in this step a body goes before something stops it:
/// anything but, for balls, the fixed boxes, which they bounce off exactly
/// ([`sweep_body`]). Every collider of the body looks with a ball a little
/// smaller than fits into it, in steps no wall is thin enough for.
fn way_free(
    own: usize,
    (bodies, index): (&[Body3d], &BodyIndex),
    (links, ignored): (&Links, &[(usize, usize)]),
    shapes: &Shapes,
    dt: f32,
) -> f32 {
    const MOST_STEPS: f32 = 512.0;
    let velocity = Vec3::from_array(bodies[own].velocity);
    let parts = links.bodies().filter(|part| links.owner(*part) == own);
    let mut free = 1.0f32;
    let mut near = Vec::new();
    for at in parts.chain([own]) {
        let collider = &bodies[at];
        let core = core_radius(collider);
        if collider.shape == ColliderShape::None
            || collider.trigger
            || velocity.length() * dt < core * 0.5
        {
            continue;
        }
        let start = Vec3::from_array(collider.position);
        let way = velocity * dt;
        let from = Bounds::around(start, Vec3::splat(core));
        let to = Bounds::around(start + way, Vec3::splat(core));
        index.near(&from.union(to).grown(0.05), &mut near);
        for &other in &near {
            let obstacle = &bodies[other];
            let owner = links.owner(other);
            let fixed = bodies[owner].inverse_mass == 0.0;
            let swept = collider.shape == ColliderShape::Sphere && at == own;
            if owner == own
                || obstacle.trigger
                || !collider.collision.allows(obstacle.collision)
                || (swept && fixed && obstacle.shape == ColliderShape::Box)
                || ignored
                    .binary_search(&(own.min(owner), own.max(owner)))
                    .is_ok()
            {
                continue;
            }
            // Seen from the obstacle.
            let way = (velocity - Vec3::from_array(bodies[owner].velocity)) * dt;
            let touches = |radius: f32, time: f32| {
                let mut ball = Body3d::dynamic_sphere([0.0; 3], radius);
                ball.position = (start + way * time).to_array();
                memory::meet(&ball, obstacle, shapes, 0.0)
            };
            // One already a little inside is held by a smaller middle.
            let radius = [0.8, 0.4].map(|part| core * part);
            let Some(radius) = radius.into_iter().find(|radius| !touches(*radius, 0.0)) else {
                continue;
            };
            let steps = (way.length() / radius).ceil().clamp(1.0, MOST_STEPS);
            let mut before = 0.0;
            for step in 1..=steps as usize {
                let time = step as f32 / steps;
                if before >= free {
                    break;
                }
                if touches(radius, time) {
                    let (mut low, mut high) = (before, time);
                    for _ in 0..12 {
                        let middle = (low + high) * 0.5;
                        if touches(radius, middle) {
                            high = middle;
                        } else {
                            low = middle;
                        }
                    }
                    // Where the collider itself touches, not its middle.
                    let back = (core - radius) / way.length();
                    free = free.min((low - back).max(0.0));
                    break;
                }
                before = time;
            }
        }
    }
    free
}

/// Whether a body moves so far in a step that it could be past a wall
/// before anything notices. Balls have their own sweep ([`Body3d::ccd`]).
fn leaps(body: &Body3d, dt: f32) -> bool {
    body.inverse_mass > 0.0
        && !body.trigger
        && !matches!(body.shape, ColliderShape::Sphere | ColliderShape::None)
        && Vec3::from_array(body.velocity).length() * dt > core_radius(body)
}

/// The largest ball inside a body, around its centre.
fn core_radius(body: &Body3d) -> f32 {
    Vec3::from_array(body.half_extents).min_element()
}

/// Move a fast body, but not past a fixed box: it stops where its middle
/// touches it, a little inside. The contact found there takes its speed.
fn leap(
    body: &mut Body3d,
    (bodies, index): (&[Body3d], &BodyIndex),
    near: &mut Vec<usize>,
    dt: f32,
) {
    let start = Vec3::from_array(body.position);
    let way = Vec3::from_array(body.velocity) * dt;
    fixed_boxes(bodies, index, (start, way, core_radius(body)), near);
    let first = near
        .iter()
        .map(|at| &bodies[*at])
        .filter(|fixed| !fixed.trigger && body.collision.allows(fixed.collision))
        .filter_map(|fixed| {
            // One already a little inside is held by a smaller middle.
            [1.0, 0.8, 0.4]
                .into_iter()
                .find_map(|part| ccd::sweep_sphere_box(start, way, core_radius(body) * part, fixed))
        })
        .map(|(time, _)| time)
        .fold(1.0, f32::min);
    let inside = (0.05 * core_radius(body) / way.length()).min(1.0 - first);
    body.position = (start + way * (first + inside)).to_array();
}

/// The fixed boxes a ball may meet on its way.
fn fixed_boxes(
    bodies: &[Body3d],
    index: &BodyIndex,
    (start, way, radius): (Vec3, Vec3, f32),
    near: &mut Vec<usize>,
) {
    let from = Bounds::around(start, Vec3::splat(radius));
    let to = Bounds::around(start + way, Vec3::splat(radius));
    index.near(&from.union(to).grown(1e-3), near);
    near.retain(|at| bodies[*at].inverse_mass == 0.0 && bodies[*at].shape == ColliderShape::Box);
}

/// Leave the outermost of many points of a plane, as many as a contact has.
pub(crate) fn outermost(normal: Vec3, points: &mut Vec<(Vec3, f32)>) {
    if points.len() <= geometry::MAX_POINTS {
        return;
    }
    let (u, v) = normal.any_orthonormal_pair();
    let mut chosen: Vec<usize> = (0..geometry::MAX_POINTS)
        .filter_map(|turn| {
            let (sin, cos) =
                (turn as f32 * std::f32::consts::TAU / geometry::MAX_POINTS as f32).sin_cos();
            let far = |at: usize| points[at].0.dot(u * cos + v * sin);
            (0..points.len()).max_by(|&a, &b| far(a).total_cmp(&far(b)).then(b.cmp(&a)))
        })
        .collect();
    chosen.sort_unstable();
    chosen.dedup();
    *points = chosen.into_iter().map(|at| points[at]).collect();
}

fn surface_velocity(body: &Body3d, offset: Vec3) -> Vec3 {
    Vec3::from_array(body.velocity)
        + body.angular.map_or(Vec3::ZERO, |angular| {
            Vec3::from_array(angular.velocity).cross(offset)
        })
}

fn angular_effect(body: &Body3d, offset: Vec3, axis: Vec3, weight: f32) -> f32 {
    body.angular_response(offset.cross(axis), weight)
        .cross(offset)
        .dot(axis)
        .max(0.0)
}

fn apply_change(body: &mut Body3d, offset: Vec3, change: Vec3, weight: f32) {
    let angular_change = body.angular_response(offset.cross(change), weight);
    body.velocity = clamp_velocity(Vec3::from_array(body.velocity) + change * weight).to_array();
    if let Some(angular) = &mut body.angular {
        angular.velocity = (Vec3::from_array(angular.velocity) + angular_change)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
}

/// Single-point contact impulse for oriented shapes, using world inertia
/// and recomputed tangential velocity after the normal impulse.
fn resolve_at_point(a: &mut Body3d, b: &mut Body3d, normal: Vec3, point: Vec3, mass: f32) {
    let ra = point - a.centre_of_mass();
    let rb = point - b.centre_of_mass();
    let wa = a.inverse_mass / mass;
    let wb = b.inverse_mass / mass;
    let relative = surface_velocity(b, rb) - surface_velocity(a, ra);
    let speed = relative.dot(normal);
    if speed >= 0.0 {
        return;
    }
    let restitution = if speed.abs() > RESTITUTION_THRESHOLD {
        a.bounce_with(b)
    } else {
        0.0
    };
    let effective = 1.0 + angular_effect(a, ra, normal, wa) + angular_effect(b, rb, normal, wb);
    let normal_change = -(1.0 + restitution) * speed / effective;
    apply_change(a, ra, -normal * normal_change, wa);
    apply_change(b, rb, normal * normal_change, wb);
    let relative = surface_velocity(b, rb) - surface_velocity(a, ra);
    let tangent = relative - normal * relative.dot(normal);
    let speed = tangent.length();
    if speed > 1e-6 {
        let tangent = tangent / speed;
        let effective =
            1.0 + angular_effect(a, ra, tangent, wa) + angular_effect(b, rb, tangent, wb);
        let friction = a.friction_with(b);
        let change = tangent * (speed / effective).min(normal_change * friction);
        apply_change(a, ra, change, wa);
        apply_change(b, rb, -change, wb);
    }
}

fn sweep_body(
    body: &mut Body3d,
    (bodies, index): (&[Body3d], &BodyIndex),
    near: &mut Vec<usize>,
    dt: f32,
) {
    let mut remaining = dt;
    // Stop at the last safe position if too many impacts occur in one tick.
    for _ in 0..4 {
        let start = Vec3::from_array(body.position);
        let displacement = Vec3::from_array(body.velocity) * remaining;
        let mut closest = None;
        let radius = body.half_extents[0];
        fixed_boxes(bodies, index, (start, displacement, radius), near);
        for obstacle in near.iter().map(|at| &bodies[*at]) {
            if !body.collision.allows(obstacle.collision) {
                continue;
            }
            if let Some(hit) =
                ccd::sweep_sphere_box(start, displacement, body.half_extents[0], obstacle)
            {
                if closest.as_ref().is_none_or(|(time, _, _)| hit.0 < *time) {
                    closest = Some((hit.0, hit.1, obstacle));
                }
            }
        }
        let Some((time, outward, obstacle)) = closest else {
            body.position = (start + displacement).to_array();
            return;
        };
        body.position = (start + displacement * time + outward * 0.0001).to_array();
        let mut fixed = *obstacle;
        let mass = body.inverse_mass;
        resolve_velocity(body, &mut fixed, -outward, mass);
        remaining *= 1.0 - time;
        if remaining <= 1e-7 {
            return;
        }
    }
}

fn resolve_velocity(a: &mut Body3d, b: &mut Body3d, normal: Vec3, mass: f32) {
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let va = Vec3::from_array(a.velocity);
    let vb = Vec3::from_array(b.velocity);
    let relative = vb - va;
    let normal_speed = relative.dot(normal);
    if normal_speed >= 0.0 {
        return;
    }
    let restitution = if normal_speed.abs() > RESTITUTION_THRESHOLD {
        a.bounce_with(b)
    } else {
        0.0
    };
    let speed_change = -(1.0 + restitution) * normal_speed;
    if a.angular.is_some() || b.angular.is_some() {
        resolve_angular_friction(a, b, normal, speed_change, mass);
        return;
    }
    let tangent = relative - normal * normal_speed;
    let tangent_speed = tangent.length();
    let friction = a.friction_with(b);
    let friction_change = if tangent_speed > 1e-6 {
        -tangent / tangent_speed * tangent_speed.min(speed_change * friction)
    } else {
        Vec3::ZERO
    };
    let change = normal * speed_change + friction_change;
    a.velocity = clamp_velocity(va - change * weight_a).to_array();
    b.velocity = clamp_velocity(vb + change * weight_b).to_array();
}

// The normal impulse passes through each sphere center. Only the tangential
// impulse produces torque. AABB bodies and nonrotating spheres have zero
// inverse angular inertia, preserving their previous translational behavior.
fn resolve_angular_friction(
    a: &mut Body3d,
    b: &mut Body3d,
    normal: Vec3,
    speed_change: f32,
    mass: f32,
) {
    // Express impulses in velocity-change units (multiplied by total inverse
    // mass) to avoid overflow for very heavy bodies.
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let ia = if a.angular.is_some() {
        2.5 * weight_a / a.half_extents[0].powi(2)
    } else {
        0.0
    };
    let ib = if b.angular.is_some() {
        2.5 * weight_b / b.half_extents[0].powi(2)
    } else {
        0.0
    };
    let ra = normal * a.half_extents[0];
    let rb = -normal * b.half_extents[0];
    let va = Vec3::from_array(a.velocity);
    let vb = Vec3::from_array(b.velocity);
    let surface_a = a
        .angular
        .map_or(va, |state| va + Vec3::from_array(state.velocity).cross(ra));
    let surface_b = b
        .angular
        .map_or(vb, |state| vb + Vec3::from_array(state.velocity).cross(rb));
    let relative = surface_b - surface_a;
    let tangent = relative - normal * relative.dot(normal);
    let tangent_speed = tangent.length();
    let effective = 1.0 + ia * ra.length_squared() + ib * rb.length_squared();
    let friction = a.friction_with(b);
    let jt = if tangent_speed > 1e-6 {
        -tangent / tangent_speed * (tangent_speed / effective).min(speed_change * friction)
    } else {
        Vec3::ZERO
    };
    let change = normal * speed_change + jt;
    a.velocity = clamp_velocity(va - change * weight_a).to_array();
    b.velocity = clamp_velocity(vb + change * weight_b).to_array();
    if let Some(state) = &mut a.angular {
        state.velocity = (Vec3::from_array(state.velocity) - ra.cross(jt) * ia)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
    if let Some(state) = &mut b.angular {
        state.velocity = (Vec3::from_array(state.velocity) + rb.cross(jt) * ib)
            .clamp(
                Vec3::splat(-MAX_ANGULAR_SPEED),
                Vec3::splat(MAX_ANGULAR_SPEED),
            )
            .to_array();
    }
}

// All normals point from A toward B, so the existing impulse/correction
// convention remains identical for every shape pair.
fn contact(a: &Body3d, b: &Body3d) -> Option<(Vec3, f32)> {
    if a.oriented_box() || b.oriented_box() {
        return geometry::oriented_contact(a, b, 0.0).filter(|(_, depth)| *depth > 0.0);
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let delta = pb - pa;
    let ea = Vec3::from_array(a.half_extents);
    let eb = Vec3::from_array(b.half_extents);
    let overlap = ea + eb - delta.abs();
    if overlap.min_element() <= 0.0 {
        return None;
    }
    match (a.shape, b.shape) {
        (ColliderShape::Box, ColliderShape::Box) => {
            let axis = smallest_axis(overlap);
            Some((axis_normal(axis, delta[axis]), overlap[axis]))
        }
        (ColliderShape::Sphere, ColliderShape::Sphere) => {
            let radius = ea.x + eb.x;
            let d2 = delta.length_squared();
            if d2 >= radius * radius {
                return None;
            }
            let distance = d2.sqrt();
            let normal = if distance > 0.0 {
                delta / distance
            } else {
                Vec3::X
            };
            Some((normal, radius - distance))
        }
        (ColliderShape::Sphere, ColliderShape::Box) => sphere_box(pa - pb, ea.x, eb),
        (ColliderShape::Box, ColliderShape::Sphere) => {
            sphere_box(pb - pa, eb.x, ea).map(|(n, depth)| (-n, depth))
        }
        // Capsules and meshes take resolve_general.
        _ => None,
    }
}

fn smallest_axis(v: Vec3) -> usize {
    if v.x <= v.y && v.x <= v.z {
        0
    } else if v.y <= v.z {
        1
    } else {
        2
    }
}

fn axis_normal(axis: usize, side: f32) -> Vec3 {
    let mut normal = Vec3::ZERO;
    normal[axis] = if side < 0.0 { -1.0 } else { 1.0 };
    normal
}

/// Sphere center relative to box center. Outside: closest point on box.
/// Inside/on boundary: choose nearest escape face with stable axis tie-break.
fn sphere_box(center: Vec3, radius: f32, extents: Vec3) -> Option<(Vec3, f32)> {
    let toward_box = center.clamp(-extents, extents) - center;
    let d2 = toward_box.length_squared();
    if d2 >= radius * radius {
        return None;
    }
    if d2 > 0.0 {
        let distance = d2.sqrt();
        Some((toward_box / distance, radius - distance))
    } else {
        let faces = extents - center.abs();
        let axis = smallest_axis(faces);
        Some((-axis_normal(axis, center[axis]), radius + faces[axis]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terrain() -> (Body3d, Shapes) {
        // A 20 m slope-free grid of triangles, 2 m cells.
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for z in 0..=10 {
            for x in 0..=10 {
                vertices.push([x as f32 * 2.0 - 10.0, 0.0, z as f32 * 2.0 - 10.0]);
            }
        }
        for z in 0..10u32 {
            for x in 0..10u32 {
                let i = z * 11 + x;
                triangles.push([i, i + 11, i + 1]);
                triangles.push([i + 1, i + 11, i + 12]);
            }
        }
        let mut shapes = Shapes::default();
        shapes.insert(
            7,
            std::sync::Arc::new(shapes::TriMesh::new(vertices, triangles, true).unwrap()),
        );
        let mut ground = Body3d::fixed([0.0; 3], [10.0, 0.01, 10.0]);
        ground.shape = ColliderShape::Terrain;
        ground.mesh = 7;
        (ground, shapes)
    }

    #[test]
    fn capsules_spheres_and_boxes_land_on_meshes_and_rest() {
        let (ground, shapes) = terrain();
        let mut capsule = Body3d::dynamic([0.3, 3.0, 0.7], [0.4, 1.0, 0.4]);
        capsule.shape = ColliderShape::Capsule;
        let mut tumbling = Body3d::rotating_box([3.1, 2.0, -2.9], [0.5; 3]);
        tumbling.angular.as_mut().unwrap().velocity = [1.0, 0.0, 2.0];
        let ball = Body3d::rolling_sphere([-3.0, 1.5, 3.0], 0.5);
        let mut bodies = [ground, capsule, tumbling, ball];
        for _ in 0..240 {
            step_alone(&mut bodies, 1.0 / 60.0, &[], &mut [], &shapes);
        }
        assert!(
            (bodies[1].position[1] - 1.0).abs() < 0.03,
            "{:?}",
            bodies[1].position
        );
        assert!(bodies[1].velocity[1].abs() < 0.1);
        let cube = bodies[2].position[1];
        assert!((0.45..0.9).contains(&cube), "{cube}");
        assert!(
            (bodies[3].position[1] - 0.5).abs() < 0.03,
            "{:?}",
            bodies[3].position
        );
        // A capsule lying along X rests at its radius.
        let mut lying = Body3d::dynamic([0.0, 2.0, 0.0], [0.4, 1.0, 0.4]);
        lying.shape = ColliderShape::Capsule;
        lying.angular = Some(crate::AngularMotion {
            orientation: shapes::axis_rotation(0).to_array(),
            velocity: [0.0; 3],
        });
        lying.locks = crate::lock::ALL_ROTATION;
        let mut bodies = [ground, lying];
        for _ in 0..180 {
            step_alone(&mut bodies, 1.0 / 60.0, &[], &mut [], &shapes);
        }
        assert!(
            (bodies[1].position[1] - 0.4).abs() < 0.03,
            "{:?}",
            bodies[1].position
        );
        assert!(
            bodies[1]
                .orientation()
                .angle_between(shapes::axis_rotation(0))
                < 1e-4
        );
    }

    #[test]
    fn frozen_axes_stay_put() {
        let floor = Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]);
        let mut slider = Body3d::rotating_box([0.0, 2.0, 0.0], [0.5; 3]);
        slider.velocity = [3.0, 0.0, 2.0];
        slider.angular.as_mut().unwrap().velocity = [0.0, 4.0, 3.0];
        slider.locks = crate::lock::POSITION[0] | crate::lock::ROTATION[1];
        let mut bodies = [floor, slider];
        for _ in 0..120 {
            step(&mut bodies, 1.0 / 60.0);
        }
        assert_eq!(bodies[1].position[0], 0.0);
        assert!(bodies[1].position[2] > 0.5, "moves in Z");
        assert!(bodies[1].position[1] < 1.0, "falls");
        assert_eq!(bodies[1].angular.unwrap().velocity[1], 0.0);
    }

    #[test]
    fn contact_masks_require_both_bodies_to_opt_in() {
        let mut a = Body3d::fixed([0.0; 3], [0.5; 3]);
        let mut b = Body3d::dynamic([0.75, 0.0, 0.0], [0.5; 3]);
        a.collision = crate::CollisionFilter { layers: 1, mask: 2 };
        b.collision = crate::CollisionFilter { layers: 2, mask: 0 };
        let original = b;
        resolve(&mut a, &mut b);
        assert_eq!(b, original);
        b.collision.mask = 1;
        resolve(&mut a, &mut b);
        assert_eq!(b.position[0], 1.0);
    }

    #[test]
    fn ccd_ignores_masked_static_boxes() {
        let mut wall = Body3d::fixed([0.0; 3], [0.05, 2.0, 2.0]);
        wall.collision.layers = 2;
        let mut sphere = Body3d::dynamic_sphere([-1.0, 0.0, 0.0], 0.2);
        sphere.ccd = true;
        sphere.velocity = [120.0, 0.0, 0.0];
        sphere.collision.mask = 1;
        let mut pass = [wall, sphere];
        step(&mut pass, 1.0 / 60.0);
        assert!(pass[1].position[0] > 0.5);
        sphere.collision.mask = 2;
        let mut collide = [wall, sphere];
        step(&mut collide, 1.0 / 60.0);
        assert!(collide[1].position[0] < -0.2);
    }

    #[test]
    fn spherical_narrowphase_rejects_aabb_false_positives() {
        let a = Body3d::fixed_sphere([0.0; 3], 0.5);
        let b = Body3d::dynamic_sphere([0.9, 0.9, 0.0], 0.5);
        assert!(contact(&a, &b).is_none());
        let box_body = Body3d::fixed([0.0; 3], [0.5; 3]);
        assert!(contact(&box_body, &b).is_none());
        assert!(contact(&b, &box_body).is_none());
    }

    #[test]
    fn corner_normal_and_reversed_pair_agree() {
        let box_body = Body3d::fixed([0.0; 3], [0.5; 3]);
        let sphere = Body3d::dynamic_sphere([0.8, 0.8, 0.0], 0.5);
        let (normal, depth) = contact(&box_body, &sphere).unwrap();
        let (reverse, reversed_depth) = contact(&sphere, &box_body).unwrap();
        assert!((normal - Vec3::new(1.0, 1.0, 0.0).normalize()).length() < 1e-6);
        assert!((depth - (0.5 - 0.18f32.sqrt())).abs() < 1e-6);
        assert_eq!(normal, -reverse);
        assert_eq!(depth, reversed_depth);
    }

    #[test]
    fn very_heavy_rotating_sphere_contact_remains_finite() {
        let mut floor = Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]);
        let mut sphere = Body3d::rolling_sphere([0.0, 0.4, 0.0], 0.5);
        sphere.inverse_mass = f32::MIN_POSITIVE;
        sphere.velocity = [2.0, -100.0, 0.0];
        resolve(&mut floor, &mut sphere);
        assert!(sphere.validate().is_ok());
        assert_eq!(floor.velocity, [0.0; 3]);
    }

    #[test]
    fn coincident_and_embedded_centers_separate_finitely() {
        let mut a = Body3d::fixed_sphere([0.0; 3], 0.5);
        let mut b = Body3d::dynamic_sphere([0.0; 3], 0.5);
        resolve(&mut a, &mut b);
        assert_eq!(b.position, [1.0, 0.0, 0.0]);
        let mut box_body = Body3d::fixed([0.0; 3], [0.5, 1.0, 2.0]);
        b.position = [0.0; 3];
        resolve(&mut box_body, &mut b);
        assert_eq!(b.position, [1.0, 0.0, 0.0]);
        assert!(b.validate().is_ok());
    }
}
