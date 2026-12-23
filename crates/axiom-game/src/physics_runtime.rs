//! Running the physics components of [`crate::physics`] in a game: joints
//! become native joints at setup; Character Controllers, Wheel Colliders,
//! Constant Forces, script forces and Cloth run every fixed step.
use crate::cloth::{self, ClothSim};
use crate::effects::WindZoneSettings;
use crate::physics::{
    ArticulationSettings, ArticulationType, CharacterControllerSettings, ConstantForceSettings,
    JointSettings, PhysicsComponents, PhysicsKind, WheelSettings,
};
use axiom_core::{Error, Result};
use axiom_physics::joint3d::{self, DistanceRange, Drive, Joint3d, Motion};
use axiom_physics::{AngularMotion, Body3d, ColliderShape, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use std::collections::BTreeMap;

/// Something a script asked of its object's physics this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhysicsRequest {
    /// Character Controller: move by this much (`ctx.move`).
    Move(Vec3),
    /// Character Controller: walk at this speed with gravity
    /// (`ctx.simple_move`).
    SimpleMove(Vec3),
    /// Add a force (N) / torque (N·m) for this step (`ctx.add_force`,
    /// `ctx.add_torque`).
    Force(Vec3),
    Torque(Vec3),
    /// Wheels: on a wheel, or on its vehicle for driven/steered wheels.
    Motor(f32),
    Brake(f32),
    Steer(f32),
}

/// What scripts read back (`ctx.is_grounded`, `ctx.rpm`…).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhysicsStatus {
    pub controller: bool,
    pub grounded: bool,
    pub velocity: Vec3,
    pub wheel: bool,
    pub wheel_grounded: bool,
    pub rpm: f32,
    pub motor_torque: f32,
    pub brake_torque: f32,
    pub steer_angle: f32,
}

struct Controller {
    node: u32,
    entity: u32,
    settings: CharacterControllerSettings,
    vertical: f32,
    grounded: bool,
    velocity: Vec3,
}

struct Wheel {
    node: u32,
    vehicle: u32,
    vehicle_entity: u32,
    settings: WheelSettings,
    motor_torque: f32,
    brake_torque: f32,
    steer_angle: f32,
    spin: f32,
    angular_speed: f32,
    compression: f32,
    grounded: bool,
}

/// The objects' physics components while a game runs.
#[derive(Default)]
pub struct PhysicsRuntime {
    controllers: Vec<Controller>,
    wheels: Vec<Wheel>,
    forces: Vec<(u32, ConstantForceSettings)>,
    cloths: Vec<ClothSim>,
    /// Initial poses of cloth objects (for reset).
    cloth_rest: Vec<Mat4>,
    winds: Vec<(u32, WindZoneSettings)>,
    requests: Vec<(u32, PhysicsRequest)>,
    /// Joints by owner object: (kind, joint entity).
    joints: Vec<(u32, PhysicsKind, u32)>,
}

/// What a game needs from the scene to set physics up.
pub struct PhysicsScene<'a> {
    pub world: &'a mut World,
    pub entities: &'a BTreeMap<u32, u32>,
    pub parents: &'a BTreeMap<u32, u32>,
    pub worlds: &'a BTreeMap<u32, Mat4>,
}

fn entity(scene: &PhysicsScene<'_>, node: u32) -> Result<u32> {
    scene
        .entities
        .get(&node)
        .copied()
        .ok_or_else(|| Error(format!("unknown object {node}")))
}

fn body(world: &World, entity: u32) -> Option<Body3d> {
    world
        .components()
        .column::<Body3d>(BODY_COMPONENT)
        .ok()?
        .get(entity)
        .copied()
}

fn put(world: &mut World, entity: u32, body: Body3d) -> Result<()> {
    body.validate()?;
    world.insert_component(entity, BODY_COMPONENT, body)
}

/// Let a body turn (joints, wheels and torques need it).
fn enable_rotation(world: &mut World, entity: u32) -> Result<()> {
    if let Some(mut body) = body(world, entity) {
        if body.angular.is_none() && body.inverse_mass > 0.0 {
            body.angular = Some(AngularMotion::default());
            put(world, entity, body)?;
        }
    }
    Ok(())
}

/// The joint frame of an object: anchor point and axes in world space.
fn frame(world: Mat4, anchor: [f32; 3], axis: [f32; 3], secondary: [f32; 3]) -> (Vec3, Quat) {
    let point = world.transform_point3(Vec3::from_array(anchor));
    let (_, rotation, _) = world.to_scale_rotation_translation();
    let x = (rotation * Vec3::from_array(axis)).normalize_or(Vec3::X);
    let y = rotation * Vec3::from_array(secondary);
    let y = (y - x * x.dot(y)).normalize_or(x.any_orthonormal_vector());
    let z = x.cross(y);
    (
        point,
        Quat::from_mat3(&Mat3::from_cols(x, y, z)).normalize(),
    )
}

/// A body's view of a world anchor and frame.
fn local(body: &Body3d, point: Vec3, frame: Quat) -> ([f32; 3], [f32; 4]) {
    let q = body.orientation();
    (
        (q.conjugate() * (point - Vec3::from_array(body.position))).to_array(),
        (q.conjugate() * frame).normalize().to_array(),
    )
}

