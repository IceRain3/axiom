//! Physics components beyond colliders and Rigidbodies: joints (Fixed,
//! Hinge, Spring, Character, Configurable), Articulation Bodies, Constant
//! Forces, Character Controllers, Wheel Colliders and Cloth.
//!
//! Settings are authored per object; [`PhysicsRuntime`] turns them into
//! native joints and runs controllers, wheels, forces and cloth each fixed
//! step. Anchors and axes are in the object's local space, as in Unity.
use axiom_core::{Error, Result};
use axiom_physics::joint3d::Motion;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A capsule's (or wheel axle's) axis in the object.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    #[default]
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
}

/// Collider settings beyond shape and size (`BodySpec::collider`).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColliderExtra {
    /// Offset of the collider from the object, world units (like the size).
    pub center: [f32; 3],
    /// A capsule's axis.
    pub direction: Axis,
    /// A Mesh Collider's mesh file; empty uses the object's own mesh.
    pub mesh: String,
    /// A Mesh Collider on a Rigidbody: collide as its bounding box.
    pub convex: bool,
}

impl ColliderExtra {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .center
            .iter()
            .any(|value| !value.is_finite() || value.abs() > 10_000.0)
            || self.mesh.len() > 1024
        {
            return Err(Error("invalid collider center or mesh".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsKind {
    FixedJoint,
    HingeJoint,
    SpringJoint,
    CharacterJoint,
    ConfigurableJoint,
    ArticulationBody,
    ConstantForce,
    CharacterController,
    WheelCollider,
    Cloth,
}

impl PhysicsKind {
    pub const ALL: [Self; 10] = [
        Self::FixedJoint,
        Self::HingeJoint,
        Self::SpringJoint,
        Self::CharacterJoint,
        Self::ConfigurableJoint,
        Self::ArticulationBody,
        Self::ConstantForce,
        Self::CharacterController,
        Self::WheelCollider,
        Self::Cloth,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::FixedJoint => "fixed_joint",
            Self::HingeJoint => "hinge_joint",
            Self::SpringJoint => "spring_joint",
            Self::CharacterJoint => "character_joint",
            Self::ConfigurableJoint => "configurable_joint",
            Self::ArticulationBody => "articulation_body",
            Self::ConstantForce => "constant_force",
            Self::CharacterController => "character_controller",
            Self::WheelCollider => "wheel_collider",
            Self::Cloth => "cloth",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::FixedJoint => "Fixed Joint",
            Self::HingeJoint => "Hinge Joint",
            Self::SpringJoint => "Spring Joint",
            Self::CharacterJoint => "Character Joint",
            Self::ConfigurableJoint => "Configurable Joint",
            Self::ArticulationBody => "Articulation Body",
            Self::ConstantForce => "Constant Force",
            Self::CharacterController => "Character Controller",
            Self::WheelCollider => "Wheel Collider",
            Self::Cloth => "Cloth",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub fn is_joint(self) -> bool {
        matches!(
            self,
            Self::FixedJoint
                | Self::HingeJoint
                | Self::SpringJoint
                | Self::CharacterJoint
                | Self::ConfigurableJoint
        )
    }

    /// Components that make their object a simulated body (they need a
    /// Rigidbody, or replace it).
    pub fn needs_rigidbody(self) -> bool {
        self.is_joint() || self == Self::ConstantForce
    }

    /// The defaults of a new component.
    pub fn defaults(self) -> Value {
        match self {
            kind if kind.is_joint() => {
                serde_json::to_value(JointSettings::new(kind)).expect("joint settings")
            }
            Self::ArticulationBody => {
                serde_json::to_value(ArticulationSettings::default()).expect("articulation")
            }
            Self::ConstantForce => {
                serde_json::to_value(ConstantForceSettings::default()).expect("constant force")
            }
            Self::CharacterController => {
                serde_json::to_value(CharacterControllerSettings::default()).expect("controller")
            }
            Self::WheelCollider => serde_json::to_value(WheelSettings::default()).expect("wheel"),
            _ => serde_json::to_value(ClothSettings::default()).expect("cloth"),
        }
    }
}

fn finite3(values: &[f32; 3], limit: f32) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && value.abs() <= limit)
}

fn range(value: f32, min: f32, max: f32) -> bool {
    value.is_finite() && (min..=max).contains(&value)
}

/// Settings of every joint kind; each kind uses its own subset (the
/// Inspector shows only those).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JointSettings {
    /// The other object, or none for a fixed point in the world.
    pub connected_body: Option<u32>,
    /// Anchor and axes in the object's local space.
    pub anchor: [f32; 3],
    pub axis: [f32; 3],
    pub secondary_axis: [f32; 3],
    /// The connected anchor is where the anchor is at the start; otherwise
    /// `connected_anchor` in the connected object's space (world without).
    pub auto_connect: bool,
    pub connected_anchor: [f32; 3],
    /// Force (N) and torque (N·m) that break the joint; none: unbreakable.
    pub break_force: Option<f32>,
    pub break_torque: Option<f32>,
    pub enable_collision: bool,
    /// Hinge: angle limits (degrees), spring toward an angle and a motor.
    pub use_limits: bool,
    pub min: f32,
    pub max: f32,
    pub use_spring: bool,
    /// Spring and damper: hinge spring, Spring Joint, Configurable drive.
    pub spring: f32,
    pub damper: f32,
    pub target_angle: f32,
    pub use_motor: bool,
    /// Degrees per second and its force.
    pub motor_speed: f32,
    pub motor_force: f32,
    /// Spring Joint distance range.
    pub min_distance: f32,
    pub max_distance: f32,
    /// Character and Configurable: twist range and swing limits (degrees).
    pub low_twist: f32,
    pub high_twist: f32,
    pub swing1: f32,
    pub swing2: f32,
    /// Soft limits (0: hard).
    pub limit_spring: f32,
    pub limit_damper: f32,
    /// Configurable: the six axes, the linear limit and the drives.
    pub motion: [Motion; 3],
    pub angular_motion: [Motion; 3],
    pub linear_limit: f32,
    pub target_position: [f32; 3],
    pub target_velocity: [f32; 3],
    pub max_force: f32,
    pub angular_spring: f32,
    pub angular_damper: f32,
    pub angular_max_force: f32,
    /// Target rotation (Euler degrees) and angular velocity (degrees/s).
    pub target_rotation: [f32; 3],
    pub target_angular_velocity: [f32; 3],
}

impl Default for JointSettings {
    fn default() -> Self {
        Self::new(PhysicsKind::FixedJoint)
    }
}

impl JointSettings {
    pub fn new(kind: PhysicsKind) -> Self {
        let mut settings = Self {
            connected_body: None,
            anchor: [0.0; 3],
            axis: [1.0, 0.0, 0.0],
            secondary_axis: [0.0, 1.0, 0.0],
            auto_connect: true,
            connected_anchor: [0.0; 3],
            break_force: None,
            break_torque: None,
            enable_collision: false,
            use_limits: false,
            min: -45.0,
            max: 45.0,
            use_spring: false,
            spring: 0.0,
            damper: 0.0,
            target_angle: 0.0,
            use_motor: false,
            motor_speed: 90.0,
            motor_force: 100.0,
            min_distance: 0.0,
            max_distance: 0.0,
            low_twist: -20.0,
            high_twist: 70.0,
            swing1: 40.0,
            swing2: 0.0,
            limit_spring: 0.0,
            limit_damper: 0.0,
            motion: [Motion::Free; 3],
            angular_motion: [Motion::Free; 3],
            linear_limit: 0.0,
            target_position: [0.0; 3],
            target_velocity: [0.0; 3],
            max_force: 1e6,
            angular_spring: 0.0,
            angular_damper: 0.0,
            angular_max_force: 1e6,
            target_rotation: [0.0; 3],
            target_angular_velocity: [0.0; 3],
        };
        if kind == PhysicsKind::SpringJoint {
            settings.spring = 10.0;
            settings.damper = 0.2;
        }
        settings
    }

    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a joint",
            &[
                ("anchor", &self.anchor, -1e4, 1e4),
                ("axis", &self.axis, -1e4, 1e4),
                ("secondary_axis", &self.secondary_axis, -1e4, 1e4),
                ("connected_anchor", &self.connected_anchor, -1e5, 1e5),
                ("min", &[self.min], -180.0, 180.0),
                ("max", &[self.max], -180.0, 180.0),
                ("spring", &[self.spring], 0.0, 1e9),
                ("damper", &[self.damper], 0.0, 1e9),
                ("target_angle", &[self.target_angle], -180.0, 180.0),
                ("motor_speed", &[self.motor_speed], -1e5, 1e5),
                ("motor_force", &[self.motor_force], 0.0, 1e9),
                ("min_distance", &[self.min_distance], 0.0, 1e4),
                ("max_distance", &[self.max_distance], 0.0, 1e4),
                ("low_twist", &[self.low_twist], -180.0, 180.0),
                ("high_twist", &[self.high_twist], -180.0, 180.0),
                ("swing1", &[self.swing1], 0.0, 180.0),
                ("swing2", &[self.swing2], 0.0, 180.0),
                ("limit_spring", &[self.limit_spring], 0.0, 1e9),
                ("limit_damper", &[self.limit_damper], 0.0, 1e9),
                ("linear_limit", &[self.linear_limit], 0.0, 1e4),
                ("target_position", &self.target_position, -1e4, 1e4),
                ("target_velocity", &self.target_velocity, -1e4, 1e4),
                ("max_force", &[self.max_force], 0.0, 1e12),
                ("angular_spring", &[self.angular_spring], 0.0, 1e9),
                ("angular_damper", &[self.angular_damper], 0.0, 1e9),
                ("angular_max_force", &[self.angular_max_force], 0.0, 1e12),
                ("target_rotation", &self.target_rotation, -3600.0, 3600.0),
                (
                    "target_angular_velocity",
                    &self.target_angular_velocity,
                    -1e5,
                    1e5,
                ),
            ],
        )?;
        crate::limits::ordered("a joint", ("min", self.min), ("max", self.max))?;
        crate::limits::ordered(
            "a joint",
            ("min_distance", self.min_distance),
            ("max_distance", self.max_distance),
        )?;
        crate::limits::ordered(
            "a joint",
            ("low_twist", self.low_twist),
            ("high_twist", self.high_twist),
        )?;
        for (field, value) in [
            ("break_force", self.break_force),
            ("break_torque", self.break_torque),
        ] {
            crate::limits::within("a joint", &[(field, &[value.unwrap_or(0.0)], 0.0, 1e12)])?;
        }
        if glam::Vec3::from_array(self.axis).length() < 1e-4 {
            return Err(Error("the axis of a joint has no length".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArticulationType {
    #[default]
    Fixed,
    Prismatic,
    Revolute,
    Spherical,
}

/// Unity's Articulation Body: a body linked to its nearest articulated
/// ancestor (the root has none) by one joint type, with limits and a drive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArticulationSettings {
    /// The root does not move.
    pub immovable: bool,
    pub mass: f32,
    pub use_gravity: bool,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub joint_type: ArticulationType,
    /// Anchor and axis in the object's space.
    pub anchor: [f32; 3],
    pub axis: [f32; 3],
    /// Prismatic and revolute: free, limited or locked motion along/around
    /// the axis; spherical: twist and swing.
    pub motion: Motion,
    /// Limits: metres (prismatic) or degrees.
    pub low: f32,
    pub high: f32,
    pub swing: f32,
    /// Drive toward `target` at `target_velocity`.
    pub stiffness: f32,
    pub damping: f32,
    pub force_limit: f32,
    pub target: f32,
    pub target_velocity: f32,
}

impl Default for ArticulationSettings {
    fn default() -> Self {
        Self {
            immovable: false,
            mass: 1.0,
            use_gravity: true,
            linear_damping: 0.05,
            angular_damping: 0.05,
            joint_type: ArticulationType::Fixed,
            anchor: [0.0; 3],
            axis: [1.0, 0.0, 0.0],
            motion: Motion::Free,
            low: -45.0,
            high: 45.0,
            swing: 45.0,
            stiffness: 0.0,
            damping: 0.0,
            force_limit: 1e6,
            target: 0.0,
            target_velocity: 0.0,
        }
    }
}

impl ArticulationSettings {
    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "an Articulation Body",
            &[
                ("mass", &[self.mass], 0.01, 1e5),
                ("linear_damping", &[self.linear_damping], 0.0, 100.0),
                ("angular_damping", &[self.angular_damping], 0.0, 100.0),
                ("anchor", &self.anchor, -1e4, 1e4),
                ("axis", &self.axis, -1e4, 1e4),
                ("low", &[self.low], -1e4, 1e4),
                ("high", &[self.high], -1e4, 1e4),
                ("swing", &[self.swing], 0.0, 180.0),
                ("stiffness", &[self.stiffness], 0.0, 1e9),
                ("damping", &[self.damping], 0.0, 1e9),
                ("force_limit", &[self.force_limit], 0.0, 1e12),
                ("target", &[self.target], -1e4, 1e4),
                ("target_velocity", &[self.target_velocity], -1e5, 1e5),
            ],
        )?;
        crate::limits::ordered(
            "an Articulation Body",
            ("low", self.low),
            ("high", self.high),
        )?;
        if glam::Vec3::from_array(self.axis).length() < 1e-4
            || (self.joint_type != ArticulationType::Prismatic
                && (self.low < -180.0 || self.high > 180.0))
        {
            return Err(Error("invalid articulation settings".into()));
        }
        Ok(())
    }
}

/// Unity's Constant Force: forces (N) and torques (N·m) every step, in
/// world space and in the object's own axes.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConstantForceSettings {
    pub force: [f32; 3],
    pub relative_force: [f32; 3],
    pub torque: [f32; 3],
    pub relative_torque: [f32; 3],
}

impl ConstantForceSettings {
    pub fn validate(&self) -> Result<()> {
        if !finite3(&self.force, 1e7)
            || !finite3(&self.relative_force, 1e7)
            || !finite3(&self.torque, 1e7)
            || !finite3(&self.relative_torque, 1e7)
        {
            return Err(Error("invalid constant force".into()));
        }
        Ok(())
    }

