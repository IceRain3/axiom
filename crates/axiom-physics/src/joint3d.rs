//! A general joint between a body and another body or the world: each of
//! the three linear and three angular axes of its frame is locked, limited
//! or free, with drives (springs, dampers, motors), a distance range (a
//! spring joint) and break limits. Fixed, hinge, spring, character and
//! configurable joints and articulation links are all set up from it.
//!
//! Locked and limited axes are corrected at the position level inside the
//! solver iterations (XPBD-style, with the velocity updated to match);
//! springs, dampers and motors act at the velocity level before
//! integration with an implicit spring-damper, so stiff settings stay
//! stable. This is an iterative solver: long chains and heavy mass ratios
//! keep some error.
use crate::{Body3d, BODY_COMPONENT};
use axiom_core::{Error, Result};
use axiom_runtime::{Column, World};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const JOINT_COMPONENT: &str = "joint3d";
pub const MAX_JOINTS: usize = 1024;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    Locked,
    Limited,
    Free,
}

/// A spring toward a target and a damper toward a target velocity, with a
/// force (or torque) limit. Zero spring and damper switch the drive off.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Drive {
    pub spring: f32,
    pub damper: f32,
    pub max_force: f32,
}

impl Default for Drive {
    fn default() -> Self {
        Self {
            spring: 0.0,
            damper: 0.0,
            max_force: 1e9,
        }
    }
}

impl Drive {
    fn active(&self) -> bool {
        self.spring > 0.0 || self.damper > 0.0
    }

    fn validate(&self) -> Result<()> {
        if !(0.0..=1e9).contains(&self.spring)
            || !(0.0..=1e9).contains(&self.damper)
            || !(0.0..=1e12).contains(&self.max_force)
        {
            return Err(Error("invalid joint drive".into()));
        }
        Ok(())
    }
}

/// The anchors are kept between `min` and `max` apart by a spring (Spring
/// Joint); `spring` 0 keeps the range as a hard limit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DistanceRange {
    pub min: f32,
    pub max: f32,
    pub spring: f32,
    pub damper: f32,
}

impl Default for DistanceRange {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 0.0,
            spring: 10.0,
            damper: 0.2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Joint3d {
    /// The joint's own body.
    pub a: u32,
    /// The connected body, 0 for a fixed point in the world.
    pub b: u32,
    /// Anchor in `a`'s body frame and in `b`'s (a world point for 0).
    pub anchor_a: [f32; 3],
    pub anchor_b: [f32; 3],
    /// Joint axes (X primary, Y secondary) in each body frame.
    pub frame_a: [f32; 4],
    pub frame_b: [f32; 4],
    pub linear: [Motion; 3],
    pub angular: [Motion; 3],
    /// Radius of the limited linear axes together.
    pub linear_limit: f32,
    /// Twist range around X and swing limits around Y and Z, radians.
    pub twist_low: f32,
    pub twist_high: f32,
    pub swing_y: f32,
    pub swing_z: f32,
    /// A spring holding soft limits (0: hard limits).
    pub limit_spring: Drive,
    /// Linear drive toward `target_position` / `target_velocity` (joint
    /// frame) and angular drive toward `target_rotation` /
    /// `target_angular_velocity` (relative rotation in the joint frame).
    pub linear_drive: Drive,
    pub target_position: [f32; 3],
    pub target_velocity: [f32; 3],
    pub angular_drive: Drive,
    pub target_rotation: [f32; 4],
    pub target_angular_velocity: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance: Option<DistanceRange>,
    /// Force and torque that break the joint (none: unbreakable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_force: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_torque: Option<f32>,
    /// Let the two bodies collide with each other.
    pub collide: bool,
    pub broken: bool,
    /// Last tick's force and torque on the joint (read-only feedback).
    pub force: f32,
    pub torque: f32,
}

impl Default for Joint3d {
    fn default() -> Self {
        Self {
            a: 0,
            b: 0,
            anchor_a: [0.0; 3],
            anchor_b: [0.0; 3],
            frame_a: Quat::IDENTITY.to_array(),
            frame_b: Quat::IDENTITY.to_array(),
            linear: [Motion::Locked; 3],
            angular: [Motion::Locked; 3],
            linear_limit: 0.0,
            twist_low: 0.0,
            twist_high: 0.0,
            swing_y: 0.0,
            swing_z: 0.0,
            limit_spring: Drive::default(),
            linear_drive: Drive::default(),
            target_position: [0.0; 3],
            target_velocity: [0.0; 3],
            angular_drive: Drive::default(),
            target_rotation: Quat::IDENTITY.to_array(),
            target_angular_velocity: [0.0; 3],
            distance: None,
            break_force: None,
            break_torque: None,
            collide: false,
            broken: false,
            force: 0.0,
            torque: 0.0,
        }
    }
}

fn finite3(values: &[f32; 3], limit: f32) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= limit)
}

fn unit(values: &[f32; 4]) -> bool {
    let q = Quat::from_array(*values);
    q.is_finite() && (q.length_squared() - 1.0).abs() < 0.01
}

impl Joint3d {
    pub fn validate(&self) -> Result<()> {
        if self.a == 0 || self.a == self.b {
            return Err(Error(
                "a joint needs its own body and another (or the world)".into(),
            ));
        }
        let angle = std::f32::consts::PI;
        if !finite3(&self.anchor_a, 1e6)
            || !finite3(&self.anchor_b, 1e6)
            || !unit(&self.frame_a)
            || !unit(&self.frame_b)
            || !unit(&self.target_rotation)
            || !finite3(&self.target_position, 1e6)
            || !finite3(&self.target_velocity, 1e4)
            || !finite3(&self.target_angular_velocity, 1e4)
            || !(0.0..=1e6).contains(&self.linear_limit)
            || !(-angle..=angle).contains(&self.twist_low)
            || !(-angle..=angle).contains(&self.twist_high)
            || self.twist_low > self.twist_high
            || !(0.0..=angle).contains(&self.swing_y)
            || !(0.0..=angle).contains(&self.swing_z)
            || self
                .break_force
                .is_some_and(|value| !(0.0..=1e12).contains(&value))
            || self
                .break_torque
                .is_some_and(|value| !(0.0..=1e12).contains(&value))
            || !self.force.is_finite()
            || !self.torque.is_finite()
        {
            return Err(Error("invalid joint parameters".into()));
        }
        if let Some(range) = self.distance {
            if !(0.0..=1e6).contains(&range.min)
                || !(0.0..=1e6).contains(&range.max)
                || range.min > range.max
                || !(0.0..=1e9).contains(&range.spring)
                || !(0.0..=1e9).contains(&range.damper)
            {
                return Err(Error("invalid spring distance range".into()));
            }
        }
        self.limit_spring.validate()?;
        self.linear_drive.validate()?;
        self.angular_drive.validate()
    }
}

