//! Pairs from the index of bodies and sequential contact impulses.
use crate::geometry;
use crate::index::{BodyIndex, Bounds};
use crate::joints::Constraint;
use crate::parts::{self, Links};
use crate::shapes::{self, Shapes};
use crate::{
    ccd, joint3d, Body3d, ColliderShape, ASLEEP, GRAVITY, MAX_ANGULAR_SPEED, MAX_POSITION,
    MAX_SPEED,
};
use glam::{Mat3, Quat, Vec2, Vec3};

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
    step_full(bodies, dt, distance, joints, Vec::new(), shapes, &mut index);
}

/// One fixed step: velocities (gravity, drag, joint drives), positions,
/// then iterations of joints and contacts.
pub(crate) fn step_full(
    bodies: &mut [Body3d],
    dt: f32,
    distance: &[Constraint],
    joints: &mut [joint3d::Compiled],
    parts: Vec<parts::Compiled>,
    shapes: &Shapes,
    index: &mut BodyIndex,
) {
    let links = Links::new(parts, bodies.len());
    links.weigh(bodies);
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
    let dynamic: Vec<usize> = index
        .movers
        .iter()
        .copied()
        .filter(|at| bodies[*at].inverse_mass > 0.0)
        .collect();
    let mut pairs = Pairs::new(bodies.len(), &dynamic, &links, &carried);
    let turning = !joints.is_empty() || !links.is_empty();
    let mut jointed = vec![false; if turning { bodies.len() } else { 0 }];
    joint3d::mark_jointed(joints, &mut jointed);
    for owner in links.owners() {
        jointed[owner] = true;
    }
    let ignored = joint3d::ignored_pairs(joints);
    for &at in &dynamic {
        let body = &mut bodies[at];
        let moving = body.velocity != [0.0; 3]
            || body
                .angular
                .is_some_and(|angular| angular.velocity != [0.0; 3]);
        if body.rest >= ASLEEP && moving {
            // Somebody pushed it since it fell asleep.
            body.rest = 0;
        }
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
    for joint in joints.iter_mut() {
        joint.drive(bodies, dt);
    }
    let mut scratch = Vec::new();
    pairs.refresh(bodies, index);
    if !dynamic.is_empty() && (!shapes.is_empty() || bodies.iter().any(Body3d::oriented_box)) {
        pairs.sort(bodies, &index.extents, CONTACT_GAP);
        settle(
            bodies,
            (&pairs.sorted, &index.extents),
            &links,
            (joints, &ignored, &jointed),
            shapes,
            dt,
            &mut scratch,
        );
    }
    let mut near = Vec::new();
    for &at in &dynamic {
        let mut body = bodies[at];
        if body.ccd {
            sweep_body(&mut body, (bodies, index), &mut near, dt);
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

    for (index, position, turn) in carried {
        bodies[index].position = position;
        if let (Some(angular), Some(turn)) = (&mut bodies[index].angular, turn) {
            angular.orientation = turn;
        }
    }

    // Sorted anew each solver iteration because positional correction can
    // change the candidate intervals.
    for _ in 0..ITERATIONS {
        for joint in distance {
            joint.solve(bodies);
        }
        for _ in 0..JOINT_PASSES {
            for joint in joints.iter_mut() {
                joint.solve(bodies, dt);
            }
        }
        links.pose(bodies);
        pairs.refresh(bodies, index);
        pairs.sort(bodies, &index.extents, 0.0);
        for &(.., a, b) in &pairs.sorted {
            let (left, right) = if a < b { (a, b) } else { (b, a) };
            let owners = (links.owner(left), links.owner(right));
            if owners.0 == owners.1 {
                continue;
            }
            let pair = (owners.0.min(owners.1), owners.0.max(owners.1));
            if !ignored.is_empty() && ignored.binary_search(&pair).is_ok() {
                continue;
            }
            if owners != (left, right) {
                links.resolve(bodies, (left, right), shapes, &mut scratch);
                continue;
            }
            if !close(bodies, &index.extents, left, right, 0.0) {
                continue;
            }
            let (before, after) = bodies.split_at_mut(right);
            if shapes::general(&before[left], &after[0]) {
                resolve_general(&mut before[left], &mut after[0], shapes, &mut scratch);
            } else {
                resolve(&mut before[left], &mut after[0]);
            }
        }
    }

    for &at in &dynamic {
        let body = &mut bodies[at];
        keep_in_bounds(body);
        body.limit_speed();
        if body.shape == ColliderShape::Sphere && !jointed.get(at).copied().unwrap_or(false) {
            integrate_rotation(body, dt);
        }
    }
    links.pose(bodies);
    // The index leaves the step knowing where everything is.
    for &at in &pairs.moving {
        index.follow(at, &bodies[at], 0.0);
    }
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
    /// Whether a body left its box in this refresh.
    left: Vec<bool>,
    /// Those near enough along X: the left ends of both and the bodies, by
    /// these. Contacts are answered in this order.
    sorted: Vec<Near>,
    begun: bool,
}

impl Pairs {
    fn new<T>(
        count: usize,
        dynamic: &[usize],
        links: &Links,
        carried: &[(usize, T, Turn)],
    ) -> Self {
        let mut counts = vec![false; count];
        let mut moving = Vec::with_capacity(dynamic.len() + carried.len());
        for at in dynamic.iter().copied().chain(links.bodies()) {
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
            left: vec![false; count],
            sorted: Vec::new(),
            begun: false,
        }
    }

    /// Take in where the bodies are now.
    fn refresh(&mut self, bodies: &[Body3d], index: &mut BodyIndex) {
        let mut gone = Vec::new();
        for &at in &self.moving {
            // `close` lets this much through.
            if index.follow(at, &bodies[at], CONTACT_GAP + 2e-3) || !self.begun {
                self.left[at] = true;
                gone.push(at);
            }
        }
        self.begun = true;
        if gone.is_empty() {
            return;
        }
        let Self {
            met, left, counts, ..
        } = self;
        met.retain(|(a, b)| !left[*a as usize] && !left[*b as usize]);
        for &at in &gone {
            let Some(room) = index.room(at) else {
                continue;
            };
            index.each(&room, |other| {
                // Of two that left, the pair is found from both.
                let twice = left[other] && other <= at;
                if other != at && !twice && (counts[at] || counts[other]) {
                    met.push((at as u32, other as u32));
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
        self.sorted.extend(self.met.iter().filter_map(|&(a, b)| {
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
            (min_b <= max_a + gap).then_some((min_a, min_b, a, b))
        }));
        self.sorted.sort_unstable_by(|x, y| {
            let first = x.0.total_cmp(&y.0).then(x.2.cmp(&y.2));
            first.then(x.1.total_cmp(&y.1)).then(x.3.cmp(&y.3))
        });
    }
}

type Turn = Option<[f32; 4]>;

/// The left ends of two bodies along X, and their dense indices.
type Near = (f32, f32, usize, usize);

/// Pairs with a capsule or a static mesh: each contact moves the bodies
/// apart (by inverse mass) and exchanges an impulse at its point. A mesh
/// gives one contact per touching triangle, each found at the current
/// positions so neighbouring coplanar triangles do not push twice.
fn resolve_general(a: &mut Body3d, b: &mut Body3d, shapes: &Shapes, scratch: &mut Vec<u32>) {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return;
    }
    let a_mesh = shapes::is_mesh(a.shape);
    if a_mesh || shapes::is_mesh(b.shape) {
        let (shape, mesh_body) = if a_mesh { (b, &*a) } else { (a, &*b) };
        let Some(mesh) = shapes.get(mesh_body.mesh) else {
            return;
        };
        let mut fixed = *mesh_body;
        shapes::mesh_candidates(shape, mesh_body, mesh, 0.0, scratch);
        for &triangle in scratch.iter() {
            let Some(contact) =
                shapes::mesh_triangle_contact(shape, mesh_body, mesh, triangle, 0.0)
            else {
                continue;
            };
            if contact.depth <= 0.0 {
                continue;
            }
            // Normal from the mesh toward the shape: the mesh is "a".
            if shape.shape == ColliderShape::Box {
                // Its speed is solved in `settle`.
                move_apart(
                    &mut fixed,
                    shape,
                    contact.normal * contact.depth,
                    shape.inverse_mass,
                );
            } else {
                apply_contact(&mut fixed, shape, contact, shape.inverse_mass);
            }
        }
        return;
    }
    if let Some(contact) = shapes::contact(a, b, shapes, 0.0) {
        if contact.depth > 0.0 {
            apply_contact(a, b, contact, mass);
        }
    }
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

fn integrate_rotation(body: &mut Body3d, dt: f32) {
    if let Some(angular) = body.angular {
        let delta = Quat::from_scaled_axis(Vec3::from_array(angular.velocity) * dt);
        body.turn_to(delta * Quat::from_array(angular.orientation));
    }
}

fn resolve(a: &mut Body3d, b: &mut Body3d) {
    let mass = a.inverse_mass + b.inverse_mass;
    if mass == 0.0 || a.trigger || b.trigger || !a.collision.allows(b.collision) {
        return;
    }
    let pa = Vec3::from_array(a.position);
    let pb = Vec3::from_array(b.position);
    let Some((normal, depth)) = contact(a, b) else {
        return;
    };
    if a.oriented_box() || b.oriented_box() {
        if a.shape == ColliderShape::Box && b.shape == ColliderShape::Box {
            // Their speeds are solved in `settle`.
            move_apart(a, b, normal * depth, mass);
        } else {
            let point = geometry::contact_point(a, b, normal, depth);
            let contact = shapes::Contact {
                normal,
                depth,
                point,
            };
            apply_contact(a, b, contact, mass);
        }
        return;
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
        return;
    }
    let weight_a = a.inverse_mass / mass;
    let weight_b = b.inverse_mass / mass;
    let correction = normal * depth;
    a.position = (pa - correction * weight_a * a.linear_mask()).to_array();
    b.position = (pb + correction * weight_b * b.linear_mask()).to_array();

    resolve_velocity(a, b, normal, mass);
    a.enforce_locks();
    b.enforce_locks();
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
    /// Speed along the normal wanted at the point, at least.
    target: f32,
    effective: f32,
    /// How a push of 1 along the normal turns the bodies.
    turn_a: Vec3,
    turn_b: Vec3,
    normal: f32,
    tangent: Vec3,
}

/// The speeds of a body while its contacts are solved.
#[derive(Clone, Copy)]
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

/// How a body with this share of the weight answers to a torque.
fn inertia(body: &Body3d, weight: f32) -> Mat3 {
    Mat3::from_cols_array_2d(&Vec3::AXES.map(|axis| body.angular_response(axis, weight).to_array()))
}

/// The points where two bodies touch, with what pushes them there.
struct Touching {
    pushes: [Push; geometry::MAX_POINTS],
    count: usize,
    normal: Vec3,
    wa: f32,
    wb: f32,
    inertia_a: Mat3,
    inertia_b: Mat3,
    friction: f32,
}

impl Touching {
    fn new(
        a: &Body3d,
        b: &Body3d,
        normal: Vec3,
        points: &[(Vec3, f32)],
        mass: f32,
        dt: f32,
    ) -> Self {
        let (wa, wb) = (a.inverse_mass / mass, b.inverse_mass / mass);
        let (pa, pb) = (a.centre_of_mass(), b.centre_of_mass());
        let restitution = a.restitution.min(b.restitution);
        let (inertia_a, inertia_b) = (inertia(a, wa), inertia(b, wb));
        let mut pushes = [Push::default(); geometry::MAX_POINTS];
        for (push, &(point, deep)) in pushes.iter_mut().zip(points) {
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
            let turn_a = inertia_a * ra.cross(normal);
            let turn_b = inertia_b * rb.cross(normal);
            *push = Push {
                ra,
                rb,
                target,
                effective: 1.0
                    + turn_a.cross(ra).dot(normal).max(0.0)
                    + turn_b.cross(rb).dot(normal).max(0.0),
                turn_a,
                turn_b,
                ..Default::default()
            };
        }
        Self {
            pushes,
            count: points.len().min(geometry::MAX_POINTS),
            normal,
            wa,
            wb,
            inertia_a,
            inertia_b,
            friction: (a.friction * b.friction).sqrt(),
        }
    }

    /// How a weight at `centre` (X and Z) is shared by the points, so that it
    /// turns nothing: 1 in all, nothing below 0. `origin` is the place of
    /// the first body.
    fn shares(&self, origin: Vec3, centre: Vec3) -> [f32; geometry::MAX_POINTS] {
        let points = &self.pushes[..self.count];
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
        &mut self,
        a: &mut Body3d,
        b: &mut Body3d,
        shares: &[f32; geometry::MAX_POINTS],
        push: f32,
        mass: f32,
    ) -> Vec3 {
        let origin = a.centre_of_mass();
        let mut sum = Vec3::ZERO;
        for (point, share) in self.pushes[..self.count].iter_mut().zip(shares) {
            point.normal = push * share * mass;
            apply_change(a, point.ra, -self.normal * point.normal, self.wa);
            apply_change(b, point.rb, self.normal * point.normal, self.wb);
            let place = origin + point.ra;
            sum += Vec3::new(place.x, 1.0, place.z) * (push * share);
        }
        sum
    }

    /// Correct the push at every point once; returns the largest change.
    fn pass(&mut self, a: &mut Motion, b: &mut Motion) -> f32 {
        let (normal, wa, wb) = (self.normal, self.wa, self.wb);
        let mut changed = 0.0f32;
        for push in &mut self.pushes[..self.count] {
            let speed = (b.at(push.rb) - a.at(push.ra)).dot(normal);
            let change = (push.target - speed) / push.effective;
            let total = (push.normal + change).max(0.0);
            let change = total - push.normal;
            if change != 0.0 {
                push.normal = total;
                changed = changed.max(change.abs());
                a.velocity -= normal * (change * wa);
                a.turning -= push.turn_a * change;
                b.velocity += normal * (change * wb);
                b.turning += push.turn_b * change;
            }
            // Friction, within what the point carries now.
            if push.normal == 0.0 && push.tangent == Vec3::ZERO {
                continue;
            }
            let relative = b.at(push.rb) - a.at(push.ra);
            let slip = relative - normal * relative.dot(normal);
            let speed = slip.length();
            let along = if speed > 1e-6 {
                slip / speed
            } else {
                Vec3::ZERO
            };
            let effect = |offset: Vec3, inertia: &Mat3| {
                let turn = *inertia * offset.cross(along);
                turn.cross(offset).dot(along).max(0.0)
            };
            let effective =
                1.0 + effect(push.ra, &self.inertia_a) + effect(push.rb, &self.inertia_b);
            let total =
                (push.tangent - slip / effective).clamp_length_max(push.normal * self.friction);
            let change = total - push.tangent;
            push.tangent = total;
            changed = changed.max(change.length());
            a.velocity -= change * wa;
            a.turning -= self.inertia_a * push.ra.cross(change);
            b.velocity += change * wb;
            b.turning += self.inertia_b * push.rb.cross(change);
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
fn share_weight(bodies: &mut [Body3d], piles: &mut [(f32, usize, usize, Touching)], dt: f32) {
    let mut supports = vec![0u32; bodies.len()];
    for (_, first, second, touching) in piles.iter() {
        if let Some((upper, _)) = stands(*first, *second, touching.normal) {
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
    for (_, first, second, touching) in piles.iter_mut().rev() {
        let Some((upper, lower)) = stands(*first, *second, touching.normal) else {
            continue;
        };
        let part = load[upper] / supports[upper] as f32;
        if part.y <= 0.0 {
            continue;
        }
        let (mut a, mut b) = (bodies[*first], bodies[*second]);
        let shares = touching.shares(a.centre_of_mass(), part / part.y);
        let mass = a.inverse_mass + b.inverse_mass;
        load[lower] += touching.start(&mut a, &mut b, &shares, part.y, mass);
        (bodies[*first], bodies[*second]) = (a, b);
    }
}

/// A lying box slower than this (m/s, and radians a second) rests. What is
/// left of its speed then is an error of the passes, and would let stacks
/// creep apart in a minute.
const REST_SPEED: f32 = 0.02;

/// Most passes over the contacts of turning boxes in a step.
const SETTLE_PASSES: usize = 40;

/// Contacts by the bodies they are of: what does not touch each other is
/// settled by itself, and need not wait for the worst.
struct Heaps {
    /// The heap of each contact.
    of: Vec<u32>,
    changed: Vec<f32>,
    done: Vec<bool>,
}

impl Heaps {
    fn new(piles: &[(f32, usize, usize, Touching)], bodies: &[Body3d], one: bool) -> Self {
        if one {
            // Joints tie bodies together that do not touch.
            return Self {
                of: vec![0; piles.len()],
                changed: vec![0.0],
                done: vec![false],
            };
        }
        fn root(above: &mut [u32], mut at: u32) -> u32 {
            while above[at as usize] != at {
                above[at as usize] = above[above[at as usize] as usize];
                at = above[at as usize];
            }
            at
        }
        let mut above: Vec<u32> = (0..bodies.len() as u32).collect();
        // Fixed bodies pass nothing on.
        let moves = |at: usize| bodies[at].inverse_mass > 0.0;
        for (_, first, second, _) in piles {
            if moves(*first) && moves(*second) {
                let a = root(&mut above, *first as u32);
                let b = root(&mut above, *second as u32);
                above[a.max(b) as usize] = a.min(b);
            }
        }
        let mut names = vec![u32::MAX; bodies.len()];
        let mut count = 0;
        let of = piles.iter().map(|(_, first, second, _)| {
            let body = if moves(*first) { *first } else { *second };
            let name = &mut names[root(&mut above, body as u32) as usize];
            if *name == u32::MAX {
                *name = count;
                count += 1;
            }
            *name
        });
        let of: Vec<u32> = of.collect();
        Self {
            of,
            changed: vec![0.0; count as usize],
            done: vec![false; count as usize],
        }
    }

    /// Mark what changed little in this pass; whether that is all.
    fn settled(&mut self) -> bool {
        for (done, changed) in self.done.iter_mut().zip(&self.changed) {
            *done |= *changed < 1e-4;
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
    bodies: &mut [Body3d],
    (pairs, extents): (&[Near], &[Vec3]),
    links: &Links,
    (joints, ignored, jointed): (&[joint3d::Compiled], &[(usize, usize)], &[bool]),
    shapes: &Shapes,
    dt: f32,
    scratch: &mut Vec<u32>,
) {
    let mut piles: Vec<(f32, usize, usize, Touching)> = Vec::new();
    for &(.., a, b) in pairs {
        if !close(bodies, extents, a, b, CONTACT_GAP) {
            continue;
        }
        let (left, right) = (a.min(b), a.max(b));
        let (first, second) = (links.owner(left), links.owner(right));
        let (own_a, own_b) = (&bodies[left], &bodies[right]);
        let solid = |body: &Body3d| body.shape == ColliderShape::Box || shapes::is_mesh(body.shape);
        // Round bodies that do not turn: only what holds them on a slope.
        let upright = |body: &Body3d| {
            !solid(body)
                && body.inverse_mass > 0.0
                && !body.ccd
                && (body.angular.is_none() || body.angular_mask() == Vec3::ZERO)
        };
        let round = (upright(own_a) && solid(own_b)) || (upright(own_b) && solid(own_a));
        if first == second
            || !(round || solid(own_a) && solid(own_b))
            || !(round
                || own_a.oriented_box()
                || own_b.oriented_box()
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
        (body_a.friction, body_b.friction) = (own_a.friction, own_b.friction);
        (body_a.restitution, body_b.restitution) = (own_a.restitution, own_b.restitution);
        let mut keep = |normal: Vec3, points: &[(Vec3, f32)]| {
            let touching = Touching::new(&body_a, &body_b, normal, points, mass, dt);
            let height = points.iter().map(|(point, _)| point.y).sum::<f32>();
            piles.push((height / points.len() as f32, first, second, touching));
        };
        let mesh_a = shapes::is_mesh(own_a.shape);
        if round {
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
                let Some(contact) =
                    shapes::mesh_triangle_contact(shape, mesh_body, mesh, triangle, CONTACT_GAP)
                else {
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
                    CONTACT_GAP,
                    &mut planes[at].points,
                );
            }
            drop_edges(&mut planes);
            for mut plane in planes {
                outermost(plane.normal, &mut plane.points);
                keep(plane.normal * sign, &plane.points);
            }
        } else if let Some((normal, depth)) = geometry::oriented_contact(own_a, own_b, CONTACT_GAP)
        {
            let manifold = geometry::box_manifold(own_a, own_b, normal, depth, CONTACT_GAP);
            keep(normal, manifold.points());
        }
    }
    if piles.is_empty() && joints.is_empty() {
        return;
    }
    // Up from the ground, then down from the top, and again.
    piles.sort_by(|a, b| a.0.total_cmp(&b.0));
    let count = piles.len();
    share_weight(bodies, &mut piles, dt);
    // Joints of bodies that touch something are part of the pile: solved
    // after it, they would push the bodies back into each other.
    let mut touched = vec![false; if joints.is_empty() { 0 } else { bodies.len() }];
    if !joints.is_empty() {
        for (_, first, second, _) in &piles {
            touched[*first] = true;
            touched[*second] = true;
        }
    }
    let mut holds = joint3d::holds(joints, bodies, &mut touched, dt);
    let mut heaps = Heaps::new(&piles, bodies, !holds.is_empty());
    for pass in 0..SETTLE_PASSES {
        heaps.changed.fill(0.0);
        for step in 0..count {
            let at = if pass % 2 == 0 {
                step
            } else {
                count - 1 - step
            };
            let heap = heaps.of[at] as usize;
            if heaps.done[heap] {
                continue;
            }
            let (_, first, second, touching) = &mut piles[at];
            let (mut a, mut b) = (Motion::of(&bodies[*first]), Motion::of(&bodies[*second]));
            let changed = touching.pass(&mut a, &mut b);
            heaps.changed[heap] = heaps.changed[heap].max(changed);
            if changed > 0.0 {
                a.give(&mut bodies[*first]);
                b.give(&mut bodies[*second]);
            }
        }
        for hold in &mut holds {
            heaps.changed[0] = heaps.changed[0].max(hold.pass(bodies));
        }
        if heaps.settled() {
            break;
        }
    }
    for (_, first, second, touching) in &piles {
        bodies[*first].enforce_locks();
        bodies[*second].enforce_locks();
        let Some((upper, _)) = stands(*first, *second, touching.normal) else {
            continue;
        };
        let body = &mut bodies[upper];
        let slow = |speed: [f32; 3]| Vec3::from_array(speed).length() < REST_SPEED;
        if !slow(body.velocity)
            || body.angular.is_some_and(|angular| !slow(angular.velocity))
            || jointed.get(upper).copied().unwrap_or(false)
        {
            body.rest = 0;
        } else {
            body.rest = (body.rest + 1).min(ASLEEP);
        }
        if body.rest >= ASLEEP {
            body.velocity = [0.0; 3];
            if let Some(angular) = &mut body.angular {
                angular.velocity = [0.0; 3];
            }
        }
    }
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
fn outermost(normal: Vec3, points: &mut Vec<(Vec3, f32)>) {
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
        a.restitution.min(b.restitution)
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
        let friction = (a.friction * b.friction).sqrt();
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
        a.restitution.min(b.restitution)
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
    let friction = (a.friction * b.friction).sqrt();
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
    let friction = (a.friction * b.friction).sqrt();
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