    pub fn has_torque(&self) -> bool {
        self.torque != [0.0; 3] || self.relative_torque != [0.0; 3]
    }
}

/// Unity's Character Controller: a capsule moved by scripts
/// (`ctx.move`, `ctx.simple_move`) that slides along colliders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterControllerSettings {
    pub slope_limit: f32,
    pub step_offset: f32,
    pub skin_width: f32,
    pub min_move_distance: f32,
    /// World-unit offset, radius and height (like colliders).
    pub center: [f32; 3],
    pub radius: f32,
    pub height: f32,
    /// How far below it finds the ground again when it walks off a slope or
    /// a step; 0: it falls. Scenes from before this setting have 0.
    #[serde(default)]
    pub snap_distance: f32,
}

impl Default for CharacterControllerSettings {
    fn default() -> Self {
        Self {
            slope_limit: 45.0,
            step_offset: 0.3,
            skin_width: 0.08,
            min_move_distance: 0.001,
            center: [0.0; 3],
            radius: 0.5,
            height: 2.0,
            snap_distance: 0.3,
        }
    }
}

impl CharacterControllerSettings {
    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a Character Controller",
            &[
                ("slope_limit", &[self.slope_limit], 0.0, 90.0),
                ("step_offset", &[self.step_offset], 0.0, 100.0),
                ("skin_width", &[self.skin_width], 0.0001, 10.0),
                ("min_move_distance", &[self.min_move_distance], 0.0, 10.0),
                ("center", &self.center, -1e4, 1e4),
                ("radius", &[self.radius], 0.01, 100.0),
                ("height", &[self.height], 0.02, 500.0),
                ("snap_distance", &[self.snap_distance], 0.0, 10.0),
            ],
        )?;
        Ok(())
    }

    /// Capsule half extents: radius, half height (at least the radius).
    pub fn half_extents(&self) -> [f32; 3] {
        let half = (self.height * 0.5).max(self.radius);
        [self.radius, half, self.radius]
    }
}

