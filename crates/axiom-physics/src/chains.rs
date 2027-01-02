//! What joints hold rigidly, solved for all joints that hang together at
//! once: a chain, a ragdoll. Joint after joint they would undo each other's
//! work, need many passes, and a swinging chain would win or lose speed by
//! what is left over.
//!
//! The pushes of the joints of one chain are the unknowns of a system of
//! equations. Joints that share no body have nothing to do with each other,
//! so that in the order of the chain only a narrow band of it is not zero,
//! and solving it costs little more than going over the joints once.
use crate::joint3d::{pair, side, twist_swing, Compiled, Motion};
use crate::passes::{Answers, Speeds, FIXED};
use crate::{joint3d, Body3d};
use glam::{Quat, Vec3};

/// Most times a chain is gone over: it is right after a few, as only the
/// turning within a step is not linear.
const PASSES: usize = 30;
/// Below this (m/s, and radians a second) nothing is left to correct.
const DONE: f32 = 1e-3;
/// How far (radians) a joint may turn in one go: what is quicker, like the end
/// of a whip, is gone through in several, or it would win speed from nothing.
const TURN: f32 = 0.1;
const MOST_PARTS: usize = 16;
/// A net of joints with more work than this in one system (multiplications)
/// is solved joint after joint.
const MOST_WORK: usize = 4_000_000;

/// One direction a joint holds.
struct Row {
    axis: Vec3,
    turning: bool,
    /// Which of the three axes of the joint it is of.
    index: usize,
}

struct Link {
    joint: usize,
    a: usize,
    b: Option<usize>,
    /// Where the speeds of both are in the passes over contacts.
    slots: (u32, u32),
    ra: Vec3,
    rb: Vec3,
    /// The centre of `b`, or the point in the world.
    middle_b: Vec3,
    frames: (Quat, Quat),
    /// How both answer to pushes, turned as they were.
    answers: [Answers; 2],
    /// Its rows among those of the system.
    from: usize,
    count: usize,
    pull: (Vec3, Vec3),
}

/// How a body answers to a push of a row: its speed, and its turning.
type Answer = (Vec3, Vec3);

/// Joints solved at once.
struct System {
    links: Vec<Link>,
    rows: Vec<Row>,
    /// Row by row from its first number that is not zero: factors of the
    /// elimination, and the size of each pivot (0: nothing moves).
    first: Vec<usize>,
    starts: Vec<usize>,
    numbers: Vec<f64>,
    pivots: Vec<f64>,
    wanted: Vec<f64>,
}

/// The joints that hang together.
pub(crate) struct Chain {
    systems: Vec<System>,
    /// Any body of it that moves.
    pub body: usize,
}

/// Which directions a joint holds still. A limit without any room is one.
pub(crate) fn locked(joint: &joint3d::Joint3d) -> ([bool; 3], [bool; 3]) {
    let hard = !joint.limit_spring.active();
    let none = |range: f32| hard && range <= 1e-6;
    let rooms = [
        joint.twist_high.abs().max(joint.twist_low.abs()),
        joint.swing_y,
        joint.swing_z,
    ];
    let linear = joint
        .linear
        .map(|motion| joint.distance.is_none() && motion == Motion::Locked);
    let angular = std::array::from_fn(|axis| match joint.angular[axis] {
        Motion::Locked => true,
        Motion::Limited => none(rooms[axis]),
        Motion::Free => false,
    });
    (linear, angular)
}

