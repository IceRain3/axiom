//! Box and sphere physics with optional angular dynamics, independent of graphics and agents.
#![forbid(unsafe_code)]

mod ccd;
mod chains;
pub mod character;
pub mod contacts;
mod convex;
mod geometry;
pub mod guard;
pub mod hull;
mod index;
pub mod joint3d;
pub mod joints;
mod memory;
pub mod parts;
mod party;
mod passes;
pub mod queries;
pub mod shapes;
mod solver;

use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_runtime::{Components, Entity, World};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Arc, LazyLock};

pub const BODY_COMPONENT: &str = "body3d";
pub const GRAVITY: f32 = -9.81;
pub(crate) const MAX_SPEED: f32 = 200.0;
pub(crate) const MAX_POSITION: f32 = 1e6;
pub const MAX_ANGULAR_SPEED: f32 = 200.0;

/// Boxes (oriented with angular state), spheres (extents equal the radius),
/// capsules (radius in X and Z, half the total height in Y, along local Y)
/// convex hulls (inside a box of `half_extents`) and static triangle meshes
/// (Mesh and Terrain, see [`shapes`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderShape {
    #[default]
    Box,
    Sphere,
    Capsule,
    Mesh,
    Terrain,
    /// The convex hull of a mesh (see [`hull`]): moves and turns.
    Convex,
    /// Nothing: a body without a collider of its own, which touches only
    /// with its [`parts`].
    None,
}

impl ColliderShape {
    pub fn is_box(&self) -> bool {
        *self == Self::Box
    }
}

/// World-space angular velocity (rad/s) and unit quaternion (x, y, z, w).
/// Dynamic spheres/boxes support rotation; static boxes permit fixed orientation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AngularMotion {
    pub orientation: [f32; 4],
    pub velocity: [f32; 3],
}

impl Default for AngularMotion {
    fn default() -> Self {
        Self {
            orientation: Quat::IDENTITY.to_array(),
            velocity: [0.0; 3],
        }
    }
}

impl AngularMotion {
    fn validate(&self) -> Result<()> {
        let q = Quat::from_array(self.orientation);
        if !q.is_finite()
            || (q.length_squared() - 1.0).abs() > 0.001
            || self
                .velocity
                .iter()
                .any(|v| !(-MAX_ANGULAR_SPEED..=MAX_ANGULAR_SPEED).contains(v))
        {
            return Err(Error("invalid angular motion".into()));
        }
        Ok(())
    }
}

/// How the friction or the bounciness of two colliders that touch become
/// one number. When the two are set differently, the later one here counts,
/// as in Unity.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    /// As it was before there was a choice: the square root of the product
    /// for friction, the smaller one for bounciness.
    #[default]
    Old,
    Average,
    Minimum,
    Multiply,
    Maximum,
}

impl Combine {
    pub fn is_old(&self) -> bool {
        *self == Self::Old
    }

    fn mix(self, a: f32, b: f32, old: f32) -> f32 {
        match self {
            Self::Old => old,
            Self::Average => (a + b) * 0.5,
            Self::Minimum => a.min(b),
            Self::Multiply => a * b,
            Self::Maximum => a.max(b),
        }
    }
}

/// More friction than this holds anything on anything.
pub const MAX_FRICTION: f32 = 100.0;

/// Collider membership and symmetric contact response mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollisionFilter {
    pub layers: u32,
    pub mask: u32,
}

impl Default for CollisionFilter {
    fn default() -> Self {
        Self {
            layers: 1,
            mask: u32::MAX,
        }
    }
}

impl CollisionFilter {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        if self.layers == 0 {
            return Err(Error("collider must belong to at least one layer".into()));
        }
        Ok(())
    }

    pub fn allows(self, other: Self) -> bool {
        self.mask & other.layers != 0 && other.mask & self.layers != 0
    }

    pub fn schema() -> Value {
        json!({"type":"object","additionalProperties":false,"properties":{
            "layers":{"type":"integer","minimum":1,"maximum":u32::MAX,"default":1},
            "mask":{"type":"integer","minimum":0,"maximum":u32::MAX,"default":u32::MAX}
        }})
    }
}

/// How the mass of a body of several colliders lies: worked out from their
/// volumes by the solver, None for a body of one shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weight {
    /// The centre of mass, in the frame of the body.
    pub centre: [f32; 3],
    /// The inverse inertia of one kilogram about it, in the same frame:
    /// xx, yy, zz, xy, xz, yz.
    pub inverse: [f32; 6],
}