/// One side of a wheel's tire friction (Unity's WheelFrictionCurve).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Friction {
    pub extremum_slip: f32,
    pub extremum_value: f32,
    pub asymptote_slip: f32,
    pub asymptote_value: f32,
    pub stiffness: f32,
}

impl Default for Friction {
    fn default() -> Self {
        Self {
            extremum_slip: 0.4,
            extremum_value: 1.0,
            asymptote_slip: 0.8,
            asymptote_value: 0.5,
            stiffness: 1.0,
        }
    }
}

impl Friction {
    fn sideways() -> Self {
        Self {
            extremum_slip: 0.2,
            extremum_value: 1.0,
            asymptote_slip: 0.5,
            asymptote_value: 0.75,
            stiffness: 1.0,
        }
    }

    fn validate(&self) -> bool {
        range(self.extremum_slip, 0.001, 100.0)
            && range(self.extremum_value, 0.0, 100.0)
            && range(self.asymptote_slip, 0.001, 100.0)
            && self.asymptote_slip >= self.extremum_slip
            && range(self.asymptote_value, 0.0, 100.0)
            && range(self.stiffness, 0.0, 100.0)
    }

    /// Friction coefficient at a slip: rising to the extremum, falling to
    /// the asymptote, then flat; times the stiffness.
    pub fn at(&self, slip: f32) -> f32 {
        let slip = slip.abs();
        let value = if slip <= self.extremum_slip {
            let t = slip / self.extremum_slip;
            self.extremum_value * t * (2.0 - t)
        } else if slip <= self.asymptote_slip {
            let t = (slip - self.extremum_slip) / (self.asymptote_slip - self.extremum_slip);
            let s = t * t * (3.0 - 2.0 * t);
            self.extremum_value + (self.asymptote_value - self.extremum_value) * s
        } else {
            self.asymptote_value
        };
        value * self.stiffness
    }
}