impl PhysicsRuntime {
    /// Install joints and articulations, and prepare controllers, wheels,
    /// forces and cloth. `cloth_meshes` are the cloth objects' meshes.
    pub fn new(
        components: &PhysicsComponents,
        scene: &mut PhysicsScene<'_>,
        cloth_meshes: &BTreeMap<u32, cloth::Mesh>,
        winds: Vec<(u32, WindZoneSettings)>,
    ) -> Result<(Self, Vec<u32>)> {
        let mut runtime = Self {
            winds,
            ..Default::default()
        };
        // Bodies created here (articulations without colliders, character
        // capsules): their objects become simulated.
        let mut created = Vec::new();
        let world_of = |node: u32| scene.worlds.get(&node).copied().unwrap_or(Mat4::IDENTITY);
        // Articulation bodies first: joints may connect to them.
        for (&node, settings) in &components.articulations {
            let entity = entity(scene, node)?;
            let mut body = match body(scene.world, entity) {
                Some(body) => body,
                None => {
                    created.push(node);
                    // No collider: a sphere that collides with nothing,
                    // sized only for a reasonable inertia.
                    let mut body =
                        Body3d::dynamic_sphere(world_of(node).w_axis.truncate().to_array(), 0.5);
                    body.collision.mask = 0;
                    body
                }
            };
            let root = articulated_parent(components, scene.parents, node).is_none();
            body.inverse_mass = if root && settings.immovable {
                0.0
            } else {
                1.0 / settings.mass
            };
            body.kinematic = body.inverse_mass == 0.0;
            body.velocity = [0.0; 3];
            body.gravity_scale = if settings.use_gravity { 1.0 } else { 0.0 };
            body.damping = settings.linear_damping;
            body.angular_damping = settings.angular_damping;
            if body.inverse_mass > 0.0 && body.angular.is_none() {
                body.angular = Some(AngularMotion::default());
            }
            put(scene.world, entity, body)?;
        }
        // Character controllers: a capsule each (they are kinematic).
        for (&node, settings) in &components.character_controllers {
            let entity = entity(scene, node)?;
            if body(scene.world, entity).is_some() {
                return Err(Error(format!(
                    "object {node}: a Character Controller replaces its collider and Rigidbody"
                )));
            }
            let mut capsule = Body3d::fixed(
                (world_of(node).w_axis.truncate() + Vec3::from_array(settings.center)).to_array(),
                settings.half_extents(),
            );
            capsule.shape = ColliderShape::Capsule;
            capsule.kinematic = true;
            put(scene.world, entity, capsule)?;
            created.push(node);
            runtime.controllers.push(Controller {
                node,
                entity,
                settings: settings.clone(),
                vertical: 0.0,
                grounded: false,
                velocity: Vec3::ZERO,
            });
        }
        let joints = components.all_joints();
        let needs_joints = !joints.is_empty()
            || components
                .articulations
                .keys()
                .any(|&node| articulated_parent(components, scene.parents, node).is_some());
        if needs_joints {
            joint3d::initialize(scene.world)?;
        }
        for (kind, node, settings) in joints {
            let owner = runtime.attach_joint(scene, kind, node, settings)?;
            runtime.joints.push((node, kind, owner));
        }
        for (&node, settings) in &components.articulations {
            let Some(parent) = articulated_parent(components, scene.parents, node) else {
                continue;
            };
            let owner = runtime.attach_articulation(scene, node, parent, settings)?;
            runtime
                .joints
                .push((node, PhysicsKind::ArticulationBody, owner));
        }
        for (node, settings) in components.forces() {
            let entity = entity(scene, node)?;
            match body(scene.world, entity) {
                Some(body) if body.inverse_mass > 0.0 => {}
                _ => {
                    return Err(Error(format!(
                        "object {node}: a Constant Force needs a Rigidbody"
                    )))
                }
            }
            if settings.has_torque() {
                enable_rotation(scene.world, entity)?;
            }
            runtime.forces.push((entity, settings.clone()));
        }
        for (&node, settings) in &components.wheels {
            let mut vehicle = None;
            let mut current = scene.parents.get(&node).copied();
            while let Some(parent) = current {
                let candidate = entity(scene, parent)?;
                if body(scene.world, candidate).is_some_and(|body| body.inverse_mass > 0.0) {
                    vehicle = Some((parent, candidate));
                    break;
                }
                current = scene.parents.get(&parent).copied();
            }
            let (vehicle, vehicle_entity) = vehicle.ok_or_else(|| {
                Error(format!(
                    "object {node}: a Wheel Collider needs a Rigidbody on an object above it"
                ))
            })?;
            enable_rotation(scene.world, vehicle_entity)?;
            runtime.wheels.push(Wheel {
                node,
                vehicle,
                vehicle_entity,
                settings: settings.clone(),
                motor_torque: 0.0,
                brake_torque: 0.0,
                steer_angle: 0.0,
                spin: 0.0,
                angular_speed: 0.0,
                compression: 0.0,
                grounded: false,
            });
        }
        for (&node, settings) in &components.cloths {
            let mesh = cloth_meshes
                .get(&node)
                .ok_or_else(|| Error(format!("object {node}: Cloth needs a mesh")))?;
            let pose = world_of(node);
            runtime
                .cloths
                .push(ClothSim::new(node, mesh, settings.clone(), pose)?);
            runtime.cloth_rest.push(pose);
        }
        Ok((runtime, created))
    }