/// The joints that hang together, in the order to solve them in. Those that
/// hold nothing rigidly are left out, and those that sleep.
pub(crate) fn groups(joints: &[Compiled], bodies: &[Body3d]) -> Vec<Vec<usize>> {
    // The joints of each body that moves.
    let mut hung: Vec<(usize, usize)> = Vec::new();
    let mut wanted = vec![false; joints.len()];
    for (at, joint) in joints.iter().enumerate().filter(|(_, joint)| !joint.asleep) {
        let (linear, angular) = locked(joint.settings());
        if !linear.contains(&true) && !angular.contains(&true) {
            continue;
        }
        wanted[at] = true;
        let (a, b) = joint.ends();
        for body in [Some(a), b].into_iter().flatten() {
            if bodies[body].inverse_mass > 0.0 {
                hung.push((body, at));
            }
        }
    }
    hung.sort_unstable();
    let of = |body: usize| {
        let from = hung.partition_point(|(other, _)| *other < body);
        let to = hung.partition_point(|(other, _)| *other <= body);
        &hung[from..to]
    };
    let neighbours = |at: usize| {
        let (a, b) = joints[at].ends();
        let bodies = [Some(a), b].into_iter().flatten();
        bodies.flat_map(|body| of(body).iter().map(|(_, joint)| *joint))
    };
    let mut seen = vec![false; joints.len()];
    let walk = |start: usize, seen: &mut Vec<bool>| {
        let mut order = vec![start];
        seen[start] = true;
        let mut next = 0;
        while next < order.len() {
            for other in neighbours(order[next]) {
                if !std::mem::replace(&mut seen[other], true) {
                    order.push(other);
                }
            }
            next += 1;
        }
        order
    };
    let mut result = Vec::new();
    for start in 0..joints.len() {
        if !wanted[start] || seen[start] {
            continue;
        }
        // From one of its ends, so that joints that share a body are near
        // each other in the order.
        let order = walk(start, &mut seen);
        let end = *order.last().unwrap_or(&start);
        let mut again = seen.clone();
        order.iter().for_each(|at| again[*at] = false);
        let order = walk(end, &mut again);
        result.push(order);
    }
    result
}

impl Chain {
    /// One of [`groups`], with the bodies as they are now.
    pub(crate) fn new(group: &[usize], joints: &[Compiled], bodies: &[Body3d]) -> Self {
        let (a, b) = joints[group[0]].ends();
        let body = match b {
            Some(b) if bodies[a].inverse_mass == 0.0 => b,
            _ => a,
        };
        let systems = match System::new(group, joints, bodies) {
            Some(system) => vec![system],
            None => group
                .iter()
                .filter_map(|at| System::new(&[*at], joints, bodies))
                .collect(),
        };
        Self { systems, body }
    }

    fn members(&self) -> Vec<usize> {
        let mut own: Vec<usize> = self.bodies().collect();
        own.sort_unstable();
        own.dedup();
        own
    }

    /// Move the bodies to where the joints want them, all at once; their
    /// speeds stay. `integrate` moves a body by its speed.
    pub(crate) fn straighten(
        &mut self,
        bodies: &mut [Body3d],
        dt: f32,
        integrate: impl Fn(&mut Body3d, f32),
    ) -> Vec<usize> {
        let own = self.members();
        let speeds: Vec<_> = own
            .iter()
            .map(|at| {
                let body = &mut bodies[*at];
                let angular = body.angular.as_mut();
                let turning = angular.map(|angular| std::mem::take(&mut angular.velocity));
                (std::mem::take(&mut body.velocity), turning)
            })
            .collect();
        self.solve(bodies, dt);
        for (at, (velocity, turning)) in own.iter().zip(speeds) {
            let body = &mut bodies[*at];
            if body.inverse_mass > 0.0 {
                integrate(body, dt);
            }
            body.velocity = velocity;
            if let (Some(angular), Some(turning)) = (&mut body.angular, turning) {
                angular.velocity = turning;
            }
        }
        own
    }
    /// Change the speeds once so that the bodies are where the joints want
    /// them after `ahead` seconds (0: so that they do not leave each other
    /// now). Returns the largest change.
    pub(crate) fn pass(&mut self, bodies: &mut [Body3d], ahead: f32) -> f32 {
        let mut changed = 0.0f32;
        for system in &mut self.systems {
            changed = changed.max(system.pass(bodies, ahead));
        }
        changed
    }

    /// How many joints there are.
    pub(crate) fn size(&self) -> usize {
        self.systems.iter().map(|system| system.links.len()).sum()
    }

    pub(crate) fn place(&mut self, slots: &[u32]) {
        for link in self.systems.iter_mut().flat_map(|system| &mut system.links) {
            link.slots = (slots[link.a], link.b.map_or(FIXED, |b| slots[b]));
        }
    }

    /// [`Self::pass`] for now, among the passes over contacts.
    pub(crate) fn pass_speeds(&mut self, bodies: &mut impl Speeds) -> f32 {
        let systems = self.systems.iter_mut();
        systems.fold(0.0, |changed, system| {
            changed.max(system.pass_speeds(bodies))
        })
    }

    /// Until nothing is left to change.
    pub(crate) fn solve(&mut self, bodies: &mut [Body3d], ahead: f32) {
        for _ in 0..PASSES {
            if self.pass(bodies, ahead) < DONE {
                break;
            }
        }
    }