/// Unity's Wheel Collider: a ray-cast suspension and tire under the
/// nearest Rigidbody above it. Scripts drive it (`ctx.motor_torque`,
/// `ctx.brake_torque`, `ctx.steer_angle`) on the wheel or on the vehicle
/// (then wheels marked driven / steered take them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WheelSettings {
    pub mass: f32,
    pub radius: f32,
    pub damping_rate: f32,
    pub suspension_distance: f32,
    pub force_point: f32,
    pub center: [f32; 3],
    pub spring: f32,
    pub damper: f32,
    pub target_position: f32,
    pub forward: Friction,
    pub sideways: Friction,
    /// Takes the vehicle's motor torque / steer angle.
    pub motor: bool,
    pub steer: bool,
}

impl Default for WheelSettings {
    fn default() -> Self {
        Self {
            mass: 20.0,
            radius: 0.5,
            damping_rate: 0.25,
            suspension_distance: 0.3,
            force_point: 0.0,
            center: [0.0; 3],
            spring: 35_000.0,
            damper: 4_500.0,
            target_position: 0.5,
            forward: Friction::default(),
            sideways: Friction::sideways(),
            motor: false,
            steer: false,
        }
    }
}

impl WheelSettings {
    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a Wheel Collider",
            &[
                ("mass", &[self.mass], 0.01, 1e4),
                ("radius", &[self.radius], 0.01, 100.0),
                ("damping_rate", &[self.damping_rate], 0.0, 1e4),
                (
                    "suspension_distance",
                    &[self.suspension_distance],
                    0.0,
                    100.0,
                ),
                ("force_point", &[self.force_point], -100.0, 100.0),
                ("center", &self.center, -1e4, 1e4),
                ("spring", &[self.spring], 0.0, 1e9),
                ("damper", &[self.damper], 0.0, 1e9),
                ("target_position", &[self.target_position], 0.0, 1.0),
            ],
        )?;
        if !self.forward.validate() || !self.sideways.validate() {
            return Err(Error("invalid wheel collider settings".into()));
        }
        Ok(())
    }
}