    fn attach_joint(
        &mut self,
        scene: &mut PhysicsScene<'_>,
        kind: PhysicsKind,
        node: u32,
        settings: &JointSettings,
    ) -> Result<u32> {
        let a = entity(scene, node)?;
        match body(scene.world, a) {
            Some(body) if body.inverse_mass > 0.0 => {}
            _ => {
                return Err(Error(format!(
                    "object {node}: a {} needs a Rigidbody",
                    kind.title()
                )))
            }
        }
        enable_rotation(scene.world, a)?;
        let pose = scene.worlds.get(&node).copied().unwrap_or(Mat4::IDENTITY);
        let (point, axes) = frame(
            pose,
            settings.anchor,
            settings.axis,
            settings.secondary_axis,
        );
        let body_a = body(scene.world, a).expect("checked");
        let (anchor_a, frame_a) = local(&body_a, point, axes);
        let (b, anchor_b, frame_b) = match settings.connected_body {
            Some(other) => {
                let b = entity(scene, other)?;
                enable_rotation(scene.world, b)?;
                let body_b = body(scene.world, b).ok_or_else(|| {
                    Error(format!(
                        "object {node}: the {}'s connected object {other} needs a collider or Rigidbody",
                        kind.title()
                    ))
                })?;
                let target = if settings.auto_connect {
                    point
                } else {
                    scene
                        .worlds
                        .get(&other)
                        .copied()
                        .unwrap_or(Mat4::IDENTITY)
                        .transform_point3(Vec3::from_array(settings.connected_anchor))
                };
                let (anchor, frame) = local(&body_b, target, axes);
                (b, anchor, frame)
            }
            None => {
                let target = if settings.auto_connect {
                    point
                } else {
                    Vec3::from_array(settings.connected_anchor)
                };
                (0, target.to_array(), axes.to_array())
            }
        };
        let radians = f32::to_radians;
        let mut joint = Joint3d {
            a,
            b,
            anchor_a,
            anchor_b,
            frame_a,
            frame_b,
            break_force: settings.break_force,
            break_torque: settings.break_torque,
            collide: settings.enable_collision,
            ..Default::default()
        };
        match kind {
            PhysicsKind::HingeJoint => {
                joint.angular = [
                    if settings.use_limits {
                        Motion::Limited
                    } else {
                        Motion::Free
                    },
                    Motion::Locked,
                    Motion::Locked,
                ];
                joint.twist_low = radians(settings.min);
                joint.twist_high = radians(settings.max);
                if settings.use_motor {
                    joint.angular_drive = Drive {
                        spring: 0.0,
                        damper: 1e6,
                        max_force: settings.motor_force,
                    };
                    joint.target_angular_velocity = [radians(settings.motor_speed), 0.0, 0.0];
                } else if settings.use_spring {
                    joint.angular_drive = Drive {
                        spring: settings.spring,
                        damper: settings.damper,
                        max_force: 1e12,
                    };
                    joint.target_rotation =
                        Quat::from_rotation_x(radians(settings.target_angle)).to_array();
                }
            }
            PhysicsKind::SpringJoint => {
                joint.linear = [Motion::Free; 3];
                joint.angular = [Motion::Free; 3];
                joint.distance = Some(DistanceRange {
                    min: settings.min_distance,
                    max: settings.max_distance,
                    spring: settings.spring,
                    damper: settings.damper,
                });
            }
            PhysicsKind::CharacterJoint => {
                joint.angular = [Motion::Limited; 3];
                joint.twist_low = radians(settings.low_twist);
                joint.twist_high = radians(settings.high_twist);
                joint.swing_y = radians(settings.swing1);
                joint.swing_z = radians(settings.swing2);
                joint.limit_spring = Drive {
                    spring: settings.limit_spring,
                    damper: settings.limit_damper,
                    max_force: 1e12,
                };
            }
            PhysicsKind::ConfigurableJoint => {
                joint.linear = settings.motion;
                joint.angular = settings.angular_motion;
                joint.linear_limit = settings.linear_limit;
                joint.twist_low = radians(settings.low_twist);
                joint.twist_high = radians(settings.high_twist);
                joint.swing_y = radians(settings.swing1);
                joint.swing_z = radians(settings.swing2);
                joint.limit_spring = Drive {
                    spring: settings.limit_spring,
                    damper: settings.limit_damper,
                    max_force: 1e12,
                };
                joint.linear_drive = Drive {
                    spring: settings.spring,
                    damper: settings.damper,
                    max_force: settings.max_force,
                };
                joint.target_position = settings.target_position;
                joint.target_velocity = settings.target_velocity;
                joint.angular_drive = Drive {
                    spring: settings.angular_spring,
                    damper: settings.angular_damper,
                    max_force: settings.angular_max_force,
                };
                let [x, y, z] = settings.target_rotation.map(radians);
                joint.target_rotation = Quat::from_euler(EulerRot::XYZ, x, y, z).to_array();
                joint.target_angular_velocity = settings.target_angular_velocity.map(radians);
            }
            // Fixed: everything locked.
            _ => {}
        }
        let owner = scene
            .world
            .spawn(format!("{} {node}", kind.title()), [0.0; 2], [0.0; 2])?;
        joint3d::attach(scene.world, owner, joint)?;
        Ok(owner)
    }

