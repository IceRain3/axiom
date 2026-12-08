//! Headless world and fixed-step simulation. No model or transport dependencies.
#![forbid(unsafe_code)]

mod commands;
mod components;
mod extensions;
mod persistence;
mod state;

pub use components::{Column, Component, ComponentKind, Components};
pub use persistence::{MAX_STATE_BYTES, MAX_STATE_VALUES};
pub use state::{SystemFn, SystemSpec};

use axiom_core::{Error, Plugin, PluginContext, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const FIXED_DT: f64 = axiom_core::FIXED_STEP_SECONDS;
pub const MAX_ENTITIES: usize = 100_000;
pub const MAX_STEPS: u32 = 120;
const MAX_INPUT_COORD: f64 = 1.0e9;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id: u32,
    pub name: String,
    pub position: [f64; 2],
    pub velocity: [f64; 2],
}

/// Dense storage for the initial fixed-layout world. IDs never alias deleted entities.
#[derive(Default)]
pub struct World {
    entities: Vec<Entity>,
    indices: HashMap<u32, usize>,
    next_id: u32,
    tick: u64,
    components: Components,
    systems: Vec<state::System>,
    checkpoints: std::collections::BTreeMap<u32, state::Snapshot>,
    next_checkpoint: u32,
}

impl World {
    pub fn spawn(&mut self, name: String, position: [f64; 2], velocity: [f64; 2]) -> Result<u32> {
        validate_name(&name)?;
        validate_vector(position)?;
        validate_vector(velocity)?;
        if self.entities.len() >= MAX_ENTITIES {
            return Err(Error("entity limit reached".into()));
        }
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error("entity IDs exhausted".into()))?;
        self.next_id = id;
        self.indices.insert(id, self.entities.len());
        self.entities.push(Entity {
            id,
            name,
            position,
            velocity,
        });
        Ok(id)
    }

    pub fn get(&self, id: u32) -> Result<&Entity> {
        let index = self.index(id)?;
        Ok(&self.entities[index])
    }

    fn index(&self, id: u32) -> Result<usize> {
        self.indices
            .get(&id)
            .copied()
            .ok_or_else(|| Error(format!("unknown entity: {id}")))
    }

    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn despawn(&mut self, id: u32) -> Result<()> {
        let index = self.index(id)?;
        self.indices.remove(&id);
        self.components.remove_entity(id);
        self.entities.swap_remove(index);
        if let Some(moved) = self.entities.get(index) {
            self.indices.insert(moved.id, index);
        }
        Ok(())
    }

    pub fn set_name(&mut self, id: u32, name: String) -> Result<()> {
        validate_name(&name)?;
        let index = self.index(id)?;
        self.entities[index].name = name;
        Ok(())
    }

    pub fn set_position(&mut self, id: u32, value: [f64; 2]) -> Result<()> {
        validate_vector(value)?;
        let index = self.index(id)?;
        self.entities[index].position = value;
        Ok(())
    }

    pub fn set_velocity(&mut self, id: u32, value: [f64; 2]) -> Result<()> {
        validate_vector(value)?;
        let index = self.index(id)?;
        self.entities[index].velocity = value;
        Ok(())
    }

    /// The hot path uses typed values, not JSON, reflection or dynamic dispatch.
    pub fn step(&mut self, steps: u32) -> Result<()> {
        if !(1..=MAX_STEPS).contains(&steps) {
            return Err(Error(format!("steps must be in 1..={MAX_STEPS}")));
        }
        let tick = self
            .tick
            .checked_add(u64::from(steps))
            .ok_or_else(|| Error("tick overflow".into()))?;
        for _ in 0..steps {
            for entity in &mut self.entities {
                entity.position[0] += entity.velocity[0] * FIXED_DT;
                entity.position[1] += entity.velocity[1] * FIXED_DT;
            }
            for system in &self.systems {
                (system.run)(&self.entities, &mut self.components, FIXED_DT);
            }
        }
        self.tick = tick;
        Ok(())
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > 128 {
        return Err(Error(
            "name must contain 1..=128 non-blank characters".into(),
        ));
    }
    Ok(())
}

fn validate_vector(value: [f64; 2]) -> Result<()> {
    if value
        .iter()
        .any(|v| !v.is_finite() || v.abs() > MAX_INPUT_COORD)
    {
        return Err(Error(
            "vector values must be finite and within +/-1e9".into(),
        ));
    }
    Ok(())
}

pub struct RuntimePlugin;

impl Plugin for RuntimePlugin {
    fn name(&self) -> &'static str {
        "world"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(World::default())?;
        context.on_phase(axiom_core::Phase::Fixed, |services, _| {
            services
                .get_mut::<World>()
                .ok_or_else(|| Error("missing world".into()))?
                .step(1)
        })?;
        commands::register(context)?;
        extensions::register(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use serde_json::json;

    #[test]
    fn fixed_steps_match_repeated_steps() {
        let mut a = World::default();
        let mut b = World::default();
        for world in [&mut a, &mut b] {
            world.spawn("ship".into(), [0.0; 2], [6.0, -3.0]).unwrap();
        }
        a.step(60).unwrap();
        for _ in 0..60 {
            b.step(1).unwrap();
        }
        assert_eq!(a.entities(), b.entities());
        assert_eq!(a.tick(), 60);
        let pos = a.entities()[0].position;
        assert!((pos[0] - 6.0).abs() < 1e-10);
        assert!((pos[1] + 3.0).abs() < 1e-10);
    }

    #[test]
    fn dense_removal_preserves_ids() {
        let mut world = World::default();
        let a = world.spawn("a".into(), [0.0; 2], [0.0; 2]).unwrap();
        let b = world.spawn("b".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.despawn(a).unwrap();
        assert!(world.get(a).is_err());
        assert_eq!(world.get(b).unwrap().name, "b");
        let c = world.spawn("c".into(), [0.0; 2], [0.0; 2]).unwrap();
        assert!(c > b);
    }

    #[test]
    fn invalid_mutations_leave_state_unchanged() {
        let mut world = World::default();
        let id = world.spawn("a".into(), [0.0; 2], [0.0; 2]).unwrap();
        assert!(world.set_position(id, [f64::NAN, 1.0]).is_err());
        assert!(world.set_name(id, " ".into()).is_err());
        assert!(world.step(MAX_STEPS + 1).is_err());
        assert_eq!(world.get(id).unwrap().position, [0.0; 2]);
        assert_eq!(world.get(id).unwrap().name, "a");
        assert_eq!(world.tick(), 0);
    }

    #[test]
    fn plugin_commands_drive_world() {
        let mut engine = Engine::new();
        engine.add(RuntimePlugin).unwrap();
        let spawned = engine
            .invoke("world.spawn", json!({"name": "player"}))
            .unwrap();
        let id = spawned["id"].as_u64().unwrap();
        engine
            .invoke(
                "world.set_component",
                json!({"id": id, "component": "velocity", "value": [60, 0]}),
            )
            .unwrap();
        engine.invoke("world.step", json!({"steps": 2})).unwrap();
        let entity = engine.invoke("world.get", json!({"id": id})).unwrap();
        assert_eq!(entity["position"], json!([2.0, 0.0]));
        assert!(engine
            .invoke("world.step", json!({"steps": 1, "extra": true}))
            .is_err());
        assert!(engine
            .invoke(
                "world.set_component",
                json!({"id": id, "component": "velocity", "value": [1]}),
            )
            .is_err());
        assert_eq!(engine.services().get::<World>().unwrap().tick(), 2);
    }
}