    /// The way of its bodies, which touch nothing, within `dt`: `integrate`
    /// moves a body by its speed. They are left where they were, with the
    /// speeds that take them where they are to be; returns them as they are
    /// there, when their speeds are others then.
    pub(crate) fn go(
        &mut self,
        joints: &mut [Compiled],
        bodies: &mut [Body3d],
        dt: f32,
        integrate: impl Fn(&mut Body3d, f32),
    ) -> Vec<(usize, Body3d, Body3d)> {
        let own = self.members();
        // Only what takes the joint along counts: a ball may spin around the
        // way to its joint as it likes.
        let quick = |at: usize, r: Vec3, stiff: bool| {
            let turning = bodies[at].angular.map(|angular| angular.velocity);
            let turning = Vec3::from_array(turning.unwrap_or_default());
            if stiff {
                turning.length()
            } else {
                turning.cross(r.normalize_or_zero()).length()
            }
        };
        let links = self.systems.iter().flat_map(|system| {
            let rows = &system.rows;
            system.links.iter().map(move |link| {
                let own = &rows[link.from..link.from + link.count];
                (link, own.iter().any(|row| row.turning))
            })
        });
        let quickest = links
            .map(|(link, stiff)| {
                let other = link.b.map_or(0.0, |b| quick(b, link.rb, stiff));
                quick(link.a, link.ra, stiff).max(other)
            })
            .fold(0.0, f32::max);
        let parts = ((quickest * dt / TURN).ceil() as usize).clamp(1, MOST_PARTS);
        let part = dt / parts as f32;
        let start: Vec<Body3d> = own.iter().map(|at| bodies[*at]).collect();
        for step in 0..parts {
            if step > 0 {
                for system in &mut self.systems {
                    let order: Vec<usize> = system.links.iter().map(|link| link.joint).collect();
                    if let Some(again) = System::new(&order, joints, bodies) {
                        *system = again;
                    }
                }
                self.solve(bodies, 0.0);
            }
            let before: Vec<Body3d> = own.iter().map(|at| bodies[*at]).collect();
            let energy = |bodies: &[Body3d]| own.iter().map(|at| bodies[*at].motion()).sum::<f32>();
            let had = energy(bodies);
            self.solve(bodies, part);
            if energy(bodies) > had * 1.05 + 1e-3 {
                // Too quick for its joints to be right at the end of the
                // way: they are right now.
                for (at, body) in own.iter().zip(&before) {
                    bodies[*at] = *body;
                }
                self.solve(bodies, 0.0);
            }
            self.tell(joints, dt);
            if parts > 1 {
                own.iter().for_each(|at| integrate(&mut bodies[*at], part));
            }
        }
        if parts == 1 {
            return Vec::new();
        }
        let mut arrived = Vec::with_capacity(own.len());
        for (at, start) in own.into_iter().zip(start) {
            let end = std::mem::replace(&mut bodies[at], start);
            if start.inverse_mass == 0.0 {
                continue;
            }
            let body = &mut bodies[at];
            let way = end.centre_of_mass() - start.centre_of_mass();
            body.velocity = (way / dt).to_array();
            if let Some(angular) = &mut body.angular {
                let turn = end.orientation() * start.orientation().conjugate();
                let turn = if turn.w < 0.0 { -turn } else { turn };
                angular.velocity = (turn.to_scaled_axis() / dt).to_array();
            }
            arrived.push((at, *body, end));
        }
        arrived
    }

    /// Tell the joints what they had to bear.
    pub(crate) fn tell(&self, joints: &mut [Compiled], dt: f32) {
        for link in self.systems.iter().flat_map(|system| &system.links) {
            let (push, twist) = link.pull;
            joints[link.joint].bore(push.length() * dt, twist.length() * dt);
        }
    }

    /// The bodies it holds.
    pub(crate) fn bodies(&self) -> impl Iterator<Item = usize> + '_ {
        let links = self.systems.iter().flat_map(|system| &system.links);
        links.flat_map(|link| [Some(link.a), link.b].into_iter().flatten())
    }
}