/// Register the joint component (once, after physics initialization).
pub fn initialize(world: &mut World) -> Result<()> {
    if world
        .components()
        .column::<Joint3d>(JOINT_COMPONENT)
        .is_ok()
    {
        return Ok(());
    }
    world.components().column::<Body3d>(BODY_COMPONENT)?;
    world.components_mut().register(
        JOINT_COMPONENT,
        json!({"type":"object","description":"A joint between body a and body b (0: the world); see axiom_physics::joint3d."}),
        Joint3d::validate,
    )
}

/// Attach a joint on its own (usually hidden) owner entity. The joint's
/// bodies must exist; at least one of them must be dynamic.
pub fn attach(world: &mut World, owner: u32, joint: Joint3d) -> Result<()> {
    joint.validate()?;
    world.get(owner)?;
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
    let a = bodies
        .get(joint.a)
        .ok_or_else(|| Error("the joint's object has no body".into()))?;
    let b = if joint.b == 0 {
        0.0
    } else {
        bodies
            .get(joint.b)
            .ok_or_else(|| Error("the connected object has no body".into()))?
            .inverse_mass
    };
    if a.inverse_mass + b == 0.0 {
        return Err(Error("a joint needs a dynamic body".into()));
    }
    let joints = world.components().column::<Joint3d>(JOINT_COMPONENT)?;
    if joints.get(owner).is_none() && joints.len() >= MAX_JOINTS {
        return Err(Error(format!("at most {MAX_JOINTS} joints")));
    }
    world.insert_component(owner, JOINT_COMPONENT, joint)
}

/// A joint resolved to dense body indices for one tick.
pub(crate) struct Compiled {
    owner: u32,
    a: usize,
    b: Option<usize>,
    joint: Joint3d,
    /// Accumulated position-level corrections this tick (mass · length).
    linear: f32,
    angular: f32,
}

pub(crate) fn compile(joints: &Column<Joint3d>, bodies: &Column<Body3d>) -> Vec<Compiled> {
    let mut result = Vec::new();
    for (owner, joint) in joints.iter().take(MAX_JOINTS) {
        if joint.broken || joint.validate().is_err() {
            continue;
        }
        let Some(a) = bodies.dense_index(joint.a) else {
            continue;
        };
        let b = if joint.b == 0 {
            None
        } else {
            match bodies.dense_index(joint.b) {
                Some(b) => Some(b),
                None => continue,
            }
        };
        result.push(Compiled {
            owner,
            a,
            b,
            joint: *joint,
            linear: 0.0,
            angular: 0.0,
        });
    }
    result
}