/// Which vertices of a Cloth are held by its object.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClothPin {
    None,
    #[default]
    Top,
    Bottom,
    Left,
    Right,
    Front,
    Back,
    /// The two ends of the top edge.
    TopCorners,
}

/// Unity's Cloth on the object's mesh: particles at its vertices joined by
/// stretch and bend constraints, held at the pinned side, under gravity,
/// wind and its own accelerations, colliding with the scene's colliders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClothSettings {
    pub stretching_stiffness: f32,
    pub bending_stiffness: f32,
    pub use_gravity: bool,
    pub damping: f32,
    pub external_acceleration: [f32; 3],
    pub random_acceleration: [f32; 3],
    pub friction: f32,
    /// Simulation steps per second.
    pub solver_frequency: f32,
    pub pin: ClothPin,
    pub collide: bool,
    /// Wind Zones blow on it.
    pub wind: bool,
    /// Seen from behind too, whatever its material says.
    pub both_sides: bool,
}

impl Default for ClothSettings {
    fn default() -> Self {
        Self {
            stretching_stiffness: 1.0,
            bending_stiffness: 0.5,
            use_gravity: true,
            damping: 0.05,
            external_acceleration: [0.0; 3],
            random_acceleration: [0.0; 3],
            friction: 0.5,
            solver_frequency: 120.0,
            pin: ClothPin::Top,
            collide: true,
            wind: true,
            both_sides: true,
        }
    }
}

impl ClothSettings {
    pub fn validate(&self) -> Result<()> {
        crate::limits::within(
            "a Cloth",
            &[
                (
                    "stretching_stiffness",
                    &[self.stretching_stiffness],
                    0.0,
                    1.0,
                ),
                ("bending_stiffness", &[self.bending_stiffness], 0.0, 1.0),
                ("damping", &[self.damping], 0.0, 1.0),
                (
                    "external_acceleration",
                    &self.external_acceleration,
                    -1e4,
                    1e4,
                ),
                ("random_acceleration", &self.random_acceleration, -1e4, 1e4),
                ("friction", &[self.friction], 0.0, 1.0),
                ("solver_frequency", &[self.solver_frequency], 30.0, 600.0),
            ],
        )?;
        Ok(())
    }
}

pub const MAX_COMPONENTS: usize = 1024;