impl System {
    /// None when it would cost too much at once.
    fn new(order: &[usize], joints: &[Compiled], bodies: &[Body3d]) -> Option<Self> {
        let mut links: Vec<Link> = Vec::with_capacity(order.len());
        let mut rows = Vec::with_capacity(order.len() * 3);
        for &at in order {
            let joint = joints[at].settings();
            let (a, b) = joints[at].ends();
            let (own, other) = (&bodies[a], b.map(|b| &bodies[b]));
            let (wa, fa, pa) = side(Some(own), joint.anchor_a, joint.frame_a);
            let (wb, fb, pb) = side(other, joint.anchor_b, joint.frame_b);
            let from = rows.len();
            let (linear, angular) = locked(joint);
            // Where nothing is held from turning nobody asks for the ways.
            let ways = if angular == [true; 3] || angular == [false; 3] {
                Vec3::AXES
            } else {
                let relative = fa.conjugate() * fb;
                joint3d::ways(relative, twist_swing(relative).1)
            };
            for (held, turning) in [(linear, false), (angular, true)] {
                let axes = held
                    .into_iter()
                    .zip(if turning { ways } else { Vec3::AXES });
                rows.extend(axes.enumerate().filter(|(_, (held, _))| *held).map(
                    |(index, (_, axis))| Row {
                        index,
                        axis: fa * axis,
                        turning,
                    },
                ));
            }
            links.push(Link {
                joint: at,
                a,
                b,
                slots: (FIXED, FIXED),
                ra: wa - pa,
                rb: wb - pb,
                middle_b: pb,
                frames: (fa, fb),
                answers: Default::default(),
                from,
                count: rows.len() - from,
                pull: (Vec3::ZERO, Vec3::ZERO),
            });
        }
        // The first joint each one shares a body with.
        let mut firsts: Vec<(usize, usize)> = Vec::new();
        for (at, link) in links.iter().enumerate() {
            for body in [Some(link.a), link.b].into_iter().flatten() {
                if bodies[body].inverse_mass > 0.0 {
                    firsts.push((body, at));
                }
            }
        }
        firsts.sort_unstable();
        let earliest = |body: usize| {
            let at = firsts.partition_point(|(other, _)| *other < body);
            firsts
                .get(at)
                .filter(|(other, _)| *other == body)
                .map(|(_, at)| *at)
        };
        let mut first = Vec::with_capacity(rows.len());
        let mut starts = Vec::with_capacity(rows.len());
        let (mut size, mut work) = (0usize, 0usize);
        for (at, link) in links.iter().enumerate() {
            let ends = [Some(link.a), link.b].into_iter().flatten();
            let before = ends.filter_map(earliest).min().unwrap_or(at).min(at);
            for row in link.from..link.from + link.count {
                let from = links[before].from;
                first.push(from);
                starts.push(size);
                size += row - from + 1;
                work += (row - from) * (row - from);
            }
        }
        if work > MOST_WORK && order.len() > 1 {
            return None;
        }
        // Once for each body, though many joints may hang on it.
        let bodies_of = firsts.iter().enumerate().map(|(at, (body, _))| {
            if at > 0 && firsts[at - 1].0 == *body {
                Answers::default()
            } else {
                bodies[*body].answers()
            }
        });
        let known: Vec<Answers> = bodies_of.collect();
        for link in &mut links {
            let of = |body: Option<usize>| {
                let moves = body.filter(|body| bodies[*body].inverse_mass > 0.0);
                moves.map_or_else(Answers::default, |body| {
                    known[firsts.partition_point(|(other, _)| *other < body)]
                })
            };
            link.answers = [of(Some(link.a)), of(link.b)];
        }
        // How the bodies answer to a push along each row, with its sign.
        let answers: Vec<[Answer; 2]> = links
            .iter()
            .flat_map(|link| {
                rows[link.from..link.from + link.count].iter().map(|row| {
                    let answer = |body: &Answers, r: Vec3, sign: f32| {
                        let axis = row.axis * sign;
                        if row.turning {
                            return (Vec3::ZERO, body.turning * axis);
                        }
                        (axis * body.weight, body.turning * r.cross(axis))
                    };
                    [
                        answer(&link.answers[0], link.ra, -1.0),
                        answer(&link.answers[1], link.rb, 1.0),
                    ]
                })
            })
            .collect();
        let mut numbers = vec![0.0f64; size];
        for (at, link) in links.iter().enumerate() {
            let before = links.partition_point(|other| other.from < first[link.from]);
            for other in &links[before..=at] {
                // The ends of the one that are ends of the other as well.
                let ends = [(Some(link.a), link.ra, -1.0f32), (link.b, link.rb, 1.0)];
                let others = [Some(other.a), other.b];
                for (body, r, sign) in ends {
                    let Some(body) = body.filter(|body| bodies[*body].inverse_mass > 0.0) else {
                        continue;
                    };
                    for (end, _) in others
                        .iter()
                        .enumerate()
                        .filter(|(_, other)| **other == Some(body))
                    {
                        for row in link.from..link.from + link.count {
                            let Row { axis, turning, .. } = rows[row];
                            for column in other.from..(other.from + other.count).min(row + 1) {
                                let (moved, turned) = answers[column][end];
                                let speed = if turning {
                                    turned
                                } else {
                                    moved + turned.cross(r)
                                };
                                numbers[starts[row] + column - first[row]] +=
                                    f64::from(speed.dot(axis) * sign);
                            }
                        }
                    }
                }
            }
        }
        let count = rows.len();
        let mut system = Self {
            links,
            rows,
            first,
            starts,
            numbers,
            pivots: vec![0.0; count],
            wanted: vec![0.0; count],
        };
        system.eliminate();
        Some(system)
    }