    fn attach_articulation(
        &mut self,
        scene: &mut PhysicsScene<'_>,
        node: u32,
        parent: u32,
        settings: &ArticulationSettings,
    ) -> Result<u32> {
        let a = entity(scene, node)?;
        let b = entity(scene, parent)?;
        let pose = scene.worlds.get(&node).copied().unwrap_or(Mat4::IDENTITY);
        let (point, axes) = frame(pose, settings.anchor, settings.axis, [0.0, 1.0, 0.0]);
        let body_a = body(scene.world, a).expect("articulation body");
        let body_b = body(scene.world, b).expect("articulation body");
        let (anchor_a, frame_a) = local(&body_a, point, axes);
        let radians = f32::to_radians;
        let limited = |motion: Motion| motion;
        let mut joint = Joint3d {
            a,
            b,
            anchor_a,
            frame_a,
            ..Default::default()
        };
        let mut target_point = point;
        match settings.joint_type {
            ArticulationType::Fixed => {}
            ArticulationType::Prismatic => {
                joint.linear = [limited(settings.motion), Motion::Locked, Motion::Locked];
                // Asymmetric limits: shift the parent's anchor to the middle.
                let middle = (settings.low + settings.high) * 0.5;
                target_point = point - axes * Vec3::X * middle;
                joint.linear_limit = (settings.high - settings.low) * 0.5;
                joint.linear_drive = Drive {
                    spring: settings.stiffness,
                    damper: settings.damping,
                    max_force: settings.force_limit,
                };
                joint.target_position = [middle - settings.target, 0.0, 0.0];
                joint.target_velocity = [-settings.target_velocity, 0.0, 0.0];
            }
            ArticulationType::Revolute | ArticulationType::Spherical => {
                joint.angular = if settings.joint_type == ArticulationType::Revolute {
                    [settings.motion, Motion::Locked, Motion::Locked]
                } else {
                    [settings.motion; 3]
                };
                joint.twist_low = radians(settings.low);
                joint.twist_high = radians(settings.high);
                joint.swing_y = radians(settings.swing);
                joint.swing_z = radians(settings.swing);
                joint.angular_drive = Drive {
                    spring: settings.stiffness,
                    damper: settings.damping,
                    max_force: settings.force_limit,
                };
                joint.target_rotation = Quat::from_rotation_x(radians(settings.target)).to_array();
                joint.target_angular_velocity = [radians(settings.target_velocity), 0.0, 0.0];
            }
        }
        let (anchor_b, frame_b) = local(&body_b, target_point, axes);
        joint.anchor_b = anchor_b;
        joint.frame_b = frame_b;
        let owner = scene
            .world
            .spawn(format!("Articulation {node}"), [0.0; 2], [0.0; 2])?;
        joint3d::attach(scene.world, owner, joint)?;
        Ok(owner)
    }

    pub fn is_empty(&self) -> bool {
        self.controllers.is_empty()
            && self.wheels.is_empty()
            && self.forces.is_empty()
            && self.cloths.is_empty()
            && self.joints.is_empty()
    }