/// Every object's physics components of these kinds.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicsComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fixed_joints: BTreeMap<u32, JointSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hinge_joints: BTreeMap<u32, JointSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub spring_joints: BTreeMap<u32, JointSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub character_joints: BTreeMap<u32, JointSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub configurable_joints: BTreeMap<u32, JointSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub articulations: BTreeMap<u32, ArticulationSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub constant_forces: BTreeMap<u32, ConstantForceSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub character_controllers: BTreeMap<u32, CharacterControllerSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub wheels: BTreeMap<u32, WheelSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub cloths: BTreeMap<u32, ClothSettings>,
    /// Further joints and Constant Forces of objects that have several
    /// (set up for a game, never saved here).
    #[serde(skip)]
    pub more_joints: Vec<(PhysicsKind, u32, JointSettings)>,
    #[serde(skip)]
    pub more_forces: Vec<(u32, ConstantForceSettings)>,
}

macro_rules! each_map {
    ($self:expr, $kind:expr, $map:ident => $body:expr) => {
        match $kind {
            PhysicsKind::FixedJoint => {
                let $map = &$self.fixed_joints;
                $body
            }
            PhysicsKind::HingeJoint => {
                let $map = &$self.hinge_joints;
                $body
            }
            PhysicsKind::SpringJoint => {
                let $map = &$self.spring_joints;
                $body
            }
            PhysicsKind::CharacterJoint => {
                let $map = &$self.character_joints;
                $body
            }
            PhysicsKind::ConfigurableJoint => {
                let $map = &$self.configurable_joints;
                $body
            }
            PhysicsKind::ArticulationBody => {
                let $map = &$self.articulations;
                $body
            }
            PhysicsKind::ConstantForce => {
                let $map = &$self.constant_forces;
                $body
            }
            PhysicsKind::CharacterController => {
                let $map = &$self.character_controllers;
                $body
            }
            PhysicsKind::WheelCollider => {
                let $map = &$self.wheels;
                $body
            }
            PhysicsKind::Cloth => {
                let $map = &$self.cloths;
                $body
            }
        }
    };
}

macro_rules! each_map_mut {
    ($self:expr, $kind:expr, $map:ident => $body:expr) => {
        match $kind {
            PhysicsKind::FixedJoint => {
                let $map = &mut $self.fixed_joints;
                $body
            }
            PhysicsKind::HingeJoint => {
                let $map = &mut $self.hinge_joints;
                $body
            }
            PhysicsKind::SpringJoint => {
                let $map = &mut $self.spring_joints;
                $body
            }
            PhysicsKind::CharacterJoint => {
                let $map = &mut $self.character_joints;
                $body
            }
            PhysicsKind::ConfigurableJoint => {
                let $map = &mut $self.configurable_joints;
                $body
            }
            PhysicsKind::ArticulationBody => {
                let $map = &mut $self.articulations;
                $body
            }
            PhysicsKind::ConstantForce => {
                let $map = &mut $self.constant_forces;
                $body
            }
            PhysicsKind::CharacterController => {
                let $map = &mut $self.character_controllers;
                $body
            }
            PhysicsKind::WheelCollider => {
                let $map = &mut $self.wheels;
                $body
            }
            PhysicsKind::Cloth => {
                let $map = &mut $self.cloths;
                $body
            }
        }
    };
}

/// Settings types that can be validated generically.
trait Validate {
    fn check(&self) -> Result<()>;
}

impl Validate for JointSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Validate for ArticulationSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Validate for ConstantForceSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Validate for CharacterControllerSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Validate for WheelSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}
impl Validate for ClothSettings {
    fn check(&self) -> Result<()> {
        self.validate()
    }
}

fn insert<T: serde::de::DeserializeOwned + Validate>(
    map: &mut BTreeMap<u32, T>,
    id: u32,
    value: Option<Value>,
) -> Result<()> {
    match value {
        None => {
            map.remove(&id);
        }
        Some(value) => {
            let settings: T =
                serde_json::from_value(value).map_err(|error| Error(error.to_string()))?;
            settings.check()?;
            map.insert(id, settings);
        }
    }
    Ok(())
}

impl PhysicsComponents {
    pub fn is_empty(&self) -> bool {
        PhysicsKind::ALL
            .iter()
            .all(|&kind| each_map!(self, kind, map => map.is_empty()))
    }

    pub fn has(&self, id: u32, kind: PhysicsKind) -> bool {
        each_map!(self, kind, map => map.contains_key(&id))
    }

    /// The kinds an object has.
    pub fn kinds(&self, id: u32) -> Vec<PhysicsKind> {
        PhysicsKind::ALL
            .into_iter()
            .filter(|&kind| self.has(id, kind))
            .collect()
    }

    /// Objects that have any of these components.
    pub fn objects(&self) -> std::collections::BTreeSet<u32> {
        let mut ids = std::collections::BTreeSet::new();
        for kind in PhysicsKind::ALL {
            each_map!(self, kind, map => ids.extend(map.keys().copied()));
        }
        ids
    }

