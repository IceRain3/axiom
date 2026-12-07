//! Translational 3D box and sphere physics, independent of graphics and agents.
#![forbid(unsafe_code)]

mod solver;

use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_runtime::{Components, Entity, World};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const BODY_COMPONENT: &str = "body3d";
pub const GRAVITY: f32 = -9.81;
pub(crate) const MAX_SPEED: f32 = 200.0;
pub(crate) const MAX_POSITION: f32 = 1e6;

/// Axis-aligned boxes and spheres. Sphere half_extents must all equal the radius.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderShape {
    #[default]
    Box,
    Sphere,
}

impl ColliderShape {
    pub fn is_box(&self) -> bool {
        *self == Self::Box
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
    /// Zero makes a body static; positive values are inverse mass.
    pub inverse_mass: f32,
    pub restitution: f32,
    pub friction: f32,
}

impl Body3d {
    pub fn dynamic(position: [f32; 3], half_extents: [f32; 3]) -> Self {
        Self {
            position,
            velocity: [0.0; 3],
            half_extents,
            shape: ColliderShape::Box,
            inverse_mass: 1.0,
            restitution: 0.15,
            friction: 0.6,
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

    pub fn fixed_sphere(position: [f32; 3], radius: f32) -> Self {
        Self {
            inverse_mass: 0.0,
            ..Self::dynamic_sphere(position, radius)
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .position
            .iter()
            .any(|v| !(-MAX_POSITION..=MAX_POSITION).contains(v))
            || self
                .velocity
                .iter()
                .any(|v| !(-MAX_SPEED..=MAX_SPEED).contains(v))
            || self
                .half_extents
                .iter()
                .any(|v| !(0.005..=500.0).contains(v))
            || (self.shape == ColliderShape::Sphere
                && self.half_extents != [self.half_extents[0]; 3])
            || !(0.0..=1000.0).contains(&self.inverse_mass)
            || !(0.0..=1.0).contains(&self.restitution)
            || !(0.0..=1.0).contains(&self.friction)
            || (self.inverse_mass == 0.0 && self.velocity != [0.0; 3])
        {
            return Err(Error("invalid body3d parameters".into()));
        }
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
                "shape": {"type": "string", "enum": ["box", "sphere"], "default": "box", "description": "Sphere requires all half_extents equal to its radius."},
                "inverse_mass": {"type": "number", "minimum": 0, "maximum": 1000},
                "restitution": {"type": "number", "minimum": 0, "maximum": 1},
                "friction": {"type": "number", "minimum": 0, "maximum": 1}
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
    if let Ok(column) = components.column_mut::<Body3d>(BODY_COMPONENT) {
        solver::step(column.values_mut(), dt as f32);
    }
}

pub fn initialize(world: &mut World) -> Result<()> {
    world.register_component_system(
        BODY_COMPONENT,
        Body3d::schema(),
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