/// Pairs of dense body indices that must not collide (sorted).
pub(crate) fn ignored_pairs(joints: &[Compiled]) -> Vec<(usize, usize)> {
    let mut pairs: Vec<_> = joints
        .iter()
        .filter(|joint| !joint.joint.collide)
        .filter_map(|joint| joint.b.map(|b| (joint.a.min(b), joint.a.max(b))))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

/// Bodies whose orientation the joints use (integrated before solving).
pub(crate) fn mark_jointed(joints: &[Compiled], jointed: &mut [bool]) {
    for joint in joints {
        jointed[joint.a] = true;
        if let Some(b) = joint.b {
            jointed[b] = true;
        }
    }
}

/// Copy break state and feedback back onto the components.
pub(crate) fn write_back(joints: &mut Column<Joint3d>, compiled: &[Compiled], dt: f32) {
    for item in compiled {
        if let Some(joint) = joints.get_mut(item.owner) {
            let force = item.linear / (dt * dt);
            let torque = item.angular / (dt * dt);
            joint.force = force.min(1e12);
            joint.torque = torque.min(1e12);
            if joint.break_force.is_some_and(|limit| force > limit)
                || joint.break_torque.is_some_and(|limit| torque > limit)
            {
                joint.broken = true;
            }
        }
    }
}

/// Two bodies (or one and the world) of a joint, mutably.
fn pair(bodies: &mut [Body3d], a: usize, b: Option<usize>) -> (&mut Body3d, Option<&mut Body3d>) {
    match b {
        None => (&mut bodies[a], None),
        Some(b) if a < b => {
            let (left, right) = bodies.split_at_mut(b);
            (&mut left[a], Some(&mut right[0]))
        }
        Some(b) => {
            let (left, right) = bodies.split_at_mut(a);
            (&mut right[0], Some(&mut left[b]))
        }
    }
}

/// World pose of a joint side: (anchor point, joint frame, centre of mass).
fn side(body: Option<&Body3d>, anchor: [f32; 3], frame: [f32; 4]) -> (Vec3, Quat, Vec3) {
    let frame = Quat::from_array(frame).normalize();
    match body {
        Some(body) => {
            let q = body.orientation();
            let p = Vec3::from_array(body.position);
            let centre = body.centre_of_mass();
            (p + q * Vec3::from_array(anchor), q * frame, centre)
        }
        None => (Vec3::from_array(anchor), frame, Vec3::from_array(anchor)),
    }
}

fn inverse_mass(body: &Option<&mut Body3d>) -> f32 {
    body.as_ref().map_or(0.0, |body| body.inverse_mass)
}

fn angular_inverse(body: &Option<&mut Body3d>, torque: Vec3) -> Vec3 {
    body.as_ref().map_or(Vec3::ZERO, |body| {
        body.angular_response(torque, body.inverse_mass)
    })
}

/// Generalized inverse mass of a positional correction along `n` at `r`.
fn positional_weight(body: &Option<&mut Body3d>, r: Vec3, n: Vec3) -> f32 {
    let rn = r.cross(n);
    inverse_mass(body) * linear_share(body, n) + angular_inverse(body, rn).dot(rn)
}

fn linear_share(body: &Option<&mut Body3d>, n: Vec3) -> f32 {
    body.as_ref().map_or(0.0, |body| {
        let masked = n * body.linear_mask();
        masked.dot(n)
    })
}

fn rotate(body: &mut Body3d, delta: Vec3) {
    if let Some(angular) = body.angular {
        let q = Quat::from_array(angular.orientation);
        let dq = Quat::from_xyzw(delta.x, delta.y, delta.z, 0.0) * q;
        body.turn_to(Quat::from_xyzw(
            q.x + 0.5 * dq.x,
            q.y + 0.5 * dq.y,
            q.z + 0.5 * dq.z,
            q.w + 0.5 * dq.w,
        ));
    }
}

/// Apply a positional correction impulse `p` (mass · length) at the
/// anchors, moving a along +p and b along -p, with velocities following.
fn apply_positional(
    a: &mut Body3d,
    b: &mut Option<&mut Body3d>,
    ra: Vec3,
    rb: Vec3,
    p: Vec3,
    dt: f32,
) {
    let move_body = |body: &mut Body3d, r: Vec3, p: Vec3| {
        if body.inverse_mass == 0.0 {
            return;
        }
        let shift = p * body.inverse_mass * body.linear_mask();
        body.position = (Vec3::from_array(body.position) + shift).to_array();
        body.velocity = (Vec3::from_array(body.velocity) + shift / dt).to_array();
        let turn = body.angular_response(r.cross(p), body.inverse_mass);
        if turn != Vec3::ZERO {
            rotate(body, turn);
            if let Some(angular) = &mut body.angular {
                angular.velocity = (Vec3::from_array(angular.velocity) + turn / dt).to_array();
            }
        }
    };
    move_body(a, ra, p);
    if let Some(b) = b {
        move_body(b, rb, -p);
    }
}

/// Apply an angular correction `delta` (radians, world): a turns by its
/// share of +delta, b by its share of -delta. Returns the magnitude used.
fn apply_angular(a: &mut Body3d, b: &mut Option<&mut Body3d>, delta: Vec3, dt: f32) -> f32 {
    let c = delta.length();
    if c < 1e-7 {
        return 0.0;
    }
    let n = delta / c;
    let wa = a.angular_response(n, a.inverse_mass).dot(n);
    let wb = angular_inverse(b, n).dot(n);
    let w = wa + wb;
    if w <= 1e-12 {
        return 0.0;
    }
    let k = c / w;
    let turn = |body: &mut Body3d, sign: f32| {
        let change = body.angular_response(n * k * sign, body.inverse_mass);
        if change != Vec3::ZERO {
            rotate(body, change);
            if let Some(angular) = &mut body.angular {
                angular.velocity = (Vec3::from_array(angular.velocity) + change / dt).to_array();
            }
        }
    };
    turn(a, 1.0);
    if let Some(b) = b {
        turn(b, -1.0);
    }
    k
}

/// Inverse moment of inertia along `n`; with `coupled`, about the anchor
/// at `r` from the center (the body turns around the joint's fixed point).
fn turning_inverse(body: &Body3d, n: Vec3, r: Vec3, coupled: bool) -> f32 {
    let around_center = body.angular_response(n, body.inverse_mass).dot(n);
    if !coupled || around_center <= 1e-12 || body.inverse_mass == 0.0 {
        return around_center;
    }
    let lever = r.cross(n).length_squared();
    1.0 / (1.0 / around_center + lever / body.inverse_mass)
}

/// Turn a body by an angular impulse along `n`; coupled bodies turn
/// around the anchor at `r`, so their center moves with them.
fn angular_kick(body: &mut Body3d, n: Vec3, impulse: f32, r: Vec3, coupled: bool) {
    let inverse = turning_inverse(body, n, r, coupled);
    if inverse <= 0.0 {
        return;
    }
    let change = n * impulse * inverse;
    if let Some(angular) = &mut body.angular {
        angular.velocity = (Vec3::from_array(angular.velocity) + change).to_array();
    } else {
        return;
    }
    if coupled {
        body.velocity = (Vec3::from_array(body.velocity) + change.cross(-r)).to_array();
    }
    body.enforce_locks();
}

/// Keep the speeds of joined bodies within what a body may have. What one
/// of them has too much both lose: cutting only its speed would push the
/// pair the other way, and a fast falling one would stop in the air.
fn limit_speeds(a: &mut Body3d, b: Option<&mut Body3d>) {
    if let Some(b) = b.filter(|b| a.inverse_mass > 0.0 && b.inverse_mass > 0.0) {
        let limit = Vec3::splat(crate::MAX_SPEED);
        let excess = |body: &Body3d| {
            let velocity = Vec3::from_array(body.velocity);
            velocity - velocity.clamp(-limit, limit)
        };
        let shared = excess(a) + excess(b);
        if shared != Vec3::ZERO {
            for body in [&mut *a, &mut *b] {
                body.velocity = (Vec3::from_array(body.velocity) - shared).to_array();
                body.enforce_locks();
            }
        }
        b.limit_speed();
    }
    a.limit_speed();
}

/// Relative rotation of b's joint frame in a's joint frame, split into a
/// twist around X and a swing vector in the YZ plane (scaled axis).
fn twist_swing(relative: Quat) -> (f32, Vec3) {
    let relative = if relative.w < 0.0 {
        -relative
    } else {
        relative
    };
    let twist = Quat::from_xyzw(relative.x, 0.0, 0.0, relative.w);
    let twist = if twist.length_squared() < 1e-12 {
        Quat::IDENTITY
    } else {
        twist.normalize()
    };
    let angle = 2.0 * twist.x.atan2(twist.w);
    let swing = relative * twist.conjugate();
    (angle, swing.to_scaled_axis())
}

fn limit_range(motion: Motion, low: f32, high: f32) -> Option<(f32, f32)> {
    match motion {
        Motion::Locked => Some((0.0, 0.0)),
        Motion::Limited => Some((low, high)),
        Motion::Free => None,
    }
}

impl Compiled {
    /// Springs, dampers and motors (before integration).
    pub(crate) fn drive(&mut self, bodies: &mut [Body3d], dt: f32) {
        let joint = self.joint;
        let (a, mut b) = pair(bodies, self.a, self.b);
        let (wa, fa, pa) = side(Some(a), joint.anchor_a, joint.frame_a);
        let (wb, fb, pb) = side(b.as_deref(), joint.anchor_b, joint.frame_b);
        let ra = wa - pa;
        let rb = wb - pb;
        let surface = |body: &Body3d, r: Vec3| {
            Vec3::from_array(body.velocity)
                + body.angular.map_or(Vec3::ZERO, |angular| {
                    Vec3::from_array(angular.velocity).cross(r)
                })
        };
        let velocity_b = b.as_ref().map_or(Vec3::ZERO, |b| surface(b, rb));
        let relative_velocity = velocity_b - surface(a, ra);
        let omega = |body: &Body3d| {
            body.angular
                .map_or(Vec3::ZERO, |angular| Vec3::from_array(angular.velocity))
        };
        let relative_omega = b.as_ref().map_or(Vec3::ZERO, |b| omega(b)) - omega(a);
        // Hinges and ball joints turn their bodies around the anchor.
        let coupled = joint.distance.is_none() && joint.linear == [Motion::Locked; 3];
        let turning = |a: &Body3d, b: &Option<&mut Body3d>, n: Vec3| {
            turning_inverse(a, n, ra, coupled)
                + b.as_ref()
                    .map_or(0.0, |b| turning_inverse(b, n, rb, coupled))
        };
        let mut linear_impulses: Vec<(Vec3, f32)> = Vec::new();
        let mut angular_impulses: Vec<(Vec3, f32)> = Vec::new();
        // Implicit spring-damper: impulse along n for error c and rate.
        let spring = |w: f32, drive: Drive, c: f32, rate: f32| -> f32 {
            if w <= 1e-12 {
                return 0.0;
            }
            let lambda = (-drive.spring * c - drive.damper * rate) * dt
                / (1.0 + w * dt * (drive.damper + dt * drive.spring));
            let limit = drive.max_force * dt;
            lambda.clamp(-limit, limit)
        };
        let delta = wb - wa;
        // Spring joint: outside its range, pulled back by the spring.
        if let Some(range) = joint.distance {
            let length = delta.length();
            if length > 1e-6 && range.spring + range.damper > 0.0 {
                let n = delta / length;
                let c = if length > range.max {
                    length - range.max
                } else if length < range.min {
                    length - range.min
                } else {
                    0.0
                };
                let w = positional_weight(&Some(&mut *a), ra, n) + positional_weight(&b, rb, n);
                let drive = Drive {
                    spring: range.spring,
                    damper: if c == 0.0 { 0.0 } else { range.damper },
                    max_force: 1e12,
                };
                if c != 0.0 {
                    linear_impulses.push((n, spring(w, drive, c, relative_velocity.dot(n))));
                }
            }
        }
        // Linear drive and soft linear limits, per joint axis.
        let local = fa.conjugate() * delta;
        for axis in 0..3 {
            let n = fa * Vec3::AXES[axis];
            let w = positional_weight(&Some(&mut *a), ra, n) + positional_weight(&b, rb, n);
            if joint.linear[axis] != Motion::Locked && joint.linear_drive.active() {
                let c = local[axis] - joint.target_position[axis];
                let rate = relative_velocity.dot(n) - joint.target_velocity[axis];
                linear_impulses.push((n, spring(w, joint.linear_drive, c, rate)));
            }
        }
        if joint.limit_spring.active() && joint.linear_limit > 0.0 {
            let limited: Vec3 = Vec3::from_array(std::array::from_fn(|axis| {
                if joint.linear[axis] == Motion::Limited {
                    local[axis]
                } else {
                    0.0
                }
            }));
            let length = limited.length();
            if length > joint.linear_limit {
                let n = fa * (limited / length);
                let w = positional_weight(&Some(&mut *a), ra, n) + positional_weight(&b, rb, n);
                linear_impulses.push((
                    n,
                    spring(
                        w,
                        joint.limit_spring,
                        length - joint.linear_limit,
                        relative_velocity.dot(n),
                    ),
                ));
            }
        }
        // Angular drive toward the target rotation, and motors.
        if joint.angular_drive.active() {
            let target = Quat::from_array(joint.target_rotation).normalize();
            let relative = fa.conjugate() * fb;
            let error = (relative * target.conjugate()).normalize();
            let error = if error.w < 0.0 { -error } else { error };
            let error = error.to_scaled_axis();
            for axis in 0..3 {
                if joint.angular[axis] == Motion::Locked {
                    continue;
                }
                let n = fa * Vec3::AXES[axis];
                let w = turning(a, &b, n);
                let rate = relative_omega.dot(n) - joint.target_angular_velocity[axis];
                angular_impulses.push((n, spring(w, joint.angular_drive, error[axis], rate)));
            }
        }
        // Soft angular limits: a spring beyond the range.
        if joint.limit_spring.active() {
            let relative = fa.conjugate() * fb;
            let (twist, swing) = twist_swing(relative);
            let mut excess = Vec3::ZERO;
            if joint.angular[0] == Motion::Limited {
                excess.x = twist - twist.clamp(joint.twist_low, joint.twist_high);
            }
            for (axis, limit) in [(1, joint.swing_y), (2, joint.swing_z)] {
                if joint.angular[axis] == Motion::Limited {
                    excess[axis] = swing[axis] - swing[axis].clamp(-limit, limit);
                }
            }
            for axis in 0..3 {
                if excess[axis] != 0.0 {
                    let n = fa * Vec3::AXES[axis];
                    let w = turning(a, &b, n);
                    angular_impulses.push((
                        n,
                        spring(w, joint.limit_spring, excess[axis], relative_omega.dot(n)),
                    ));
                }
            }
        }
        for (n, lambda) in linear_impulses {
            if lambda == 0.0 {
                continue;
            }
            // Impulse on b along +n, on a along -n.
            if let Some(b) = &mut b {
                b.push_at(n * lambda, wb);
            }
            a.push_at(-n * lambda, wa);
            self.linear += lambda.abs() * dt;
        }
        for (n, lambda) in angular_impulses {
            if lambda == 0.0 {
                continue;
            }
            if let Some(b) = &mut b {
                angular_kick(b, n, lambda, rb, coupled);
            }
            angular_kick(a, n, -lambda, ra, coupled);
            self.angular += lambda.abs() * dt;
        }
        a.enforce_locks();
        if let Some(b) = &mut b {
            b.enforce_locks();
        }
        limit_speeds(a, b);
    }

    /// Locked and limited axes, at the position level (in the iterations).
    pub(crate) fn solve(&mut self, bodies: &mut [Body3d], dt: f32) {
        let joint = self.joint;
        let (a, mut b) = pair(bodies, self.a, self.b);
        if a.inverse_mass + inverse_mass(&b) == 0.0 {
            return;
        }
        // Angular: twist around X, swing around Y and Z.
        let soft = joint.limit_spring.active();
        let (_, fa, _) = side(Some(a), joint.anchor_a, joint.frame_a);
        let (_, fb, _) = side(b.as_deref(), joint.anchor_b, joint.frame_b);
        let relative = fa.conjugate() * fb;
        let (twist, swing) = twist_swing(relative);
        let mut excess = Vec3::ZERO;
        let hard =
            |motion: Motion| motion == Motion::Locked || (motion == Motion::Limited && !soft);
        if hard(joint.angular[0]) {
            if let Some((low, high)) =
                limit_range(joint.angular[0], joint.twist_low, joint.twist_high)
            {
                excess.x = twist - twist.clamp(low, high);
            }
        }
        let swing_limits = [
            limit_range(joint.angular[1], -joint.swing_y, joint.swing_y)
                .filter(|_| hard(joint.angular[1])),
            limit_range(joint.angular[2], -joint.swing_z, joint.swing_z)
                .filter(|_| hard(joint.angular[2])),
        ];
        match swing_limits {
            [Some((_, ly)), Some((_, lz))] if ly > 0.0 && lz > 0.0 => {
                // Elliptical cone.
                let (y, z) = (swing.y / ly, swing.z / lz);
                let r = (y * y + z * z).sqrt();
                if r > 1.0 {
                    excess.y = swing.y - swing.y / r;
                    excess.z = swing.z - swing.z / r;
                }
            }
            limits => {
                for (index, limit) in limits.iter().enumerate() {
                    if let Some((low, high)) = limit {
                        let axis = index + 1;
                        excess[axis] = swing[axis] - swing[axis].clamp(*low, *high);
                    }
                }
            }
        }
        if excess != Vec3::ZERO {
            // The excess is b's rotation beyond the limit in a's frame:
            // turn a toward b and b back.
            let delta = fa * excess;
            self.angular += apply_angular(a, &mut b, delta, dt);
        }
        // Linear: locked axes to zero, limited ones within the radius.
        let (wa, fa, pa) = side(Some(a), joint.anchor_a, joint.frame_a);
        let (wb, _, pb) = side(b.as_deref(), joint.anchor_b, joint.frame_b);
        let delta = wb - wa;
        let mut error = Vec3::ZERO;
        if let Some(range) = joint.distance {
            if range.spring + range.damper == 0.0 {
                let length = delta.length();
                if length > 1e-6 {
                    let target = length.clamp(range.min, range.max);
                    error = delta / length * (length - target);
                }
            }
        } else {
            let local = fa.conjugate() * delta;
            let mut limited = Vec3::ZERO;
            let mut out = Vec3::ZERO;
            for axis in 0..3 {
                match joint.linear[axis] {
                    Motion::Locked => out[axis] = local[axis],
                    Motion::Limited => limited[axis] = local[axis],
                    Motion::Free => {}
                }
            }
            let length = limited.length();
            if !soft && length > joint.linear_limit {
                out += limited * (1.0 - joint.linear_limit / length);
            }
            error = fa * out;
        }
        let c = error.length();
        if c > 1e-7 {
            let n = error / c;
            let ra = wa - pa;
            let rb = wb - pb;
            let w = positional_weight(&Some(&mut *a), ra, n) + positional_weight(&b, rb, n);
            if w > 1e-12 {
                let k = c / w;
                apply_positional(a, &mut b, ra, rb, n * k, dt);
                self.linear += k;
            }
        }
        limit_speeds(a, b);
    }
}

/// What a joint lets the speeds of its bodies be, for the passes over a
/// pile of touching bodies.
pub(crate) struct Hold {
    a: usize,
    b: Option<usize>,
    ra: Vec3,
    rb: Vec3,
    rows: Vec<Row>,
}

/// One direction in which a joint holds.
struct Row {
    axis: Vec3,
    /// Turning around the axis; else moving along it, at the anchors.
    turning: bool,
    /// Speed of `b` relative to `a` it brings about.
    target: f32,
    /// The push may only be positive: a limit was reached, not locked.
    one_way: bool,
    /// Response of the pair to a push of 1.
    weight: f32,
    push: f32,
}

/// The holds of the joints whose bodies touch something, themselves or by
/// other joints; `touched` becomes true for all of those bodies.
pub(crate) fn holds(
    joints: &[Compiled],
    bodies: &mut [Body3d],
    touched: &mut [bool],
    dt: f32,
) -> Vec<Hold> {
    reached(joints, bodies, touched)
        .into_iter()
        .map(|at| joints[at].hold(bodies, dt))
        .collect()
}

/// The joints of touched bodies, themselves or by other joints; `touched`
/// becomes true for all of those bodies.
fn reached(joints: &[Compiled], bodies: &[Body3d], touched: &mut [bool]) -> Vec<usize> {
    let mut left: Vec<usize> = (0..joints.len()).collect();
    let mut found = Vec::new();
    loop {
        let before = left.len();
        left.retain(|at| {
            let joint = &joints[*at];
            // The world and fixed bodies join nothing together.
            let touches = |index: usize| touched[index] && bodies[index].inverse_mass > 0.0;
            let reached = touches(joint.a) || joint.b.is_some_and(touches);
            if reached {
                touched[joint.a] = true;
                if let Some(b) = joint.b {
                    touched[b] = true;
                }
                found.push(*at);
            }
            !reached
        });
        if left.len() == before {
            break;
        }
    }
    found
}

/// The rigid part of a joint: all it holds still, solved at once. One
/// direction after the other they would undo each other, the more the
/// farther the anchor is from a body that turns easily.
pub(crate) struct Lock {
    joint: usize,
    a: usize,
    b: Option<usize>,
    ra: Vec3,
    rb: Vec3,
    /// The anchor of `b`, or the point in the world.
    middle_b: Vec3,
    frames: (Quat, Quat),
    /// Directions, and whether it is turning around them or moving.
    rows: Vec<(Vec3, bool)>,
    /// How a push along one direction changes the speed along another:
    /// factors of the elimination, row by row.
    answers: Vec<f64>,
    pull: (Vec3, Vec3),
}

/// Most times all locks of a step are gone over: chains need several.
const LOCK_PASSES: usize = 30;

impl Lock {
    /// The locks of joints whose bodies touch nothing: those that do are
    /// part of a heap.
    pub(crate) fn all(
        joints: &[Compiled],
        bodies: &mut [Body3d],
        touched: &mut [bool],
    ) -> Vec<Self> {
        let mut heaped = vec![false; joints.len()];
        for at in reached(joints, bodies, touched) {
            heaped[at] = true;
        }
        let free = joints.iter().enumerate().filter(|(at, _)| !heaped[*at]);
        free.filter_map(|(at, joint)| Self::new(at, joint, bodies))
            .collect()
    }

    fn new(at: usize, own: &Compiled, bodies: &mut [Body3d]) -> Option<Self> {
        let joint = &own.joint;
        let (a, b) = pair(bodies, own.a, own.b);
        let (wa, fa, pa) = side(Some(a), joint.anchor_a, joint.frame_a);
        let (wb, fb, pb) = side(b.as_deref(), joint.anchor_b, joint.frame_b);
        let mut rows = Vec::with_capacity(6);
        let locked = |motion: &Motion| *motion == Motion::Locked;
        for (motion, axis) in joint.linear.iter().zip(Vec3::AXES) {
            if joint.distance.is_none() && locked(motion) {
                rows.push((fa * axis, false));
            }
        }
        for (motion, axis) in joint.angular.iter().zip(Vec3::AXES) {
            if locked(motion) {
                rows.push((fa * axis, true));
            }
        }
        if rows.is_empty() {
            return None;
        }
        let (ra, rb) = (wa - pa, wb - pb);
        let a = Some(a);
        // The speeds a push along a row gives: along others at the anchor,
        // and turning.
        let answer = |body: &Option<&mut Body3d>, r: Vec3, (axis, turning): (Vec3, bool)| {
            let Some(body) = body.as_deref() else {
                return (Vec3::ZERO, Vec3::ZERO);
            };
            if turning {
                let turn = body.angular_response(axis, body.inverse_mass);
                (turn.cross(r), turn)
            } else {
                let turn = body.angular_response(r.cross(axis), body.inverse_mass);
                let moved = axis * body.inverse_mass * body.linear_mask();
                (moved + turn.cross(r), turn)
            }
        };
        let count = rows.len();
        let mut answers = vec![0.0; count * count];
        for (column, push) in rows.iter().enumerate() {
            let (one, other) = (answer(&a, ra, *push), answer(&b, rb, *push));
            let (moved, turned) = (one.0 + other.0, one.1 + other.1);
            for (row, (axis, turning)) in rows.iter().enumerate() {
                let speed = if *turning { turned } else { moved };
                answers[row * count + column] = f64::from(speed.dot(*axis));
            }
        }
        // Elimination without turning rows round: the matrix is symmetric
        // and not negative. What nothing can move is left out.
        for pivot in 0..count {
            let size = answers[pivot * count + pivot];
            if size < 1e-12 {
                answers[pivot * count + pivot] = 0.0;
                continue;
            }
            for row in pivot + 1..count {
                let factor = answers[row * count + pivot] / size;
                answers[row * count + pivot] = factor;
                for column in pivot + 1..count {
                    answers[row * count + column] -= factor * answers[pivot * count + column];
                }
            }
        }
        Some(Self {
            joint: at,
            a: own.a,
            b: own.b,
            ra,
            rb,
            middle_b: pb,
            frames: (fa, fb),
            rows,
            answers,
            pull: (Vec3::ZERO, Vec3::ZERO),
        })
    }

    /// The pushes that change the speeds by `wanted`.
    fn pushes(&self, mut wanted: [f64; 6]) -> [f64; 6] {
        let count = self.rows.len();
        for row in 1..count {
            for column in 0..row {
                if self.answers[column * count + column] > 0.0 {
                    wanted[row] -= self.answers[row * count + column] * wanted[column];
                }
            }
        }
        for row in (0..count).rev() {
            let size = self.answers[row * count + row];
            if size <= 0.0 {
                wanted[row] = 0.0;
                continue;
            }
            for column in row + 1..count {
                wanted[row] -= self.answers[row * count + column] * wanted[column];
            }
            wanted[row] /= size;
        }
        wanted
    }

    /// Change the speeds so that the bodies are where the joint wants them
    /// after `ahead` seconds (0: so that they do not leave each other now).
    /// Returns the largest change along a row.
    fn pass(&mut self, bodies: &mut [Body3d], ahead: f32) -> f32 {
        let (a, mut b) = pair(bodies, self.a, self.b);
        let speeds = |body: Option<&Body3d>| {
            body.map_or((Vec3::ZERO, Vec3::ZERO), |body| {
                let turning = body
                    .angular
                    .map(|angular| Vec3::from_array(angular.velocity));
                (Vec3::from_array(body.velocity), turning.unwrap_or_default())
            })
        };
        let ((va, ta), (vb, tb)) = (speeds(Some(a)), speeds(b.as_deref()));
        let (moving, turning) = if ahead > 0.0 {
            let (qa, qb) = (
                Quat::from_scaled_axis(ta * ahead),
                Quat::from_scaled_axis(tb * ahead),
            );
            let middle_a = a.centre_of_mass();
            let gap = (self.middle_b - middle_a) + (vb - va) * ahead + qb * self.rb - qa * self.ra;
            let (fa, fb) = self.frames;
            let (twist, swing) = twist_swing((qa * fa).conjugate() * (qb * fb));
            (gap / ahead, fa * Vec3::new(twist, swing.y, swing.z) / ahead)
        } else {
            let moving = vb + tb.cross(self.rb) - va - ta.cross(self.ra);
            (moving, tb - ta)
        };
        let mut wanted = [0.0; 6];
        let mut changed = 0.0f32;
        for (wanted, (axis, turns)) in wanted.iter_mut().zip(&self.rows) {
            let speed = if *turns { turning } else { moving }.dot(*axis);
            *wanted = -f64::from(speed);
            changed = changed.max(speed.abs());
        }
        let pushes = self.pushes(wanted);
        let (mut push, mut twist) = (Vec3::ZERO, Vec3::ZERO);
        for (size, (axis, turns)) in pushes.iter().zip(&self.rows) {
            *if *turns { &mut twist } else { &mut push } += *axis * *size as f32;
        }
        let give = |body: &mut Body3d, r: Vec3, push: Vec3, twist: Vec3| {
            let moved = push * body.inverse_mass * body.linear_mask();
            body.velocity = (Vec3::from_array(body.velocity) + moved).to_array();
            let turned = body.angular_response(r.cross(push) + twist, body.inverse_mass);
            if let Some(angular) = &mut body.angular {
                angular.velocity = (Vec3::from_array(angular.velocity) + turned).to_array();
            }
        };
        give(a, self.ra, -push, -twist);
        if let Some(b) = &mut b {
            give(b, self.rb, push, twist);
        }
        limit_speeds(a, b);
        self.pull.0 += push;
        self.pull.1 += twist;
        changed
    }

    /// Solve all of them together; `ahead` as in [`Self::pass`].
    pub(crate) fn solve(locks: &mut [Self], bodies: &mut [Body3d], ahead: f32) {
        for pass in 0..LOCK_PASSES {
            let mut changed = 0.0f32;
            for at in 0..locks.len() {
                let at = if pass % 2 == 0 {
                    at
                } else {
                    locks.len() - 1 - at
                };
                changed = changed.max(locks[at].pass(bodies, ahead));
            }
            if changed < 1e-4 {
                break;
            }
        }
    }

    /// Tell the joints what they had to bear.
    pub(crate) fn tell(locks: &[Self], joints: &mut [Compiled], dt: f32) {
        for lock in locks {
            joints[lock.joint].linear += lock.pull.0.length() * dt;
            joints[lock.joint].angular += lock.pull.1.length() * dt;
        }
    }
}

impl Hold {
    pub(crate) fn bodies(&self) -> impl Iterator<Item = usize> {
        [Some(self.a), self.b].into_iter().flatten()
    }

    /// Correct every direction once; returns the largest change of speed.
    pub(crate) fn pass(&mut self, bodies: &mut [Body3d]) -> f32 {
        let (a, mut b) = pair(bodies, self.a, self.b);
        let turn = |body: &Body3d| {
            body.angular
                .map_or(Vec3::ZERO, |angular| Vec3::from_array(angular.velocity))
        };
        let moved = |body: &Body3d, r: Vec3| Vec3::from_array(body.velocity) + turn(body).cross(r);
        let mut changed = 0.0f32;
        for row in &mut self.rows {
            let speed = if row.turning {
                b.as_deref().map_or(Vec3::ZERO, turn) - turn(a)
            } else {
                b.as_deref().map_or(Vec3::ZERO, |b| moved(b, self.rb)) - moved(a, self.ra)
            };
            let missing = row.target - speed.dot(row.axis);
            let mut push = row.push + missing / row.weight;
            if row.one_way {
                push = push.max(0.0);
            }
            let change = push - row.push;
            row.push = push;
            changed = changed.max((change * row.weight).abs());
            let give = |body: &mut Body3d, r: Vec3, push: Vec3| {
                let torque = if row.turning {
                    push
                } else {
                    let speed = push * body.inverse_mass * body.linear_mask();
                    body.velocity = (Vec3::from_array(body.velocity) + speed).to_array();
                    r.cross(push)
                };
                let speed = body.angular_response(torque, body.inverse_mass);
                if let Some(angular) = &mut body.angular {
                    angular.velocity = (Vec3::from_array(angular.velocity) + speed).to_array();
                }
            };
            give(a, self.ra, -row.axis * change);
            if let Some(b) = &mut b {
                give(b, self.rb, row.axis * change);
            }
        }
        limit_speeds(a, b);
        changed
    }
}

impl Compiled {
    fn hold(&self, bodies: &mut [Body3d], dt: f32) -> Hold {
        let joint = self.joint;
        let (a, b) = pair(bodies, self.a, self.b);
        let (wa, fa, pa) = side(Some(a), joint.anchor_a, joint.frame_a);
        let (wb, fb, pb) = side(b.as_deref(), joint.anchor_b, joint.frame_b);
        let (ra, rb) = (wa - pa, wb - pb);
        let a = Some(a);
        let mut rows = Vec::new();
        let soft = joint.limit_spring.active();
        // Reached limits: which way back, and how soon at most.
        let mut limit = |axis: Vec3, turning: bool, value: f32, low: f32, high: f32| {
            for (axis, room) in [(axis, value - low), (-axis, high - value)] {
                rows.push((axis, turning, -room.max(0.0) / dt, true));
            }
        };
        let (twist, swing) = twist_swing(fa.conjugate() * fb);
        let delta = wb - wa;
        let mut locked = Vec::new();
        let ranges = [
            (twist, joint.twist_low, joint.twist_high),
            (swing.y, -joint.swing_y, joint.swing_y),
            (swing.z, -joint.swing_z, joint.swing_z),
        ];
        for (index, (value, low, high)) in ranges.into_iter().enumerate() {
            let axis = fa * Vec3::AXES[index];
            match joint.angular[index] {
                Motion::Locked => locked.push((axis, true)),
                Motion::Limited if !soft => limit(axis, true, value, low, high),
                _ => {}
            }
        }
        if let Some(range) = joint.distance {
            let length = delta.length();
            if range.spring + range.damper == 0.0 && length > 1e-6 {
                limit(delta / length, false, length, range.min, range.max);
            }
        } else {
            let mut limited = Vec3::ZERO;
            for (motion, axis) in joint.linear.into_iter().zip(Vec3::AXES) {
                let axis = fa * axis;
                match motion {
                    Motion::Locked => locked.push((axis, false)),
                    Motion::Limited => limited += axis * delta.dot(axis),
                    Motion::Free => {}
                }
            }
            let length = limited.length();
            if !soft && length > 1e-6 {
                let far = -joint.linear_limit;
                limit(limited / length, false, length, far, joint.linear_limit);
            }
        }
        rows.extend(
            locked
                .into_iter()
                .map(|(axis, turning)| (axis, turning, 0.0, false)),
        );
        let rows = rows
            .into_iter()
            .filter_map(|(axis, turning, target, one_way)| {
                let weight = if turning {
                    angular_inverse(&a, axis).dot(axis) + angular_inverse(&b, axis).dot(axis)
                } else {
                    positional_weight(&a, ra, axis) + positional_weight(&b, rb, axis)
                };
                (weight > 1e-9).then_some(Row {
                    axis,
                    turning,
                    target,
                    one_way,
                    weight,
                    push: 0.0,
                })
            })
            .collect();
        Hold {
            a: self.a,
            b: self.b,
            ra,
            rb,
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver;

    fn swinging(joint: Joint3d, steps: usize) -> Vec<Body3d> {
        let mut bodies = vec![Body3d::rotating_box([2.0, 0.0, 0.0], [0.2; 3])];
        let mut compiled = vec![Compiled {
            owner: 1,
            a: 0,
            b: None,
            joint,
            linear: 0.0,
            angular: 0.0,
        }];
        for _ in 0..steps {
            solver::step_alone(
                &mut bodies,
                1.0 / 60.0,
                &[],
                &mut compiled,
                &Default::default(),
            );
        }
        bodies
    }

    #[test]
    fn a_hinge_pendulum_keeps_its_length_and_axis() {
        // Hinge at the world origin around Z; the box hangs on a 2 m arm.
        let joint = Joint3d {
            a: 1,
            anchor_a: [-2.0, 0.0, 0.0],
            anchor_b: [0.0; 3],
            // Joint X along world Z.
            frame_a: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2).to_array(),
            frame_b: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2).to_array(),
            angular: [Motion::Free, Motion::Locked, Motion::Locked],
            ..Default::default()
        };
        // About a quarter period (~0.84 s for a 2 m arm from horizontal).
        let bodies = swinging(joint, 50);
        let p = Vec3::from_array(bodies[0].position);
        assert!((p.length() - 2.0).abs() < 0.05, "{p}");
        assert!(p.y < -1.5, "swung down: {p}");
        assert!(p.z.abs() < 0.02, "stays in its plane: {p}");
        // The box turned with the arm: its X still points from the pivot.
        let x = bodies[0].orientation() * Vec3::X;
        assert!(x.dot(p.normalize()) > 0.97, "{x} {p}");
    }

    #[test]
    fn a_fixed_joint_holds_and_breaks() {
        let joint = Joint3d {
            a: 1,
            anchor_a: [0.0; 3],
            anchor_b: [2.0, 0.0, 0.0],
            ..Default::default()
        };
        let bodies = swinging(joint, 60);
        let p = Vec3::from_array(bodies[0].position);
        assert!((p - Vec3::new(2.0, 0.0, 0.0)).length() < 0.02, "{p}");
        // Breaks under its weight with a small limit.
        let mut breaking = joint;
        breaking.break_force = Some(1.0);
        let mut bodies = vec![Body3d::rotating_box([2.0, 0.0, 0.0], [0.2; 3])];
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        initialize(&mut world).unwrap();
        let body = world.spawn("box".into(), [0.0; 2], [0.0; 2]).unwrap();
        world
            .insert_component(body, BODY_COMPONENT, bodies.remove(0))
            .unwrap();
        let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
        breaking.a = body;
        attach(&mut world, owner, breaking).unwrap();
        world.step(30).unwrap();
        let joint = *world
            .components()
            .column::<Joint3d>(JOINT_COMPONENT)
            .unwrap()
            .get(owner)
            .unwrap();
        assert!(joint.broken && joint.force > 1.0, "{joint:?}");
        let fallen = world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get(body)
            .unwrap()
            .position;
        assert!(fallen[1] < -0.5, "falls once broken: {fallen:?}");
    }

    #[test]
    fn springs_limits_and_motors() {
        // A spring joint: the box bobs below the anchor and settles near
        // its maximum distance.
        let spring = Joint3d {
            a: 1,
            anchor_b: [2.0, 1.0, 0.0],
            linear: [Motion::Free; 3],
            angular: [Motion::Free; 3],
            distance: Some(DistanceRange {
                min: 0.0,
                max: 0.5,
                spring: 200.0,
                damper: 5.0,
            }),
            ..Default::default()
        };
        let bodies = swinging(spring, 240);
        let p = Vec3::from_array(bodies[0].position);
        let stretch = (p - Vec3::new(2.0, 1.0, 0.0)).length();
        assert!(stretch > 0.5 && stretch < 0.65, "{stretch}");
        // A swing limit: a ball-and-socket arm may not hang below 30°.
        let limited = Joint3d {
            a: 1,
            anchor_a: [-2.0, 0.0, 0.0],
            angular: [Motion::Free, Motion::Limited, Motion::Limited],
            swing_y: 0.5,
            swing_z: 0.5,
            ..Default::default()
        };
        let bodies = swinging(limited, 120);
        let p = Vec3::from_array(bodies[0].position).normalize();
        let angle = p.dot(Vec3::X).acos();
        assert!(angle < 0.6, "{angle}");
        // A motor turns a hinge at its target speed.
        let motor = Joint3d {
            a: 1,
            anchor_a: [-2.0, 0.0, 0.0],
            angular: [Motion::Free, Motion::Locked, Motion::Locked],
            frame_a: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2).to_array(),
            frame_b: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2).to_array(),
            angular_drive: Drive {
                spring: 0.0,
                damper: 1e6,
                max_force: 1e6,
            },
            target_angular_velocity: [2.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut bodies = vec![Body3d::rotating_box([2.0, 0.0, 0.0], [0.2; 3])];
        bodies[0].gravity_scale = 0.0;
        let mut compiled = vec![Compiled {
            owner: 1,
            a: 0,
            b: None,
            joint: motor,
            linear: 0.0,
            angular: 0.0,
        }];
        for _ in 0..30 {
            solver::step_alone(
                &mut bodies,
                1.0 / 60.0,
                &[],
                &mut compiled,
                &Default::default(),
            );
        }
        let spin = bodies[0].angular.unwrap().velocity;
        assert!((spin[2].abs() - 2.0).abs() < 0.2, "{spin:?}");
        let p = Vec3::from_array(bodies[0].position);
        assert!((p.length() - 2.0).abs() < 0.05, "{p}");
    }

    /// Every kind of joint, as the components set them up.
    fn kinds() -> Vec<(&'static str, Joint3d)> {
        let base = Joint3d {
            anchor_a: [0.5, 0.0, 0.0],
            anchor_b: [-0.5, 0.0, 0.0],
            ..Default::default()
        };
        let free = [Motion::Free; 3];
        let limited = [Motion::Limited; 3];
        let spring = Drive {
            spring: 500.0,
            damper: 5.0,
            max_force: 1e12,
        };
        vec![
            ("fixed", base),
            (
                "hinge",
                Joint3d {
                    angular: [Motion::Free, Motion::Locked, Motion::Locked],
                    ..base
                },
            ),
            (
                "spring",
                Joint3d {
                    linear: free,
                    angular: free,
                    distance: Some(DistanceRange {
                        spring: 200.0,
                        damper: 1.0,
                        ..Default::default()
                    }),
                    ..base
                },
            ),
            (
                // A Spring Joint without a spring holds its range like a rope.
                "rope",
                Joint3d {
                    linear: free,
                    angular: free,
                    distance: Some(DistanceRange {
                        max: 0.5,
                        spring: 0.0,
                        damper: 0.0,
                        ..Default::default()
                    }),
                    ..base
                },
            ),
            (
                "character",
                Joint3d {
                    angular: limited,
                    twist_low: -0.3,
                    twist_high: 0.3,
                    swing_y: 0.4,
                    swing_z: 0.4,
                    ..base
                },
            ),
            (
                "configurable",
                Joint3d {
                    linear: limited,
                    angular: limited,
                    linear_limit: 0.1,
                    swing_y: 0.2,
                    swing_z: 0.2,
                    linear_drive: spring,
                    angular_drive: spring,
                    limit_spring: spring,
                    ..base
                },
            ),
        ]
    }

    #[test]
    fn joined_bodies_fall_for_a_minute_within_the_speed_limits() {
        for (kind, mut joint) in kinds() {
            let mut world = World::default();
            crate::initialize(&mut world).unwrap();
            initialize(&mut world).unwrap();
            let mut add = |x: f32, spin: [f32; 3]| {
                let id = world.spawn("box".into(), [0.0; 2], [0.0; 2]).unwrap();
                let mut body = Body3d::rotating_box([x, 5.0, 0.0], [0.4, 0.2, 0.3]);
                body.angular.as_mut().unwrap().velocity = spin;
                world.insert_component(id, BODY_COMPONENT, body).unwrap();
                id
            };
            joint.a = add(0.0, [3.0, 9.0, 1.0]);
            joint.b = add(1.0, [0.0, -5.0, 7.0]);
            let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
            attach(&mut world, owner, joint).unwrap();
            for tick in 0..60 * 60 {
                world.step(1).unwrap();
                let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
                for id in [joint.a, joint.b] {
                    let body = bodies.get(id).unwrap();
                    if let Err(error) = body.validate() {
                        panic!("{kind}, second {}: {error}: {body:?}", tick / 60);
                    }
                }
            }
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
            let [a, b] =
                [joint.a, joint.b].map(|id| Vec3::from_array(bodies.get(id).unwrap().position));
            assert!(a.y < -8000.0, "{kind}: still falling, {a}");
            assert!(a.distance(b) < 3.0, "{kind}: still joined, {a} {b}");
        }
    }

    #[test]
    fn a_tumbling_pair_with_plain_joints_falls_for_a_minute() {
        for (kind, mut joint) in kinds() {
            let mut world = World::default();
            crate::initialize(&mut world).unwrap();
            initialize(&mut world).unwrap();
            let mut add = |body: Body3d| {
                let id = world.spawn("box".into(), [0.0; 2], [0.0; 2]).unwrap();
                world.insert_component(id, BODY_COMPONENT, body).unwrap();
                id
            };
            joint.a = add(Body3d::rotating_box([0.0; 3], [0.25; 3]));
            let mut other = Body3d::rotating_box([0.7, 0.2, 0.0], [0.25; 3]);
            other.velocity = [1.0, 4.0, 2.0];
            other.angular.as_mut().unwrap().velocity = [3.0, 2.0, 9.0];
            joint.b = add(other);
            joint.anchor_a = [0.0; 3];
            joint.anchor_b = [-0.7, -0.2, 0.0];
            let owner = world.spawn("joint".into(), [0.0; 2], [0.0; 2]).unwrap();
            attach(&mut world, owner, joint).unwrap();
            for _ in 0..60 * 60 {
                world.step(1).unwrap();
                let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
                for (_, body) in bodies.unwrap().iter() {
                    let valid = body.validate();
                    assert!(valid.is_ok(), "{kind}: {valid:?} {body:?}");
                }
            }
        }
    }

    #[test]
    fn a_joint_torn_far_apart_keeps_speeds_in_range() {
        for (kind, joint) in kinds() {
            let mut bodies = [
                Body3d::rotating_box([0.0; 3], [0.4; 3]),
                Body3d::rotating_box([900.0, 40.0, -300.0], [0.4; 3]),
            ];
            let mut compiled = Compiled {
                owner: 1,
                a: 0,
                b: Some(1),
                joint,
                linear: 0.0,
                angular: 0.0,
            };
            compiled.drive(&mut bodies, 1.0 / 60.0);
            compiled.solve(&mut bodies, 1.0 / 60.0);
            for body in &bodies {
                body.validate()
                    .unwrap_or_else(|error| panic!("{kind}: {error}: {body:?}"));
            }
        }
    }
}