    pub fn get(&self, id: u32, kind: PhysicsKind) -> Option<Value> {
        each_map!(self, kind, map => map.get(&id).map(|settings| {
            serde_json::to_value(settings).expect("physics settings serialize")
        }))
    }

    /// Set (Some) or remove (None) a component from its JSON settings.
    pub fn set(&mut self, id: u32, kind: PhysicsKind, value: Option<Value>) -> Result<()> {
        each_map_mut!(self, kind, map => insert(map, id, value))
    }

    fn joints(&self) -> impl Iterator<Item = (PhysicsKind, u32, &JointSettings)> {
        [
            (PhysicsKind::FixedJoint, &self.fixed_joints),
            (PhysicsKind::HingeJoint, &self.hinge_joints),
            (PhysicsKind::SpringJoint, &self.spring_joints),
            (PhysicsKind::CharacterJoint, &self.character_joints),
            (PhysicsKind::ConfigurableJoint, &self.configurable_joints),
        ]
        .into_iter()
        .flat_map(|(kind, map)| map.iter().map(move |(&id, settings)| (kind, id, settings)))
        .chain(
            self.more_joints
                .iter()
                .map(|(kind, id, settings)| (*kind, *id, settings)),
        )
    }

    /// Every Constant Force: (object, settings).
    pub fn forces(&self) -> impl Iterator<Item = (u32, &ConstantForceSettings)> {
        self.constant_forces
            .iter()
            .map(|(&id, settings)| (id, settings))
            .chain(
                self.more_forces
                    .iter()
                    .map(|(id, settings)| (*id, settings)),
            )
    }

    /// Hand the joint or Constant Force of `from` to `to`, beside the ones
    /// `to` already has.
    pub fn repeat(&mut self, from: u32, to: u32, kind: PhysicsKind) {
        if kind == PhysicsKind::ConstantForce {
            if let Some(settings) = self.constant_forces.remove(&from) {
                self.more_forces.push((to, settings));
            }
        } else if let Some(settings) = self.joint(kind, from).cloned() {
            self.more_joints.push((kind, to, settings));
            each_map_mut!(self, kind, map => { map.remove(&from); });
        }
    }

    fn joints_mut(&mut self) -> impl Iterator<Item = &mut JointSettings> {
        self.fixed_joints
            .values_mut()
            .chain(self.hinge_joints.values_mut())
            .chain(self.spring_joints.values_mut())
            .chain(self.character_joints.values_mut())
            .chain(self.configurable_joints.values_mut())
    }