    /// Objects whose bodies the runtime places itself (not carried by a
    /// parent): Character Controllers.
    pub fn controlled(&self) -> impl Iterator<Item = u32> + '_ {
        self.controllers.iter().map(|controller| controller.entity)
    }

    pub fn request(&mut self, node: u32, request: PhysicsRequest) {
        if self.requests.len() < 4096 {
            self.requests.push((node, request));
        }
    }

    pub fn status(&self, node: u32) -> Option<PhysicsStatus> {
        let mut status = PhysicsStatus::default();
        let mut found = false;
        if let Some(controller) = self.controllers.iter().find(|c| c.node == node) {
            status.controller = true;
            status.grounded = controller.grounded;
            status.velocity = controller.velocity;
            found = true;
        }
        if let Some(wheel) = self.wheels.iter().find(|w| w.node == node) {
            status.wheel = true;
            status.wheel_grounded = wheel.grounded;
            status.rpm = wheel.angular_speed * 60.0 / std::f32::consts::TAU;
            status.motor_torque = wheel.motor_torque;
            status.brake_torque = wheel.brake_torque;
            status.steer_angle = wheel.steer_angle;
            found = true;
        } else if let Some(wheel) = self.wheels.iter().find(|w| w.vehicle == node) {
            // On the vehicle: the first driven / steered wheel's inputs.
            status.motor_torque = self
                .wheels
                .iter()
                .find(|w| w.vehicle == node && w.settings.motor)
                .map_or(0.0, |w| w.motor_torque);
            status.steer_angle = self
                .wheels
                .iter()
                .find(|w| w.vehicle == node && w.settings.steer)
                .map_or(0.0, |w| w.steer_angle);
            status.brake_torque = wheel.brake_torque;
            found = true;
        }
        found.then_some(status)
    }

    /// Joints that broke, by owner object and kind.
    pub fn broken_joints(&self, world: &World) -> Vec<(u32, PhysicsKind)> {
        let Ok(column) = world
            .components()
            .column::<Joint3d>(joint3d::JOINT_COMPONENT)
        else {
            return Vec::new();
        };
        self.joints
            .iter()
            .filter(|(_, _, owner)| column.get(*owner).is_some_and(|joint| joint.broken))
            .map(|(node, kind, _)| (*node, *kind))
            .collect()
    }

    pub fn reset(&mut self) {
        self.requests.clear();
        self.restart_where(|_| true);
        for (cloth, pose) in self.cloths.iter_mut().zip(&self.cloth_rest) {
            cloth.reset(*pose);
        }
    }

    /// Controllers and wheels of the objects `filter` accepts stand still
    /// again.
    pub fn restart_where(&mut self, filter: impl Fn(u32) -> bool) {
        for controller in self.controllers.iter_mut().filter(|c| filter(c.node)) {
            controller.vertical = 0.0;
            controller.grounded = false;
            controller.velocity = Vec3::ZERO;
        }
        for wheel in self.wheels.iter_mut().filter(|wheel| filter(wheel.node)) {
            wheel.motor_torque = 0.0;
            wheel.brake_torque = 0.0;
            wheel.steer_angle = 0.0;
            wheel.spin = 0.0;
            wheel.angular_speed = 0.0;
            wheel.compression = 0.0;
            wheel.grounded = false;
        }
    }

    /// Before the physics step: script requests, constant forces, wheels
    /// and character controllers. `worlds` gives objects' world matrices
    /// (without wheel poses); `entity_of` maps objects to entities.
    pub fn before_step(
        &mut self,
        world: &mut World,
        dt: f32,
        worlds: &dyn Fn(u32) -> Option<Mat4>,
        entity_of: &dyn Fn(u32) -> Option<u32>,
    ) -> Result<()> {
        let requests = std::mem::take(&mut self.requests);
        let mut moves: BTreeMap<u32, (Vec3, Option<Vec3>)> = BTreeMap::new();
        for &(node, request) in &requests {
            match request {
                PhysicsRequest::Move(delta) => moves.entry(node).or_default().0 += delta,
                PhysicsRequest::SimpleMove(speed) => moves.entry(node).or_default().1 = Some(speed),
                PhysicsRequest::Force(force) | PhysicsRequest::Torque(force) => {
                    let Some(entity) = entity_of(node) else {
                        continue;
                    };
                    let column = world
                        .components_mut()
                        .column_mut::<Body3d>(BODY_COMPONENT)?;
                    let Some(body) = column.get_mut(entity) else {
                        return Err(Error("script forces need a Rigidbody".into()));
                    };
                    if body.inverse_mass == 0.0 {
                        continue;
                    }
                    if matches!(request, PhysicsRequest::Force(_)) {
                        let center = Vec3::from_array(body.position);
                        body.apply_impulse_at(force * dt, center);
                    } else {
                        turn(body, force * dt);
                    }
                }
                PhysicsRequest::Motor(value)
                | PhysicsRequest::Brake(value)
                | PhysicsRequest::Steer(value) => {
                    for wheel in &mut self.wheels {
                        let own = wheel.node == node;
                        let vehicle = wheel.vehicle == node;
                        match request {
                            PhysicsRequest::Motor(_)
                                if own || (vehicle && wheel.settings.motor) =>
                            {
                                wheel.motor_torque = value
                            }
                            PhysicsRequest::Brake(_) if own || vehicle => {
                                wheel.brake_torque = value
                            }
                            PhysicsRequest::Steer(_)
                                if own || (vehicle && wheel.settings.steer) =>
                            {
                                wheel.steer_angle = value
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        // Constant forces.
        if !self.forces.is_empty() {
            let column = world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)?;
            for (entity, settings) in &self.forces {
                let Some(body) = column.get_mut(*entity) else {
                    continue;
                };
                let q = body.orientation();
                let force = Vec3::from_array(settings.force)
                    + q * Vec3::from_array(settings.relative_force);
                let center = Vec3::from_array(body.position);
                body.apply_impulse_at(force * dt, center);
                let torque = Vec3::from_array(settings.torque)
                    + q * Vec3::from_array(settings.relative_torque);
                if torque != Vec3::ZERO {
                    turn(body, torque * dt);
                }
            }
        }
        self.step_wheels(world, dt, worlds)?;
        // Character controllers.
        for controller in &mut self.controllers {
            if world.get(controller.entity).is_err() {
                continue;
            }
            let (delta, simple) = moves.remove(&controller.node).unwrap_or_default();
            let mut displacement = delta;
            if let Some(speed) = simple {
                if controller.grounded && controller.vertical < 0.0 {
                    controller.vertical = -1.0;
                }
                controller.vertical =
                    (controller.vertical + axiom_physics::GRAVITY * dt).max(-50.0);
                displacement +=
                    Vec3::new(speed.x, 0.0, speed.z) * dt + Vec3::Y * controller.vertical * dt;
            }
            if displacement == Vec3::ZERO {
                controller.velocity = Vec3::ZERO;
                continue;
            }
            let settings = &controller.settings;
            let result = axiom_physics::character::move_capsule(
                world,
                controller.entity,
                displacement,
                axiom_physics::character::MoveSettings {
                    slope_limit: settings.slope_limit,
                    step_offset: settings.step_offset,
                    skin_width: settings.skin_width.min(settings.radius * 0.5),
                    min_move_distance: settings.min_move_distance,
                },
            )?;
            let column = world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)?;
            if let Some(body) = column.get_mut(controller.entity) {
                controller.velocity =
                    (Vec3::from_array(result.position) - Vec3::from_array(body.position)) / dt;
                body.position = result.position;
            }
            controller.grounded = result.grounded;
            if result.grounded && controller.vertical < 0.0 {
                controller.vertical = 0.0;
            }
            if result.above && controller.vertical > 0.0 {
                controller.vertical = 0.0;
            }
        }
        Ok(())
    }

    fn step_wheels(
        &mut self,
        world: &mut World,
        dt: f32,
        worlds: &dyn Fn(u32) -> Option<Mat4>,
    ) -> Result<()> {
        if self.wheels.is_empty() {
            return Ok(());
        }
        // Grounded wheels per vehicle share its weight.
        let mut grounded: BTreeMap<u32, f32> = BTreeMap::new();
        for wheel in &self.wheels {
            if wheel.grounded {
                *grounded.entry(wheel.vehicle_entity).or_default() += 1.0;
            }
        }
        for wheel in &mut self.wheels {
            let Some(pose) = worlds(wheel.node) else {
                continue;
            };
            let Some(mut vehicle) = body(world, wheel.vehicle_entity) else {
                continue;
            };
            let settings = wheel.settings.clone();
            let attach = pose.w_axis.truncate() + Vec3::from_array(settings.center);
            let up = pose.y_axis.truncate().normalize_or(Vec3::Y);
            let reach = settings.suspension_distance + settings.radius;
            let hit = axiom_physics::queries::raycast(
                world,
                axiom_physics::queries::Ray {
                    origin: attach.to_array(),
                    direction: (-up).to_array(),
                    distance: reach.max(0.002),
                    filter: axiom_physics::queries::Filter {
                        exclude: Some(wheel.vehicle_entity),
                        ..Default::default()
                    },
                },
            )?;
            let Some(hit) = hit.filter(|hit| !hit.initial_overlap) else {
                wheel.grounded = false;
                wheel.compression = 0.0;
                // Free-spinning wheel: motor speeds it up, damping slows it.
                let inertia = 0.5 * settings.mass * settings.radius * settings.radius;
                wheel.angular_speed += (wheel.motor_torque / inertia) * dt;
                wheel.angular_speed *= 1.0 / (1.0 + settings.damping_rate * dt);
                if wheel.brake_torque > 0.0 {
                    wheel.angular_speed *= 0.8;
                }
                wheel.spin += wheel.angular_speed * dt;
                continue;
            };
            let distance = hit.distance as f32;
            let compression = (reach - distance).clamp(0.0, settings.suspension_distance.max(0.0));
            let rate = (compression - wheel.compression) / dt;
            wheel.compression = compression;
            wheel.grounded = true;
            let normal = Vec3::from_array(hit.normal.map(|v| v as f32));
            let normal = if normal == Vec3::ZERO { up } else { normal };
            let point = Vec3::from_array(hit.position.map(|v| v as f32))
                + up * (settings.radius - settings.force_point).min(settings.radius);
            let contact = Vec3::from_array(hit.position.map(|v| v as f32));
            let suspension = (settings.spring * compression + settings.damper * rate).max(0.0);
            let center = Vec3::from_array(vehicle.position);
            let omega = vehicle
                .angular
                .map_or(Vec3::ZERO, |angular| Vec3::from_array(angular.velocity));
            let velocity = Vec3::from_array(vehicle.velocity) + omega.cross(contact - center);
            let steer = Quat::from_axis_angle(up, -wheel.steer_angle.to_radians());
            let forward = steer * pose.z_axis.truncate().normalize_or(Vec3::Z);
            let forward = (forward - normal * forward.dot(normal)).normalize_or(Vec3::Z);
            let side = normal.cross(forward).normalize_or(Vec3::X);
            let speed_forward = velocity.dot(forward);
            let speed_side = velocity.dot(side);
            let share = grounded
                .get(&wheel.vehicle_entity)
                .copied()
                .unwrap_or(1.0)
                .max(1.0);
            let mass = if vehicle.inverse_mass > 0.0 {
                1.0 / vehicle.inverse_mass / share
            } else {
                0.0
            };
            // Longitudinal: motor drives, brakes stop (never reverse).
            let mut longitudinal = wheel.motor_torque / settings.radius;
            if wheel.brake_torque > 0.0 {
                let stop = speed_forward.abs() * mass / dt;
                longitudinal -=
                    speed_forward.signum() * (wheel.brake_torque / settings.radius).min(stop);
            }
            let slip = if wheel.motor_torque != 0.0 && speed_forward.abs() < 1.0 {
                settings.forward.extremum_slip
            } else {
                (longitudinal / (suspension.max(1.0)))
                    .abs()
                    .min(settings.forward.asymptote_slip)
            };
            let grip_forward = settings
                .forward
                .at(slip.max(settings.forward.extremum_slip))
                * suspension;
            let longitudinal = longitudinal.clamp(-grip_forward, grip_forward);
            // Lateral: stop sliding sideways, within the tire's grip.
            let side_slip = speed_side.abs() / speed_forward.abs().max(1.0);
            let grip_side = settings.sideways.at(side_slip.max(0.05)) * suspension;
            let lateral = (-speed_side * mass / dt).clamp(-grip_side, grip_side);
            let impulse = (normal * suspension + forward * longitudinal + side * lateral) * dt;
            vehicle.apply_impulse_at(impulse, point.lerp(contact, 0.5));
            put(world, wheel.vehicle_entity, vehicle)?;
            wheel.angular_speed = speed_forward / settings.radius;
            wheel.spin += wheel.angular_speed * dt;
        }
        Ok(())
    }

    /// Wheel objects' local poses (suspension, steering and spin) to draw
    /// them with, relative to their authored local matrix.
    pub fn wheel_poses(&self) -> impl Iterator<Item = (u32, Mat4)> + '_ {
        self.wheels.iter().map(|wheel| {
            let drop = wheel.settings.suspension_distance - wheel.compression;
            let pose = Mat4::from_translation(-Vec3::Y * drop)
                // As `step_wheels` rolls it: right for a positive angle.
                * Mat4::from_rotation_y(-wheel.steer_angle.to_radians())
                * Mat4::from_rotation_x(wheel.spin);
            (wheel.node, pose)
        })
    }

    /// After the physics step: cloth.
    pub fn after_step(
        &mut self,
        world: &World,
        dt: f32,
        time: f32,
        worlds: &dyn Fn(u32) -> Option<Mat4>,
    ) -> Result<()> {
        if self.cloths.is_empty() {
            return Ok(());
        }
        let colliders: Vec<Body3d> = world
            .components()
            .column::<Body3d>(BODY_COMPONENT)?
            .iter()
            .map(|(_, body)| *body)
            .collect();
        let winds: Vec<(Mat4, WindZoneSettings)> = self
            .winds
            .iter()
            .filter_map(|(node, wind)| Some((worlds(*node)?, *wind)))
            .collect();
        for cloth in &mut self.cloths {
            let Some(pose) = worlds(cloth.node) else {
                continue;
            };
            cloth.step(dt, time, pose, &colliders, &winds);
        }
        Ok(())
    }

    pub fn cloth(&self, node: u32) -> Option<&ClothSim> {
        self.cloths.iter().find(|cloth| cloth.node == node)
    }

    pub fn cloths(&self) -> impl Iterator<Item = &ClothSim> {
        self.cloths.iter()
    }
}

/// Add an angular impulse to a body that can turn.
pub(crate) fn turn(body: &mut Body3d, impulse: Vec3) {
    let change = body.inverse_inertia_vector(impulse);
    if let Some(angular) = &mut body.angular {
        angular.velocity = (Vec3::from_array(angular.velocity) + change)
            .clamp(Vec3::splat(-200.0), Vec3::splat(200.0))
            .to_array();
    }
}

/// The nearest ancestor with an Articulation Body.
pub fn articulated_parent(
    components: &PhysicsComponents,
    parents: &BTreeMap<u32, u32>,
    node: u32,
) -> Option<u32> {
    let mut current = parents.get(&node).copied();
    let mut guard = 0;
    while let Some(parent) = current {
        if components.articulations.contains_key(&parent) {
            return Some(parent);
        }
        guard += 1;
        if guard > 4096 {
            return None;
        }
        current = parents.get(&parent).copied();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::behaviors::ScriptSource;
    use crate::physics::{
        ArticulationSettings, ArticulationType, CharacterControllerSettings, ClothSettings,
        ConstantForceSettings, JointSettings, PhysicsComponents, WheelSettings,
    };
    use crate::{BodyPhysics, BodySpec, ColliderMesh, Game, Input, Rules};
    use axiom_physics::CollisionFilter;
    use axiom_scene::{Document, Node, Scene, Transform};

    fn node(id: u32, parent: Option<u32>, translation: [f32; 3]) -> Node {
        Node {
            id,
            name: format!("N{id}"),
            parent,
            transform: Transform {
                translation,
                ..Transform::default()
            },
            asset: None,
        }
    }

    fn spec(node: u32, shape: ColliderShape, half: [f32; 3], dynamic: bool, mass: f32) -> BodySpec {
        BodySpec {
            collider: Default::default(),
            physics: BodyPhysics {
                mass,
                ..BodyPhysics::default()
            },
            node,
            half_extents: half,
            shape,
            collision: CollisionFilter::default(),
            dynamic,
        }
    }

    fn sheet() -> cloth::Mesh {
        let n = 6u32;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                vertices.push(cloth::Vertex {
                    position: [x as f32 / n as f32 - 0.5, y as f32 / n as f32 - 0.5, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                });
            }
        }
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                indices.extend([i, i + 1, i + n + 1, i + 1, i + n + 2, i + n + 1]);
            }
        }
        cloth::Mesh { vertices, indices }
    }

    #[test]
    fn doors_characters_cars_arms_and_cloth_run_in_a_game() {
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, None, [0.0, 0.0, 0.0]),
                node(2, None, [5.0, 1.2, 0.0]),
                node(3, None, [-5.0, 1.1, 0.0]),
                node(4, None, [0.0, 1.2, 6.0]),
                node(5, Some(4), [-0.9, -0.2, -1.5]),
                node(6, Some(4), [0.9, -0.2, -1.5]),
                node(7, Some(4), [-0.9, -0.2, 1.5]),
                node(8, Some(4), [0.9, -0.2, 1.5]),
                node(9, None, [10.0, 3.0, 0.0]),
                node(10, Some(9), [1.0, 0.0, 0.0]),
                node(11, None, [0.0, 5.0, -10.0]),
            ],
        })
        .unwrap();
        let rules = Rules::physics_only(vec![
            spec(1, ColliderShape::Mesh, [20.0, 0.01, 20.0], false, 1.0),
            spec(2, ColliderShape::Box, [0.05, 1.0, 0.5], true, 10.0),
            spec(4, ColliderShape::Box, [1.0, 0.25, 2.0], true, 1000.0),
        ]);
        let mut components = PhysicsComponents::default();
        // A door hinged on its edge, pushed by a constant force.
        components.hinge_joints.insert(
            2,
            JointSettings {
                anchor: [0.0, 0.0, -0.5],
                axis: [0.0, 1.0, 0.0],
                use_limits: true,
                min: -90.0,
                max: 90.0,
                ..JointSettings::new(PhysicsKind::HingeJoint)
            },
        );
        components.constant_forces.insert(
            2,
            ConstantForceSettings {
                force: [20.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        components.character_controllers.insert(
            3,
            CharacterControllerSettings {
                radius: 0.4,
                height: 2.0,
                ..Default::default()
            },
        );
        for wheel in 5..=8 {
            components.wheels.insert(
                wheel,
                WheelSettings {
                    radius: 0.4,
                    motor: wheel <= 6,
                    steer: wheel >= 7,
                    ..Default::default()
                },
            );
        }
        components.articulations.insert(
            9,
            ArticulationSettings {
                immovable: true,
                ..Default::default()
            },
        );
        components.articulations.insert(
            10,
            ArticulationSettings {
                joint_type: ArticulationType::Revolute,
                anchor: [-1.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                ..Default::default()
            },
        );
        components.cloths.insert(11, ClothSettings::default());
        let scripts = [
            ScriptSource {
                node: 3,
                path: "Scripts/hero.rhai".into(),
                source: "fn update(ctx) { ctx.simple_move = [2.0, 0.0, 0.0]; \
                         ctx.state.grounded = ctx.is_grounded; ctx }"
                    .into(),
                ..Default::default()
            },
            ScriptSource {
                node: 4,
                path: "Scripts/car.rhai".into(),
                source: "fn update(ctx) { ctx.motor_torque = 600.0; ctx }".into(),
                ..Default::default()
            },
        ];
        let mut game = Game::with_setup(&scene, &rules, |setup| {
            setup.set_collider_meshes(BTreeMap::from([(
                1,
                ColliderMesh {
                    vertices: vec![
                        [-20.0, 0.0, -20.0],
                        [20.0, 0.0, -20.0],
                        [20.0, 0.0, 20.0],
                        [-20.0, 0.0, 20.0],
                    ],
                    triangles: vec![[0, 2, 1], [0, 3, 2]],
                    one_sided: false,
                },
            )]))?;
            setup.set_behaviors(&scripts)?;
            setup.set_physics(&components, &BTreeMap::from([(11, sheet())]), Vec::new())
        })
        .unwrap();
        for _ in 0..120 {
            game.step(Input::default()).unwrap();
        }
        let at = |node: u32| game.node_world(node).unwrap().w_axis.truncate();
        // The door swung open around its hinge (at z = -0.5) and stopped
        // at its 90° limit.
        let door = at(2);
        let hinge = Vec3::new(5.0, 1.2, -0.5);
        assert!((door.distance(hinge) - 0.5).abs() < 0.08, "{door}");
        assert!(
            door.x > 5.4 && (door.z + 0.5).abs() < 0.12,
            "open 90°: {door}"
        );
        // The character walked 2 m/s on the mesh ground.
        let hero = at(3);
        assert!((hero.x + 1.0).abs() < 0.3, "2 m/s for 2 s: {hero}");
        assert!((hero.y - 1.0).abs() < 0.15, "{hero}");
        assert!(game.physics().unwrap().status(3).unwrap().grounded);
        // The car stands on its wheels and drove forward.
        let car = at(4);
        assert!(car.y > 0.3 && car.y < 1.3, "{car}");
        assert!(car.z > 6.5, "{car}");
        let wheel = game.physics().unwrap().status(5).unwrap();
        assert!(wheel.wheel_grounded && wheel.rpm > 1.0, "{wheel:?}");
        // The arm swung down from its immovable root, still 1 m away.
        let arm = at(10);
        assert!(arm.y < 2.5, "{arm}");
        assert!(
            (arm.distance(Vec3::new(10.0, 3.0, 0.0)) - 1.0).abs() < 0.08,
            "{arm}"
        );
        assert!((at(9) - Vec3::new(10.0, 3.0, 0.0)).length() < 1e-4);
        // The cloth hangs from its top edge.
        let (vertices, stamp) = game.cloth_vertices(11).unwrap();
        assert!(stamp > 0);
        assert!(vertices[0].position[1] < -0.5 && vertices[48].position[1] > 0.49);
        // Reset puts everything back.
        game.reset().unwrap();
        assert!((game.node_world(3).unwrap().w_axis.x + 5.0).abs() < 1e-4);
        // Joints need a Rigidbody.
        let mut lonely = PhysicsComponents::default();
        lonely
            .fixed_joints
            .insert(9, JointSettings::new(PhysicsKind::FixedJoint));
        let error = Game::with_setup(&scene, &Rules::physics_only(Vec::new()), |setup| {
            setup.set_physics(&lonely, &BTreeMap::new(), Vec::new())
        })
        .err()
        .unwrap();
        assert!(error.0.contains("Rigidbody"), "{}", error.0);
    }
}