impl Weight {
    fn turning(&self) -> Mat3 {
        let [xx, yy, zz, xy, xz, yz] = self.inverse;
        Mat3::from_cols_array(&[xx, xy, xz, xy, yy, yz, xz, yz, zz])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body3d {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub half_extents: [f32; 3],
    #[serde(default, skip_serializing_if = "ColliderShape::is_box")]
    pub shape: ColliderShape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angular: Option<AngularMotion>,
    /// Opt-in: it is stopped by whatever is on its way within a step.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ccd: bool,
    #[serde(default, skip_serializing_if = "CollisionFilter::is_default")]
    pub collision: CollisionFilter,
    /// Zero makes a body static; positive values are inverse mass.
    pub inverse_mass: f32,
    pub restitution: f32,
    pub friction: f32,
    #[serde(default, skip_serializing_if = "Combine::is_old")]
    pub friction_combine: Combine,
    #[serde(default, skip_serializing_if = "Combine::is_old")]
    pub bounce_combine: Combine,
    /// Multiplier of gravity for this body (0: floats, -1: falls up).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub gravity_scale: f32,
    /// Linear drag per second (air resistance); 0 keeps momentum.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub damping: f32,
    /// Overlaps are reported but never pushed apart (a trigger zone).
    #[serde(default, skip_serializing_if = "is_false")]
    pub trigger: bool,
    /// A body without mass that something other than physics moves (a
    /// kinematic Rigidbody, a character): it meets triggers, unlike the
    /// fixed colliders of the scene.
    #[serde(default, skip_serializing_if = "is_false")]
    pub kinematic: bool,
    /// Entity holding the triangles of a Mesh or Terrain shape.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub mesh: u32,
    /// Frozen axes: bits 0..2 position X/Y/Z, bits 3..5 rotation X/Y/Z.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub locks: u8,
    /// Angular drag per second.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub angular_damping: f32,
    /// Steps it has lain almost still (up to [`ASLEEP`]): then it rests
    /// until something pushes it. Kept by the solver.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub rest: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<Weight>,
}

/// Steps after which a lying body that hardly moves is stopped: half a
/// second. Before that even a weak force has made it faster.
pub(crate) const ASLEEP: u8 = 30;

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

/// Position X/Y/Z and rotation X/Y/Z lock bits of [`Body3d::locks`].
pub mod lock {
    pub const POSITION: [u8; 3] = [1, 2, 4];
    pub const ROTATION: [u8; 3] = [8, 16, 32];
    pub const ALL_ROTATION: u8 = 8 | 16 | 32;
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl Body3d {
    pub fn dynamic(position: [f32; 3], half_extents: [f32; 3]) -> Self {
        Self {
            position,
            velocity: [0.0; 3],
            half_extents,
            shape: ColliderShape::Box,
            angular: None,
            ccd: false,
            collision: CollisionFilter::default(),
            inverse_mass: 1.0,
            restitution: 0.15,
            friction: 0.6,
            friction_combine: Combine::Old,
            bounce_combine: Combine::Old,
            gravity_scale: 1.0,
            damping: 0.0,
            trigger: false,
            kinematic: false,
            mesh: 0,
            locks: 0,
            angular_damping: 0.0,
            rest: 0,
            weight: None,
        }
    }

    pub fn fixed(position: [f32; 3], half_extents: [f32; 3]) -> Self {
        Self {
            inverse_mass: 0.0,
            ..Self::dynamic(position, half_extents)
        }
    }

    pub fn dynamic_sphere(position: [f32; 3], radius: f32) -> Self {
        Self {
            shape: ColliderShape::Sphere,
            ..Self::dynamic(position, [radius; 3])
        }
    }

    pub fn rolling_sphere(position: [f32; 3], radius: f32) -> Self {
        Self {
            angular: Some(AngularMotion::default()),
            ..Self::dynamic_sphere(position, radius)
        }
    }

    pub fn rotating_box(position: [f32; 3], half_extents: [f32; 3]) -> Self {
        Self {
            angular: Some(AngularMotion::default()),
            ..Self::dynamic(position, half_extents)
        }
    }

    pub fn fixed_oriented_box(
        position: [f32; 3],
        half_extents: [f32; 3],
        orientation: [f32; 4],
    ) -> Result<Self> {
        let body = Self {
            angular: Some(AngularMotion {
                orientation,
                ..Default::default()
            }),
            ..Self::fixed(position, half_extents)
        };
        body.validate()?;
        Ok(body)
    }

    pub fn orientation(&self) -> Quat {
        self.angular.map_or(Quat::IDENTITY, |state| {
            Quat::from_array(state.orientation).normalize()
        })
    }

    /// Its energy of motion.
    pub(crate) fn motion(&self) -> f32 {
        if self.inverse_mass == 0.0 {
            return 0.0;
        }
        let straight = Vec3::from_array(self.velocity).length_squared() / self.inverse_mass;
        let turning = self.angular.map_or(0.0, |angular| {
            let speed = Vec3::from_array(angular.velocity);
            // How it answers to a torque, turned around.
            let answer = |axis| self.angular_response(axis, self.inverse_mass);
            let answers = glam::Mat3::from_cols(answer(Vec3::X), answer(Vec3::Y), answer(Vec3::Z));
            let inertia = answers.inverse();
            if inertia.is_finite() {
                speed.dot(inertia * speed)
            } else {
                0.0
            }
        });
        (straight + turning) * 0.5
    }

    /// Where the mass of the body is, in the world. It turns around this
    /// point, and [`Self::velocity`] is the speed of it.
    pub fn centre_of_mass(&self) -> Vec3 {
        let position = Vec3::from_array(self.position);
        match &self.weight {
            Some(weight) => position + self.orientation() * Vec3::from_array(weight.centre),
            None => position,
        }
    }

    /// Turn the body around its centre of mass.
    pub(crate) fn turn_to(&mut self, orientation: Quat) {
        let centre = self.centre_of_mass();
        if let Some(angular) = &mut self.angular {
            angular.orientation = orientation.normalize().to_array();
        }
        if let Some(weight) = &self.weight {
            let arm = self.orientation() * Vec3::from_array(weight.centre);
            self.position = (centre - arm).to_array();
        }
    }

    /// The friction between two colliders.
    pub(crate) fn friction_with(&self, other: &Self) -> f32 {
        let (a, b) = (self.friction, other.friction);
        let combine = self.friction_combine.max(other.friction_combine);
        combine.mix(a, b, (a * b).sqrt())
    }

    /// How much of the speed two colliders part with that they met with.
    pub(crate) fn bounce_with(&self, other: &Self) -> f32 {
        let (a, b) = (self.restitution, other.restitution);
        let combine = self.bounce_combine.max(other.bounce_combine);
        combine.mix(a, b, a.min(b))
    }

    /// Take the material of another body.
    pub(crate) fn feel_like(&mut self, other: &Self) {
        self.friction = other.friction;
        self.restitution = other.restitution;
        self.friction_combine = other.friction_combine;
        self.bounce_combine = other.bounce_combine;
    }

    pub(crate) fn oriented_box(&self) -> bool {
        self.shape == ColliderShape::Box && self.angular.is_some()
    }

    /// 1 for free linear axes, 0 for frozen ones.
    pub(crate) fn linear_mask(&self) -> Vec3 {
        Vec3::from_array(lock::POSITION.map(|bit| f32::from(u8::from(self.locks & bit == 0))))
    }

    /// 1 for free rotation axes, 0 for frozen ones.
    pub(crate) fn angular_mask(&self) -> Vec3 {
        Vec3::from_array(lock::ROTATION.map(|bit| f32::from(u8::from(self.locks & bit == 0))))
    }

    /// Zero frozen velocity components (after any velocity change).
    pub(crate) fn enforce_locks(&mut self) {
        if self.locks == 0 {
            return;
        }
        self.velocity = (Vec3::from_array(self.velocity) * self.linear_mask()).to_array();
        let mask = self.angular_mask();
        if let Some(angular) = &mut self.angular {
            angular.velocity = (Vec3::from_array(angular.velocity) * mask).to_array();
        }
    }

    /// Keep the speeds within what a body may have. Joints pull harder than
    /// any speed limit when they are far out of place.
    pub(crate) fn limit_speed(&mut self) {
        let limit = |value: f32| value.clamp(-MAX_SPEED, MAX_SPEED);
        self.velocity = self.velocity.map(limit);
        if let Some(angular) = &mut self.angular {
            let limit = |value: f32| value.clamp(-MAX_ANGULAR_SPEED, MAX_ANGULAR_SPEED);
            angular.velocity = angular.velocity.map(limit);
        }
    }

    /// Apply an impulse at a world point: linear and (with rotation) angular.
    pub fn apply_impulse_at(&mut self, impulse: Vec3, point: Vec3) {
        self.push_at(impulse, point);
        self.rest = 0;
        self.limit_speed();
    }

    /// [`Self::apply_impulse_at`] without the speed limits.
    pub(crate) fn push_at(&mut self, impulse: Vec3, point: Vec3) {
        if self.inverse_mass == 0.0 || !impulse.is_finite() {
            return;
        }
        self.velocity = (Vec3::from_array(self.velocity) + impulse * self.inverse_mass).to_array();
        let offset = point - self.centre_of_mass();
        let change = self.angular_response(offset.cross(impulse), self.inverse_mass);
        if let Some(angular) = &mut self.angular {
            angular.velocity = (Vec3::from_array(angular.velocity) + change).to_array();
        }
        self.enforce_locks();
    }

    pub fn fixed_sphere(position: [f32; 3], radius: f32) -> Self {
        Self {
            inverse_mass: 0.0,
            ..Self::dynamic_sphere(position, radius)
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.collision.validate()?;
        let within = |what: &str, values: &[f32], low: f32, high: f32| match values
            .iter()
            .find(|value| !(low..=high).contains(*value))
        {
            Some(value) => Err(Error(format!(
                "{what} of a body is from {low} to {high}, not {value}"
            ))),
            None => Ok(()),
        };
        if let Some(speed) = self
            .velocity
            .iter()
            .find(|v| !(-MAX_SPEED..=MAX_SPEED).contains(*v))
        {
            return Err(Error(format!(
                "the speed of a body is at most {MAX_SPEED} metres a second along an axis, not {speed}: for a bullet use ctx.raycast, or make the world smaller"
            )));
        }
        within("the place", &self.position, -MAX_POSITION, MAX_POSITION)?;
        within("half the size", &self.half_extents, 0.005, 500.0)?;
        within("angular_damping", &[self.angular_damping], 0.0, 100.0)?;
        within("the inverse mass", &[self.inverse_mass], 0.0, 1000.0)?;
        within("bounciness", &[self.restitution], 0.0, 1.0)?;
        within("gravity_scale", &[self.gravity_scale], -10.0, 10.0)?;
        within("damping", &[self.damping], 0.0, 100.0)?;
        let half = self.half_extents;
        if self.shape == ColliderShape::Sphere && half != [half[0]; 3] {
            return Err(Error("a sphere is as large every way".into()));
        }
        if self.shape == ColliderShape::Capsule && (half[2] != half[0] || half[1] < half[0]) {
            return Err(Error(
                "a capsule is as wide as deep, and at least as high".into(),
            ));
        }
        if shapes::is_mesh(self.shape) && self.inverse_mass != 0.0 {
            return Err(Error(
                "a body of triangles does not move; one of a convex mesh does".into(),
            ));
        }
        if (shapes::is_mesh(self.shape) || self.shape == ColliderShape::Convex) && self.mesh == 0 {
            return Err(Error("the collider has no mesh".into()));
        }
        if self.locks > 63 {
            return Err(Error("unknown locks of a body".into()));
        }
        if self.inverse_mass == 0.0 && self.velocity != [0.0; 3] {
            return Err(Error("a body that does not move has no speed".into()));
        }
        if self.weight.is_some_and(|weight| {
            let numbers = weight.centre.iter().chain(&weight.inverse);
            !numbers.into_iter().all(|number| number.is_finite())
        }) {
            return Err(Error("invalid weight of a body".into()));
        }
        if !(0.0..=MAX_FRICTION).contains(&self.friction) {
            return Err(Error(format!(
                "friction is from 0 to {MAX_FRICTION}, not {}",
                self.friction
            )));
        }
        // A kinematic one keeps it for when it is free again.
        let moves = self.inverse_mass > 0.0 || self.kinematic;
        if self.ccd && !moves {
            return Err(Error("CCD requires a dynamic body".into()));
        }
        if let Some(angular) = self.angular {
            if self.inverse_mass == 0.0
                && (shapes::is_mesh(self.shape) || angular.velocity != [0.0; 3])
            {
                return Err(Error(
                    "a body that does not move cannot turn, and triangles have no turn".into(),
                ));
            }
            angular.validate()?;
        }
        Ok(())
    }

    /// Inverse moment of inertia of a uniform solid sphere, 5/(2*m*r^2).
    /// Disabled rotation and boxes have no scalar sphere inertia; use
    /// inverse_inertia_vector for the full world-space response.
    pub fn inverse_inertia(&self) -> f32 {
        if self.angular.is_some() && self.shape == ColliderShape::Sphere {
            2.5 * self.inverse_mass / self.half_extents[0].powi(2)
        } else {
            0.0
        }
    }

    /// Apply the world-space inverse inertia tensor to a torque vector.
    pub fn inverse_inertia_vector(&self, torque: Vec3) -> Vec3 {
        self.angular_response(torque, self.inverse_mass)
    }

    pub(crate) fn angular_response(&self, torque: Vec3, inverse_mass: f32) -> Vec3 {
        if self.angular.is_none() || inverse_mass == 0.0 {
            return Vec3::ZERO;
        }
        if let Some(weight) = &self.weight {
            let rotation = self.orientation();
            let turned = weight.turning() * (rotation.conjugate() * torque);
            return rotation * turned * inverse_mass * self.angular_mask();
        }
        let e = Vec3::from_array(self.half_extents);
        if matches!(self.shape, ColliderShape::Sphere | ColliderShape::None) {
            return torque * (2.5 * inverse_mass / e.x.powi(2)) * self.angular_mask();
        }
        let rotation = self.orientation();
        // Boxes; capsules use their bounding box (an approximation).
        let diagonal = Vec3::new(
            3.0 * inverse_mass / (e.y * e.y + e.z * e.z),
            3.0 * inverse_mass / (e.x * e.x + e.z * e.z),
            3.0 * inverse_mass / (e.x * e.x + e.y * e.y),
        );
        let response = rotation * ((rotation.conjugate() * torque) * diagonal);
        if self.locks & lock::ALL_ROTATION == 0 {
            response
        } else {
            response * self.angular_mask()
        }
    }

    /// How it answers to pushes, all at once.
    pub(crate) fn answers(&self) -> passes::Answers {
        let answer = |axis| self.angular_response(axis, self.inverse_mass);
        passes::Answers {
            weight: self.linear_mask() * self.inverse_mass,
            turning: glam::Mat3::from_cols(answer(Vec3::X), answer(Vec3::Y), answer(Vec3::Z)),
        }
    }

    pub fn apply_angular_impulse(&mut self, impulse: [f32; 3]) -> Result<()> {
        self.validate()?;
        if impulse.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
            return Err(Error("invalid angular impulse".into()));
        }
        if self.inverse_mass == 0.0 {
            return Err(Error(
                "cannot apply angular impulse to a static body".into(),
            ));
        }
        let mut next = *self;
        let change = next.inverse_inertia_vector(Vec3::from_array(impulse));
        let angular = next
            .angular
            .as_mut()
            .ok_or_else(|| Error("angular motion is disabled".into()))?;
        angular.velocity = (Vec3::from_array(angular.velocity) + change).to_array();
        next.validate()?;
        *self = next;
        Ok(())
    }

    pub fn schema() -> Value {
        let vector = |min: f32, max: f32| {
            json!({
                "type": "array", "minItems": 3, "maxItems": 3,
                "items": {"type": "number", "minimum": min, "maximum": max}
            })
        };
        json!({
            "type": "object", "additionalProperties": false,
            "required": ["position", "velocity", "half_extents", "inverse_mass", "restitution", "friction"],
            "properties": {
                "position": vector(-MAX_POSITION, MAX_POSITION),
                "velocity": vector(-MAX_SPEED, MAX_SPEED),
                "half_extents": vector(0.005, 500.0),
                "shape": {"type": "string", "enum": ["box", "sphere", "capsule", "mesh", "terrain", "convex", "none"], "default": "box", "description": "Sphere requires all half_extents equal to its radius; a capsule has radius X = Z and half height Y >= radius along local Y; mesh and terrain are static and name their triangles' entity in mesh; convex is the hull of such, and moves; none touches nothing."},
                "angular": {"anyOf": [{"type":"null"}, {"type":"object", "additionalProperties":false, "required":["orientation","velocity"], "properties":{"orientation":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number","minimum":-1.001,"maximum":1.001}}, "velocity":vector(-MAX_ANGULAR_SPEED, MAX_ANGULAR_SPEED)}}], "description":"Optional rotation for dynamic spheres/boxes and fixed orientation for static boxes; quaternion XYZW must be unit length."},
                "ccd": {"type":"boolean","default":false,"description":"Look for what is on the way of a fast body within a step."},
                "collision": CollisionFilter::schema(),
                "inverse_mass": {"type": "number", "minimum": 0, "maximum": 1000},
                "restitution": {"type": "number", "minimum": 0, "maximum": 1},
                "friction": {"type": "number", "minimum": 0, "maximum": MAX_FRICTION},
                "friction_combine": {"type": "string", "enum": ["old", "average", "minimum", "multiply", "maximum"], "default": "old", "description": "How it is put together with that of the other collider; the later one of the two counts."},
                "bounce_combine": {"type": "string", "enum": ["old", "average", "minimum", "multiply", "maximum"], "default": "old"},
                "gravity_scale": {"type": "number", "minimum": -10, "maximum": 10, "default": 1},
                "damping": {"type": "number", "minimum": 0, "maximum": 100, "default": 0},
                "trigger": {"type": "boolean", "default": false, "description": "Report overlaps without pushing bodies apart."},
                "kinematic": {"type": "boolean", "default": false, "description": "A body without mass that is moved from outside: triggers report it."},
                "mesh": {"type": "integer", "minimum": 0, "maximum": u32::MAX, "default": 0, "description": "Entity holding collider_mesh triangles (mesh and terrain shapes)."},
                "locks": {"type": "integer", "minimum": 0, "maximum": 63, "default": 0, "description": "Frozen axes: bits 0-2 position X/Y/Z, 3-5 rotation X/Y/Z."},
                "angular_damping": {"type": "number", "minimum": 0, "maximum": 100, "default": 0},
                "rest": {"type": "integer", "minimum": 0, "maximum": 255, "default": 0, "description": "Steps the body has lain almost still; kept by the solver."},
                "weight": {"anyOf": [{"type":"null"}, {"type":"object", "additionalProperties":false, "required":["centre","inverse"], "properties":{"centre":vector(-MAX_POSITION, MAX_POSITION), "inverse":{"type":"array","minItems":6,"maxItems":6,"items":{"type":"number"}}}}], "description": "How the mass of a body of several colliders lies; kept by the solver."}
            }
        })
    }

    pub fn apply_impulse(&mut self, impulse: [f32; 3]) -> Result<()> {
        if self.inverse_mass == 0.0 {
            return Err(Error("cannot apply impulse to a static body".into()));
        }
        if impulse.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
            return Err(Error("invalid impulse".into()));
        }
        let mut next = *self;
        next.velocity = (Vec3::from_array(self.velocity)
            + Vec3::from_array(impulse) * self.inverse_mass)
            .to_array();
        next.validate()?;
        *self = next;
        Ok(())
    }
}

fn physics_system(_: &[Entity], components: &mut Components, dt: f64) {
    let dt = dt as f32;
    let shapes = shapes::Shapes::from_components(components);
    let parts = parts::compile(components);
    let distance = match components.columns_read_write::<joints::DistanceJoint, Body3d>(
        joints::DISTANCE_COMPONENT,
        BODY_COMPONENT,
    ) {
        Ok((joints, bodies)) => joints::compile(joints, bodies),
        Err(_) => Vec::new(),
    };
    if let Ok((joints, bodies)) =
        components.columns_mut::<joint3d::Joint3d, Body3d>(joint3d::JOINT_COMPONENT, BODY_COMPONENT)
    {
        let mut compiled = joint3d::compile(joints, bodies);
        step_indexed(bodies, dt, &distance, &mut compiled, parts, &shapes);
        joint3d::write_back(joints, &compiled, dt);
    } else if let Ok(column) = components.column_mut::<Body3d>(BODY_COMPONENT) {
        step_indexed(column, dt, &distance, &mut [], parts, &shapes);
    }
}

/// Step the bodies with the index that is kept beside them.
fn step_indexed(
    column: &mut axiom_runtime::Column<Body3d>,
    dt: f32,
    distance: &[joints::Constraint],
    joints: &mut [joint3d::Compiled],
    parts: Vec<parts::Compiled>,
    shapes: &shapes::Shapes,
) {
    column.step_some(
        |index: &mut index::BodyIndex, memory: &mut memory::Memory, changes, ids, bodies| {
            index.sync(bodies, changes);
            let rests = |body: &Body3d| body.rest > ASLEEP && !body.kinematic;
            // The parts of bodies go with them.
            let mut moved: Vec<usize> = parts.iter().map(|part| part.place()).collect();
            let awake = index.movers.iter().filter(|at| !rests(&bodies[**at]));
            moved.extend(awake);
            let slept: Vec<usize> = index
                .movers
                .iter()
                .copied()
                .filter(|at| rests(&bodies[*at]))
                .collect();
            let ties = solver::Ties {
                distance,
                joints,
                parts,
            };
            solver::step_full((ids, bodies), dt, ties, shapes, index, memory);
            moved.extend(slept.into_iter().filter(|at| !rests(&bodies[*at])));
            ((), moved)
        },
    );
}

/// Change the entity ids that bodies, joints and parts of colliders name,
/// for a world whose entities get other ids.
pub fn renumber(world: &mut World, id: impl Fn(u32) -> u32) {
    let id = |entity: u32| if entity == 0 { 0 } else { id(entity) };
    let components = world.components_mut();
    if let Ok(bodies) = components.column_mut::<Body3d>(BODY_COMPONENT) {
        for body in bodies.values_mut() {
            body.mesh = id(body.mesh);
        }
    }
    if let Ok(joints) = components.column_mut::<joint3d::Joint3d>(joint3d::JOINT_COMPONENT) {
        for joint in joints.values_mut() {
            (joint.a, joint.b) = (id(joint.a), id(joint.b));
        }
    }
    if let Ok(joints) = components.column_mut::<joints::DistanceJoint>(joints::DISTANCE_COMPONENT) {
        for joint in joints.values_mut() {
            (joint.a, joint.b) = (id(joint.a), id(joint.b));
        }
    }
    if let Ok(parts) = components.column_mut::<parts::ColliderPart>(parts::PART_COMPONENT) {
        for part in parts.values_mut() {
            part.owner = id(part.owner);
        }
    }
}

pub fn initialize(world: &mut World) -> Result<()> {
    // Every small game a component is made in asks for it.
    static SCHEMA: LazyLock<Arc<Value>> = LazyLock::new(|| Body3d::schema().into());
    world.register_component_system(
        BODY_COMPONENT,
        SCHEMA.clone(),
        Body3d::validate,
        "physics3d",
        physics_system,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Impulse {
    id: u32,
    impulse: [f32; 3],
}

fn empty(input: &Value) -> Result<()> {
    if input.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        Err(Error("expected an empty object".into()))
    }
}

pub struct PhysicsPlugin;

impl Plugin for PhysicsPlugin {
    fn name(&self) -> &'static str {
        "physics"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["world"]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        queries::register(context)?;
        let empty_schema = json!({"type": "object", "additionalProperties": false});
        context.command(
            "initialize",
            "Register native body3d and the fixed-step physics system.",
            empty_schema.clone(),
            json!({"type": "object", "required": ["component"], "properties": {
                "component": {"const": BODY_COMPONENT}
            }}),
            |services, input| {
                empty(&input)?;
                let world = services
                    .get_mut::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                initialize(world)?;
                Ok(json!({"component": BODY_COMPONENT}))
            },
        )?;
        context.command(
            "impulse",
            "Apply an instantaneous linear impulse to a dynamic body.",
            json!({"type": "object", "additionalProperties": false, "required": ["id", "impulse"],
                "properties": {"id": {"type": "integer", "minimum": 1, "maximum": u32::MAX},
                    "impulse": {"type": "array", "minItems": 3, "maxItems": 3,
                        "items": {"type": "number", "minimum": -1e6, "maximum": 1e6}}}}),
            Body3d::schema(),
            |services, input| {
                let input: Impulse =
                    serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                let world = services
                    .get_mut::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                let body = world
                    .components_mut()
                    .column_mut::<Body3d>(BODY_COMPONENT)?
                    .get_mut(input.id)
                    .ok_or_else(|| Error("entity has no body3d".into()))?;
                body.apply_impulse(input.impulse)?;
                Ok(json!(body))
            },
        )?;
        context.command(
            "angular_impulse",
            "Apply a world-space angular impulse to a rotation-enabled dynamic body.",
            json!({"type": "object", "additionalProperties": false, "required": ["id", "impulse"],
                "properties": {"id": {"type": "integer", "minimum": 1, "maximum": u32::MAX},
                    "impulse": {"type": "array", "minItems": 3, "maxItems": 3,
                        "items": {"type": "number", "minimum": -1e6, "maximum": 1e6}}}}),
            Body3d::schema(),
            |services, input| {
                let input: Impulse =
                    serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                let world = services
                    .get_mut::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                let body = world
                    .components_mut()
                    .column_mut::<Body3d>(BODY_COMPONENT)?
                    .get_mut(input.id)
                    .ok_or_else(|| Error("entity has no body3d".into()))?;
                body.apply_angular_impulse(input.impulse)?;
                Ok(json!(body))
            },
        )?;
        context.read_command(
            "stats",
            "Count registered bodies by mass and shape and report the fixed gravity.",
            empty_schema,
            json!({"type": "object", "required": ["dynamic", "static", "gravity", "boxes", "spheres"],
                "properties": {"dynamic": {"type": "integer"}, "static": {"type": "integer"},
                    "gravity": {"type": "number"}, "boxes": {"type": "integer"}, "spheres": {"type": "integer"}}}),
            |services, input| {
                empty(&input)?;
                let world = services
                    .get::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                let column = world.components().column::<Body3d>(BODY_COMPONENT)?;
                let mut dynamic = 0;
                let mut fixed = 0;
                let mut spheres = 0;
                for (_, body) in column.iter() {
                    if body.shape == ColliderShape::Sphere {
                        spheres += 1;
                    }
                    if body.inverse_mass == 0.0 {
                        fixed += 1;
                    } else {
                        dynamic += 1;
                    }
                }
                Ok(json!({"dynamic": dynamic, "static": fixed, "gravity": GRAVITY, "boxes": dynamic + fixed - spheres, "spheres": spheres}))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use axiom_runtime::RuntimePlugin;

    fn spawn(world: &mut World, body: Body3d) -> u32 {
        let id = world.spawn("box".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    #[test]
    fn what_a_body_cannot_be_is_told_with_the_limit() {
        let body = || Body3d::rotating_box([0.0; 3], [0.5; 3]);
        let told = |change: &dyn Fn(&mut Body3d)| {
            let mut body = body();
            change(&mut body);
            body.validate().unwrap_err().0
        };
        body().validate().unwrap();
        let fast = told(&|body| body.velocity = [0.0, 300.0, 0.0]);
        assert!(
            fast.contains("at most 200") && fast.contains("not 300"),
            "{fast}"
        );
        assert!(told(&|body| body.velocity[1] = f32::NAN).contains("not NaN"));
        let far = told(&|body| body.position[2] = 3e6);
        assert!(far.contains("1000000") && far.contains("3000000"), "{far}");
        assert!(told(&|body| body.half_extents[0] = 0.001).contains("0.005 to 500, not 0.001"));
        assert!(
            told(&|body| body.restitution = 2.0).contains("bounciness of a body is from 0 to 1")
        );
        assert!(told(&|body| body.damping = -1.0).contains("not -1"));
        assert!(told(&|body| body.shape = ColliderShape::Convex).contains("no mesh"));
    }

    #[test]
    fn gravity_scale_damping_and_triggers() {
        let mut floating = Body3d::dynamic([0.0, 5.0, 0.0], [0.5; 3]);
        floating.gravity_scale = 0.0;
        let mut falling = Body3d::dynamic([3.0, 5.0, 0.0], [0.5; 3]);
        falling.damping = 2.0;
        let mut free = Body3d::dynamic([6.0, 5.0, 0.0], [0.5; 3]);
        free.damping = 0.0;
        let mut zone = Body3d::fixed([0.0, 3.0, 0.0], [2.0, 0.5, 2.0]);
        zone.trigger = true;
        let mut bodies = [floating, falling, free, zone];
        for _ in 0..60 {
            solver::step_with_joints(&mut bodies, 1.0 / 60.0, &[]);
        }
        assert_eq!(bodies[0].position[1], 5.0);
        assert!(
            bodies[1].velocity[1] > bodies[2].velocity[1],
            "drag slows the fall"
        );
        // The floating body would rest on the zone if it were solid; a
        // falling body passes through it.
        let mut through = Body3d::dynamic([0.0, 5.0, 0.0], [0.5; 3]);
        through.velocity = [0.0, -6.0, 0.0];
        let mut bodies = [through, zone];
        for _ in 0..60 {
            solver::step_with_joints(&mut bodies, 1.0 / 60.0, &[]);
        }
        assert!(bodies[0].position[1] < 2.0, "{}", bodies[0].position[1]);
        let mut wrong = Body3d::dynamic([0.0; 3], [0.5; 3]);
        wrong.gravity_scale = 20.0;
        assert!(wrong.validate().is_err());
    }

    fn body(world: &World, id: u32) -> Body3d {
        *world
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get(id)
            .unwrap()
    }

    #[test]
    fn gravity_and_rollback_are_part_of_world_step() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let id = spawn(&mut world, Body3d::dynamic([0.0, 10.0, 0.0], [0.5; 3]));
        let checkpoint = world.checkpoint().unwrap();
        world.step(60).unwrap();
        let fallen = body(&world, id);
        assert!((fallen.velocity[1] - GRAVITY).abs() < 0.001);
        assert!(fallen.position[1] < 5.2 && fallen.position[1] > 4.9);
        world.rollback(checkpoint).unwrap();
        assert_eq!(body(&world, id).position, [0.0, 10.0, 0.0]);
        world.step(60).unwrap();
        assert_eq!(body(&world, id), fallen);
    }

    #[test]
    fn floor_contact_and_static_body() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let floor = spawn(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]),
        );
        let id = spawn(&mut world, Body3d::dynamic([0.0, 3.0, 0.0], [0.5; 3]));
        world.step(120).unwrap();
        assert!((body(&world, id).position[1] - 0.5).abs() < 0.01);
        assert!(body(&world, id).velocity[1].abs() < 0.01);
        assert_eq!(body(&world, floor).position, [0.0, -0.5, 0.0]);
    }

    #[test]
    fn dynamic_collision_transfers_momentum() {
        let mut a = Body3d::dynamic([-0.45, 0.0, 0.0], [0.5; 3]);
        let mut b = Body3d::dynamic([0.45, 0.0, 0.0], [0.5; 3]);
        a.velocity[0] = 2.0;
        a.restitution = 1.0;
        b.restitution = 1.0;
        let mut bodies = [a, b];
        solver::step(&mut bodies, 1.0 / 60.0);
        assert!(bodies[0].velocity[0].abs() < 0.001);
        assert!((bodies[1].velocity[0] - 2.0).abs() < 0.001);
        assert!(bodies[1].position[0] - bodies[0].position[0] >= 0.999);
    }

    #[test]
    fn angular_inertia_impulse_and_validation() {
        let mut sphere = Body3d::rolling_sphere([0.0; 3], 0.5);
        assert_eq!(sphere.inverse_inertia(), 10.0);
        sphere.apply_angular_impulse([0.0, 0.1, 0.0]).unwrap();
        assert_eq!(sphere.angular.unwrap().velocity, [0.0, 1.0, 0.0]);
        let old = sphere;
        assert!(sphere.apply_angular_impulse([0.0, 1000.0, 0.0]).is_err());
        assert_eq!(sphere, old);
        sphere.inverse_mass = 0.0;
        assert!(sphere.validate().is_err());
        sphere = old;
        sphere.inverse_mass = 0.0;
        assert!(sphere.validate().is_err());
        sphere = old;
        sphere.angular.as_mut().unwrap().orientation = [0.0; 4];
        assert!(sphere.validate().is_err());
        let mut legacy = Body3d::dynamic_sphere([0.0; 3], 0.5);
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("angular")
            .is_none());
        assert!(legacy.apply_angular_impulse([0.0, 1.0, 0.0]).is_err());
    }

    #[test]
    fn angular_orientation_and_checkpoint_replay() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let mut sphere = Body3d::rolling_sphere([0.0, 20.0, 0.0], 0.5);
        sphere.apply_angular_impulse([0.0, 0.1, 0.0]).unwrap();
        let id = spawn(&mut world, sphere);
        let checkpoint = world.checkpoint().unwrap();
        world.step(60).unwrap();
        let rotated = body(&world, id);
        let q = Quat::from_array(rotated.angular.unwrap().orientation);
        assert!(q.dot(Quat::from_rotation_y(1.0)).abs() > 0.99999);
        assert!(rotated.validate().is_ok());
        world.rollback(checkpoint).unwrap();
        assert_eq!(body(&world, id), sphere);
        world.step(60).unwrap();
        assert_eq!(body(&world, id), rotated);
    }

    #[test]
    fn floor_friction_converts_slide_into_roll() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        spawn(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]),
        );
        let mut sphere = Body3d::rolling_sphere([0.0, 0.5, 0.0], 0.5);
        sphere.velocity[0] = 2.0;
        let id = spawn(&mut world, sphere);
        world.step(120).unwrap();
        let rolling = body(&world, id);
        let omega = rolling.angular.unwrap().velocity;
        assert!(omega[2] < -1.0);
        assert!((rolling.velocity[0] - 10.0 / 7.0).abs() < 0.02);
        assert!((rolling.velocity[0] + omega[2] * 0.5).abs() < 0.02);
        assert!(rolling.validate().is_ok());
    }

    #[test]
    fn ccd_is_optional_and_validated() {
        let mut sphere = Body3d::dynamic_sphere([0.0; 3], 0.2);
        assert!(serde_json::to_value(sphere).unwrap().get("ccd").is_none());
        sphere.ccd = true;
        assert!(sphere.validate().is_ok());
        assert_eq!(serde_json::to_value(sphere).unwrap()["ccd"], true);
        let mut invalid = sphere;
        invalid.shape = ColliderShape::Box;
        assert!(invalid.validate().is_ok());
        invalid = sphere;
        invalid.inverse_mass = 0.0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn ccd_prevents_tunneling_and_replays() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        spawn(&mut world, Body3d::fixed([0.0, 0.0, 0.0], [0.04, 5.0, 5.0]));
        let mut fast = Body3d::dynamic_sphere([-1.5, 1.0, 0.0], 0.2);
        fast.velocity = [180.0, 0.0, 0.0];
        fast.restitution = 0.0;
        fast.ccd = true;
        let protected = spawn(&mut world, fast);
        fast.ccd = false;
        fast.position[2] = 2.0;
        let discrete = spawn(&mut world, fast);
        let checkpoint = world.checkpoint().unwrap();
        world.step(1).unwrap();
        let stopped = body(&world, protected);
        assert!((stopped.position[0] + 0.24).abs() < 0.001);
        assert!(stopped.velocity[0].abs() < 0.001);
        assert!(body(&world, discrete).position[0] > 1.0);
        world.rollback(checkpoint).unwrap();
        world.step(1).unwrap();
        assert_eq!(body(&world, protected), stopped);
    }

    #[test]
    fn ccd_preserves_tangential_motion_on_floor() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        let mut floor = Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]);
        floor.friction = 0.0;
        spawn(&mut world, floor);
        let mut sphere = Body3d::dynamic_sphere([0.0, 0.5, 0.0], 0.5);
        sphere.ccd = true;
        sphere.velocity = [3.0, 0.0, 0.0];
        let id = spawn(&mut world, sphere);
        world.step(60).unwrap();
        let result = body(&world, id);
        assert!((result.position[0] - 3.0).abs() < 0.001);
        assert!((result.position[1] - 0.5).abs() < 0.001);
        assert!(result.validate().is_ok());
    }

    #[test]
    fn sphere_validation_and_legacy_json() {
        let legacy = Body3d::dynamic([0.0; 3], [0.5; 3]);
        let json = serde_json::to_value(legacy).unwrap();
        assert!(json.get("shape").is_none());
        assert_eq!(serde_json::from_value::<Body3d>(json).unwrap(), legacy);
        let mut sphere = Body3d::dynamic_sphere([0.0; 3], 0.5);
        assert!(sphere.validate().is_ok());
        assert_eq!(serde_json::to_value(sphere).unwrap()["shape"], "sphere");
        sphere.half_extents[2] = 0.75;
        assert!(sphere.validate().is_err());
        assert!(Body3d::fixed_sphere([0.0; 3], f32::NAN).validate().is_err());
    }

    #[test]
    fn sphere_floor_and_checkpoint_replay() {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        spawn(
            &mut world,
            Body3d::fixed([0.0, -0.5, 0.0], [10.0, 0.5, 10.0]),
        );
        let id = spawn(&mut world, Body3d::dynamic_sphere([0.0, 3.0, 0.0], 0.5));
        let checkpoint = world.checkpoint().unwrap();
        world.step(120).unwrap();
        let settled = body(&world, id);
        assert!((settled.position[1] - 0.5).abs() < 0.01);
        assert!(settled.velocity[1].abs() < 0.01);
        world.rollback(checkpoint).unwrap();
        assert_eq!(body(&world, id).shape, ColliderShape::Sphere);
        world.step(120).unwrap();
        assert_eq!(body(&world, id), settled);
    }

    #[test]
    fn sphere_collision_transfers_momentum() {
        let mut a = Body3d::dynamic_sphere([-0.45, 0.0, 0.0], 0.5);
        let mut b = Body3d::dynamic_sphere([0.45, 0.0, 0.0], 0.5);
        a.velocity[0] = 2.0;
        a.restitution = 1.0;
        b.restitution = 1.0;
        let mut bodies = [a, b];
        solver::step(&mut bodies, 1.0 / 60.0);
        assert!(bodies[0].velocity[0].abs() < 0.001);
        assert!((bodies[1].velocity[0] - 2.0).abs() < 0.001);
    }

    #[test]
    fn initialization_conflict_leaves_no_partial_system() {
        let mut world = World::default();
        world
            .register_kind(BODY_COMPONENT, axiom_runtime::ComponentKind::Bool)
            .unwrap();
        assert!(initialize(&mut world).is_err());
        assert_eq!(world.system_names(), vec!["movement"]);
    }

    #[test]
    fn reflected_angular_impulse() {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(PhysicsPlugin)
            .unwrap();
        engine.invoke("physics.initialize", json!({})).unwrap();
        let id = engine
            .invoke("world.spawn", json!({"name":"rolling sphere"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        engine.invoke("world.set_component", json!({"id":id,"component":BODY_COMPONENT,"value":Body3d::rolling_sphere([0.0; 3],0.5)})).unwrap();
        let value = engine
            .invoke(
                "physics.angular_impulse",
                json!({"id":id,"impulse":[0,0.1,0]}),
            )
            .unwrap();
        assert_eq!(value["angular"]["velocity"], json!([0.0, 1.0, 0.0]));
        assert!(engine
            .invoke(
                "physics.angular_impulse",
                json!({"id":id,"impulse":[0,1000,0]})
            )
            .is_err());
    }

    #[test]
    fn reflected_impulse_and_validation() {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(PhysicsPlugin)
            .unwrap();
        engine.invoke("physics.initialize", json!({})).unwrap();
        assert!(engine.invoke("physics.initialize", json!({})).is_err());
        let id = engine
            .invoke("world.spawn", json!({"name": "box"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let initial = Body3d::dynamic([0.0, 3.0, 0.0], [0.5; 3]);
        engine
            .invoke(
                "world.set_component",
                json!({"id": id, "component": BODY_COMPONENT, "value": initial}),
            )
            .unwrap();
        assert!(engine
            .invoke(
                "physics.impulse",
                json!({"id": id, "impulse": [1000, 0, 0]})
            )
            .is_err());
        let result = engine
            .invoke("physics.impulse", json!({"id": id, "impulse": [2, 0, 0]}))
            .unwrap();
        assert_eq!(result["velocity"], json!([2.0, 0.0, 0.0]));
        engine.invoke("world.step", json!({"steps": 1})).unwrap();
        let result = engine.invoke("physics.stats", json!({})).unwrap();
        assert_eq!(result["dynamic"], 1);
        assert_eq!(result["boxes"], 1);
        assert_eq!(result["spheres"], 0);
        engine.invoke("world.set_component", json!({"id": id, "component": BODY_COMPONENT, "value": Body3d::dynamic_sphere([0.0, 3.0, 0.0], 0.5)})).unwrap();
        assert_eq!(
            engine.invoke("physics.stats", json!({})).unwrap()["spheres"],
            1
        );
    }
}