    /// Every component valid, on known objects, joints connected to known
    /// other objects, and a Character Controller not on an articulation.
    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        let mut count = 0;
        for kind in PhysicsKind::ALL {
            each_map!(self, kind, map => {
                count += crate::limits::of_the_scene(map.keys());
                for (id, settings) in map {
                    if !known(*id) {
                        return Err(Error(format!("{} on unknown object {id}", kind.title())));
                    }
                    settings.check()?;
                }
            });
        }
        crate::limits::check("joints and other physics components", MAX_COMPONENTS, count)?;
        for (kind, id, joint) in self.joints() {
            if let Some(other) = joint.connected_body {
                if other == id || !known(other) {
                    return Err(Error(format!(
                        "{} of object {id} is connected to an invalid object",
                        kind.title()
                    )));
                }
            }
        }
        for id in self.character_controllers.keys() {
            if self.articulations.contains_key(id) {
                return Err(Error(
                    "a Character Controller cannot share its object with an Articulation Body"
                        .into(),
                ));
            }
        }
        Ok(())
    }

    /// Keep components of live objects only; joints to removed objects
    /// connect to the world.
    pub fn retain(&mut self, alive: impl Fn(u32) -> bool) {
        for kind in PhysicsKind::ALL {
            each_map_mut!(self, kind, map => map.retain(|id, _| alive(*id)));
        }
        for joint in self.joints_mut() {
            if joint.connected_body.is_some_and(|other| !alive(other)) {
                joint.connected_body = None;
            }
        }
    }

    /// Renumber objects (prefab instancing); components of unmapped objects
    /// are dropped, connections to unmapped objects cleared.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> Self {
        let mut next = Self::default();
        for kind in PhysicsKind::ALL {
            each_map!(self, kind, source => {
                for (id, settings) in source {
                    if let Some(new) = map(*id) {
                        let value = serde_json::to_value(settings).expect("serialize");
                        next.set(new, kind, Some(value)).expect("valid settings");
                    }
                }
            });
        }
        for joint in next.joints_mut() {
            joint.connected_body = joint.connected_body.and_then(&map);
        }
        next
    }

    /// Copy `src`'s components to `dst`, remapping connections through
    /// `map` (objects outside the copy keep their connection).
    pub fn copy_object(&mut self, from: &Self, src: u32, dst: u32, map: &dyn Fn(u32) -> u32) {
        for kind in from.kinds(src) {
            let value = from.get(src, kind).expect("present");
            self.set(dst, kind, Some(value)).expect("valid settings");
        }
        for kind in [
            PhysicsKind::FixedJoint,
            PhysicsKind::HingeJoint,
            PhysicsKind::SpringJoint,
            PhysicsKind::CharacterJoint,
            PhysicsKind::ConfigurableJoint,
        ] {
            let joint = match kind {
                PhysicsKind::FixedJoint => self.fixed_joints.get_mut(&dst),
                PhysicsKind::HingeJoint => self.hinge_joints.get_mut(&dst),
                PhysicsKind::SpringJoint => self.spring_joints.get_mut(&dst),
                PhysicsKind::CharacterJoint => self.character_joints.get_mut(&dst),
                _ => self.configurable_joints.get_mut(&dst),
            };
            if let Some(joint) = joint {
                joint.connected_body = joint.connected_body.map(map);
            }
        }
    }

    /// Joint settings of one kind on an object.
    pub fn joint(&self, kind: PhysicsKind, id: u32) -> Option<&JointSettings> {
        match kind {
            PhysicsKind::FixedJoint => self.fixed_joints.get(&id),
            PhysicsKind::HingeJoint => self.hinge_joints.get(&id),
            PhysicsKind::SpringJoint => self.spring_joints.get(&id),
            PhysicsKind::CharacterJoint => self.character_joints.get(&id),
            PhysicsKind::ConfigurableJoint => self.configurable_joints.get(&id),
            _ => None,
        }
    }

    /// Every joint: (kind, owner object, settings).
    pub fn all_joints(&self) -> Vec<(PhysicsKind, u32, &JointSettings)> {
        self.joints().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn components_set_validate_retain_and_rekey() {
        let mut components = PhysicsComponents::default();
        components
            .set(
                2,
                PhysicsKind::HingeJoint,
                Some(PhysicsKind::HingeJoint.defaults()),
            )
            .unwrap();
        let mut hinge = components.get(2, PhysicsKind::HingeJoint).unwrap();
        hinge["connected_body"] = json!(3);
        hinge["use_limits"] = json!(true);
        components
            .set(2, PhysicsKind::HingeJoint, Some(hinge))
            .unwrap();
        components
            .set(5, PhysicsKind::Cloth, Some(PhysicsKind::Cloth.defaults()))
            .unwrap();
        assert!(components
            .set(2, PhysicsKind::WheelCollider, Some(json!({"radius": -1.0})))
            .is_err());
        assert!(components
            .set(2, PhysicsKind::HingeJoint, Some(json!({"bogus": 1})))
            .is_err());
        components.validate(|id| [2, 3, 5].contains(&id)).unwrap();
        assert!(components.validate(|id| [2, 5].contains(&id)).is_err());
        assert_eq!(components.kinds(2), vec![PhysicsKind::HingeJoint]);
        assert_eq!(components.objects().len(), 2);
        let moved = components.rekey(|id| (id != 5).then_some(id + 10));
        assert_eq!(moved.hinge_joints[&12].connected_body, Some(13));
        assert!(moved.cloths.is_empty());
        components.retain(|id| id != 3);
        assert_eq!(components.hinge_joints[&2].connected_body, None);
        let mut copy = PhysicsComponents::default();
        let mut source = components.clone();
        source.hinge_joints.get_mut(&2).unwrap().connected_body = Some(5);
        copy.copy_object(&source, 2, 20, &|id| id + 100);
        assert_eq!(copy.hinge_joints[&20].connected_body, Some(105));
        assert_eq!(
            PhysicsKind::parse("wheel_collider"),
            Some(PhysicsKind::WheelCollider)
        );
    }

    #[test]
    fn friction_curves_rise_fall_and_flatten() {
        let curve = Friction::default();
        assert_eq!(curve.at(0.0), 0.0);
        assert!((curve.at(0.4) - 1.0).abs() < 1e-6);
        assert!((curve.at(2.0) - 0.5).abs() < 1e-6);
        assert!(curve.at(0.6) < 1.0 && curve.at(0.6) > 0.5);
        assert!(curve.at(-0.4) > 0.99);
    }
}