    /// L·D·Lᵀ within the band. The matrix is symmetric and not negative;
    /// what nothing can move, or another joint holds already, is left out.
    fn eliminate(&mut self) {
        for row in 0..self.rows.len() {
            let (from, start) = (self.first[row], self.starts[row]);
            let whole = self.numbers[start + row - from];
            let (done, rest) = self.numbers.split_at_mut(start);
            let own = &mut rest[..=row - from];
            for column in from..row {
                let (other, begin) = (self.first[column], self.starts[column]);
                let both = from.max(other);
                let left = &own[both - from..column - from];
                let right = &done[begin + both - other..begin + column - other];
                let sum: f64 = left.iter().zip(right).map(|(l, r)| l * r).sum();
                own[column - from] -= sum;
            }
            // Until here the numbers are times the pivots.
            let mut size = whole;
            for column in from..row {
                let pivot = self.pivots[column];
                let number = &mut own[column - from];
                let factor = if pivot > 0.0 { *number / pivot } else { 0.0 };
                size -= factor * *number;
                *number = factor;
            }
            self.pivots[row] = if size > whole * 1e-7 && size > 1e-12 {
                size
            } else {
                0.0
            };
        }
    }

    /// Turn the wanted changes of speed into pushes.
    fn pushes(&mut self) {
        let count = self.rows.len();
        for row in 0..count {
            let (from, start) = (self.first[row], self.starts[row]);
            let own = &self.numbers[start..start + row - from];
            let sum: f64 = own
                .iter()
                .zip(&self.wanted[from..row])
                .map(|(l, w)| l * w)
                .sum();
            self.wanted[row] -= sum;
        }
        for row in 0..count {
            let pivot = self.pivots[row];
            self.wanted[row] = if pivot > 0.0 {
                self.wanted[row] / pivot
            } else {
                0.0
            };
        }
        for row in (0..count).rev() {
            let (from, start) = (self.first[row], self.starts[row]);
            let push = self.wanted[row];
            let own = &self.numbers[start..start + row - from];
            for (number, wanted) in own.iter().zip(&mut self.wanted[from..row]) {
                *wanted -= number * push;
            }
        }
    }

    fn pass_speeds(&mut self, bodies: &mut impl Speeds) -> f32 {
        let mut changed = 0.0f32;
        for link in &self.links {
            let (a, b) = (bodies.get(link.slots.0), bodies.get(link.slots.1));
            let moving = b.at(link.rb) - a.at(link.ra);
            let turning = b.turning - a.turning;
            for at in link.from..link.from + link.count {
                let row = &self.rows[at];
                let speed = match row.turning {
                    true => turning.dot(row.axis),
                    false => moving.dot(row.axis),
                };
                self.wanted[at] = -f64::from(speed);
                if self.pivots[at] > 0.0 {
                    changed = changed.max(speed.abs());
                }
            }
        }
        if changed == 0.0 {
            return 0.0;
        }
        self.pushes();
        for link in &mut self.links {
            let (mut push, mut twist) = (Vec3::ZERO, Vec3::ZERO);
            for at in link.from..link.from + link.count {
                let row = &self.rows[at];
                let sum = if row.turning { &mut twist } else { &mut push };
                *sum += row.axis * self.wanted[at] as f32;
            }
            let ends = [(link.slots.0, link.ra, -1.0), (link.slots.1, link.rb, 1.0)];
            for ((slot, r, sign), answers) in ends.into_iter().zip(&link.answers) {
                let mut motion = bodies.get(slot);
                motion.velocity += push * sign * answers.weight;
                motion.turning += answers.turning * ((r.cross(push) + twist) * sign);
                bodies.put(slot, motion);
            }
            link.pull.0 += push;
            link.pull.1 += twist;
        }
        // Only when all have theirs: what one has too much is taken from
        // both, and none of them is stopped in the air.
        for link in &self.links {
            let (a, b) = link.slots;
            let [own, its] = &link.answers;
            let (one, other) = joint3d::limit_motions((bodies.get(a), own), (bodies.get(b), its));
            bodies.put(a, one);
            bodies.put(b, other);
        }
        changed
    }

