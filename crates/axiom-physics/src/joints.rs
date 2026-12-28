//! Native center-distance constraints solved in the same contact iterations.
use crate::{Body3d, BODY_COMPONENT, MAX_SPEED};
use axiom_core::{Error, Result};
use axiom_runtime::{Column, World};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const DISTANCE_COMPONENT: &str = "distance_joint";
pub const MAX_DISTANCE_JOINTS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceSettings {
    pub rest_length: f32,
    /// Fraction of positional error removed per solver iteration.
    pub stiffness: f32,
    /// Fraction of relative radial velocity removed per iteration.
    pub damping: f32,
}

impl DistanceSettings {
    pub fn validate(&self) -> Result<()> {
        if !(0.005..=1000.0).contains(&self.rest_length)
            || !(0.0..=1.0).contains(&self.stiffness)
            || !(0.0..=1.0).contains(&self.damping)
        {
            return Err(Error("invalid distance joint settings".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DistanceJoint {
    pub a: u32,
    pub b: u32,
    pub settings: DistanceSettings,
}

impl DistanceJoint {
    pub fn validate(&self) -> Result<()> {
        if self.a == 0 || self.b == 0 || self.a == self.b {
            return Err(Error("distance joint needs two distinct bodies".into()));
        }
        self.settings.validate()
    }
}

/// Opt in after initializing native physics. Joints are ordinary typed
/// components, so world checkpoints and persistence retain their values.
pub fn initialize(world: &mut World) -> Result<()> {
    world.components().column::<Body3d>(BODY_COMPONENT)?;
    world.components_mut().register(
        DISTANCE_COMPONENT,
        json!({"type":"object","additionalProperties":false,"required":["a","b","settings"],"properties":{
            "a":{"type":"integer","minimum":1,"maximum":u32::MAX},
            "b":{"type":"integer","minimum":1,"maximum":u32::MAX},
            "settings":{"type":"object","additionalProperties":false,"required":["rest_length","stiffness","damping"],"properties":{
                "rest_length":{"type":"number","minimum":0.005,"maximum":1000},
                "stiffness":{"type":"number","minimum":0,"maximum":1},
                "damping":{"type":"number","minimum":0,"maximum":1}
            }}
        }}),
        DistanceJoint::validate,
    )
}

/// Attach or replace one joint on an existing owner entity. Endpoints must
/// currently exist and have body3d; duplicate unordered pairs are rejected.
pub fn attach(world: &mut World, owner: u32, joint: DistanceJoint) -> Result<()> {
    joint.validate()?;
    world.get(owner)?;
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
    let a = bodies
        .get(joint.a)
        .ok_or_else(|| Error("missing first joint body".into()))?;
    let b = bodies
        .get(joint.b)
        .ok_or_else(|| Error("missing second joint body".into()))?;
    if a.inverse_mass + b.inverse_mass == 0.0 {
        return Err(Error("joint requires a dynamic endpoint".into()));
    }
    let joints = world
        .components()
        .column::<DistanceJoint>(DISTANCE_COMPONENT)?;
    if joints.get(owner).is_none() && joints.len() >= MAX_DISTANCE_JOINTS {
        return Err(Error("distance joint capacity exceeded".into()));
    }
    if joints.iter().any(|(id, existing)| {
        id != owner
            && ((existing.a == joint.a && existing.b == joint.b)
                || (existing.a == joint.b && existing.b == joint.a))
    }) {
        return Err(Error("duplicate distance joint pair".into()));
    }
    world.insert_component(owner, DISTANCE_COMPONENT, joint)
}

pub(crate) struct Constraint {
    a: usize,
    b: usize,
    settings: DistanceSettings,
}

pub(crate) fn compile(joints: &Column<DistanceJoint>, bodies: &Column<Body3d>) -> Vec<Constraint> {
    let mut result = Vec::with_capacity(joints.len().min(MAX_DISTANCE_JOINTS));
    // Native low-level storage remains trusted. Invalid or dangling joints
    // are inactive rather than dereferencing a stale dense index.
    for (_, joint) in joints.iter().take(MAX_DISTANCE_JOINTS) {
        if joint.validate().is_err() {
            continue;
        }
        if let (Some(a), Some(b)) = (bodies.dense_index(joint.a), bodies.dense_index(joint.b)) {
            result.push(Constraint {
                a,
                b,
                settings: joint.settings,
            });
        }
    }
    result
}

impl Constraint {
    pub(crate) fn bodies(&self) -> [usize; 2] {
        [self.a, self.b]
    }

    pub(crate) fn solve(&self, bodies: &mut [Body3d]) {
        let (a, b) = if self.a < self.b {
            let (left, right) = bodies.split_at_mut(self.b);
            (&mut left[self.a], &mut right[0])
        } else {
            let (left, right) = bodies.split_at_mut(self.a);
            (&mut right[0], &mut left[self.b])
        };
        let total = a.inverse_mass + b.inverse_mass;
        if total <= 0.0 {
            return;
        }
        let pa = Vec3::from_array(a.position);
        let pb = Vec3::from_array(b.position);
        let delta = pb - pa;
        let distance = delta.length();
        let normal = if distance > 1e-6 {
            delta / distance
        } else {
            Vec3::X
        };
        let wa = a.inverse_mass / total;
        let wb = b.inverse_mass / total;
        // Bound each correction for highly stretched or inconsistent chains.
        let error =
            ((distance - self.settings.rest_length) * self.settings.stiffness).clamp(-1.0, 1.0);
        let correction = normal * error;
        a.position = (pa + correction * wa).to_array();
        b.position = (pb - correction * wb).to_array();
        let va = Vec3::from_array(a.velocity);
        let vb = Vec3::from_array(b.velocity);
        let radial = (vb - va).dot(normal);
        let change = normal * radial * self.settings.damping;
        let clamp =
            |velocity: Vec3| velocity.clamp(Vec3::splat(-MAX_SPEED), Vec3::splat(MAX_SPEED));
        a.velocity = clamp(va + change * wa).to_array();
        b.velocity = clamp(vb - change * wb).to_array();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(world: &mut World, body: Body3d) -> u32 {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    fn distance(world: &World, a: u32, b: u32) -> f32 {
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        Vec3::from_array(bodies.get(a).unwrap().position)
            .distance(Vec3::from_array(bodies.get(b).unwrap().position))
    }

    fn joint(a: u32, b: u32) -> DistanceJoint {
        DistanceJoint {
            a,
            b,
            settings: DistanceSettings {
                rest_length: 2.0,
                stiffness: 1.0,
                damping: 1.0,
            },
        }
    }

    #[test]
    fn suspended_body_retains_distance_and_checkpoint_state() {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        initialize(&mut world).unwrap();
        let anchor = add(&mut world, Body3d::fixed_sphere([0.0, 5.0, 0.0], 0.1));
        let body = add(&mut world, Body3d::dynamic_sphere([2.0, 5.0, 0.0], 0.1));
        attach(&mut world, body, joint(anchor, body)).unwrap();
        let checkpoint = world.checkpoint().unwrap();
        for _ in 0..120 {
            world.step(1).unwrap();
            assert!((distance(&world, anchor, body) - 2.0).abs() < 1e-4);
        }
        let first = world.encode_state().unwrap();
        world.rollback(checkpoint).unwrap();
        world.step(120).unwrap();
        assert_eq!(world.encode_state().unwrap(), first);
        world.despawn(anchor).unwrap();
        world.step(1).unwrap();
        assert!(world.get(body).is_ok());
    }

    #[test]
    fn rejects_invalid_and_duplicate_joints_and_solves_two_dynamic_bodies() {
        let mut world = World::default();
        crate::initialize(&mut world).unwrap();
        initialize(&mut world).unwrap();
        let a = add(&mut world, Body3d::dynamic_sphere([0.0; 3], 0.1));
        let b = add(&mut world, Body3d::dynamic_sphere([4.0, 0.0, 0.0], 0.1));
        assert!(attach(&mut world, a, joint(a, a)).is_err());
        assert!(attach(&mut world, a, joint(a, 999)).is_err());
        attach(&mut world, a, joint(a, b)).unwrap();
        assert!(attach(&mut world, b, joint(b, a)).is_err());
        world.step(1).unwrap();
        assert!((distance(&world, a, b) - 2.0).abs() < 1e-5);
        let bodies = world.components().column::<Body3d>(BODY_COMPONENT).unwrap();
        assert!((bodies.get(a).unwrap().position[0] - 1.0).abs() < 1e-5);
        assert!((bodies.get(b).unwrap().position[0] - 3.0).abs() < 1e-5);
    }
}