    fn pass(&mut self, bodies: &mut [Body3d], ahead: f32) -> f32 {
        let speeds = |body: Option<&Body3d>| {
            body.map_or((Vec3::ZERO, Vec3::ZERO), |body| {
                let turning = body
                    .angular
                    .map(|angular| Vec3::from_array(angular.velocity));
                (Vec3::from_array(body.velocity), turning.unwrap_or_default())
            })
        };
        let mut changed = 0.0f32;
        for link in &self.links {
            let (a, b) = (&bodies[link.a], link.b.map(|b| &bodies[b]));
            let ((va, ta), (vb, tb)) = (speeds(Some(a)), speeds(b));
            let (moving, turning, bent) = if ahead > 0.0 {
                let (qa, qb) = (
                    Quat::from_scaled_axis(ta * ahead),
                    Quat::from_scaled_axis(tb * ahead),
                );
                let apart = link.middle_b - a.centre_of_mass();
                let gap = apart + (vb - va) * ahead + qb * link.rb - qa * link.ra;
                let rows = &self.rows[link.from..link.from + link.count];
                let bent = rows.iter().any(|row| row.turning).then(|| {
                    let (fa, fb) = link.frames;
                    let (twist, swing) = twist_swing((qa * fa).conjugate() * (qb * fb));
                    Vec3::new(twist, swing.y, swing.z) / ahead
                });
                (gap / ahead, Vec3::ZERO, bent)
            } else {
                (
                    vb + tb.cross(link.rb) - va - ta.cross(link.ra),
                    tb - ta,
                    None,
                )
            };
            for at in link.from..link.from + link.count {
                let row = &self.rows[at];
                let speed = match (row.turning, bent) {
                    (true, Some(bent)) => bent[row.index],
                    (true, None) => turning.dot(row.axis),
                    (false, _) => moving.dot(row.axis),
                };
                self.wanted[at] = -f64::from(speed);
                if self.pivots[at] > 0.0 {
                    changed = changed.max(speed.abs());
                }
            }
        }
        if changed == 0.0 {
            return 0.0;
        }
        self.pushes();
        for link in &mut self.links {
            let (mut push, mut twist) = (Vec3::ZERO, Vec3::ZERO);
            for at in link.from..link.from + link.count {
                let row = &self.rows[at];
                let sum = if row.turning { &mut twist } else { &mut push };
                *sum += row.axis * self.wanted[at] as f32;
            }
            let give = |body: &mut Body3d, own: &Answers, r: Vec3, push: Vec3, twist: Vec3| {
                let moved = push * own.weight;
                body.velocity = (Vec3::from_array(body.velocity) + moved).to_array();
                let turned = own.turning * (r.cross(push) + twist);
                if let Some(angular) = &mut body.angular {
                    angular.velocity = (Vec3::from_array(angular.velocity) + turned).to_array();
                }
            };
            let (a, b) = pair(bodies, link.a, link.b);
            give(a, &link.answers[0], link.ra, -push, -twist);
            if let Some(b) = b {
                give(b, &link.answers[1], link.rb, push, twist);
            }
            link.pull.0 += push;
            link.pull.1 += twist;
        }
        // Only when all have theirs: what one has too much is taken from
        // both, and none of them is stopped in the air.
        for link in &self.links {
            let (a, b) = pair(bodies, link.a, link.b);
            joint3d::limit_speeds(a, b);
        }
        changed
    }
}
