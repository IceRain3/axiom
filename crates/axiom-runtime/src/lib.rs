//! Headless world and fixed-step simulation. No model or transport dependencies.
#![forbid(unsafe_code)]

mod commands;
mod components;
mod extensions;
mod ids;
mod persistence;
mod state;

pub use ids::{IdHasher, IdMap};

pub use components::{Changes, Column, Component, ComponentKind, Components};
pub use persistence::{MAX_STATE_BYTES, MAX_STATE_VALUES};
pub use state::{SystemFn, SystemSpec};

use axiom_core::{Error, Plugin, PluginContext, Result};
use serde::{Deserialize, Serialize};

pub const FIXED_DT: f64 = axiom_core::FIXED_STEP_SECONDS;
pub const MAX_ENTITIES: usize = 200_000;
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
    /// None of them has a speed of its own, as far as is known.
    still: bool,
    indices: IdMap<usize>,
    next_id: u32,
    tick: u64,
    components: Components,
    /// Entities set aside with their components (see [`World::park`]).
    parked: std::collections::BTreeMap<u32, state::Parked>,
    systems: Vec<state::System>,
    checkpoints: std::collections::BTreeMap<u32, state::Snapshot>,
    next_checkpoint: u32,
    /// Another number whenever an entity came or went.
    census: u64,
}

fn another() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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
        self.census = another();
        self.indices.insert(id, self.entities.len());
        self.still = false;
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

    /// Whether the entity is in the world (parked ones are not).
    /// A number that is the same as long as the same entities are there.
    pub fn census(&self) -> u64 {
        self.census
    }

    pub fn contains(&self, id: u32) -> bool {
        self.indices.contains_key(&id)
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
        self.census = another();
        self.indices.remove(&id);
        self.components.remove_entity(id);
        self.entities.swap_remove(index);
        if let Some(moved) = self.entities.get(index) {
            self.indices.insert(moved.id, index);
        }
        Ok(())
    }

    /// Set an entity aside with all its components: until
    /// [`World::unpark`] it is gone for every system, query and lookup, yet
    /// keeps its ID and values (an inactive object).
    pub fn park(&mut self, id: u32) -> Result<()> {
        let index = self.index(id)?;
        self.census = another();
        self.indices.remove(&id);
        let entity = self.entities.swap_remove(index);
        if let Some(moved) = self.entities.get(index) {
            self.indices.insert(moved.id, index);
        }
        let components = self.components.park(id);
        self.parked.insert(id, state::Parked { entity, components });
        Ok(())
    }

    /// Bring a parked entity back as it was.
    pub fn unpark(&mut self, id: u32) -> Result<()> {
        let parked = self
            .parked
            .remove(&id)
            .ok_or_else(|| Error(format!("entity {id} is not parked")))?;
        self.census = another();
        self.indices.insert(id, self.entities.len());
        self.still = false;
        self.entities.push(parked.entity);
        self.components.unpark(parked.components);
        Ok(())
    }

    pub fn is_parked(&self, id: u32) -> bool {
        self.parked.contains_key(&id)
    }

    /// Forget a parked entity (destroying an inactive object).
    pub fn discard_parked(&mut self, id: u32) -> bool {
        self.parked.remove(&id).is_some()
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
        self.still = false;
        Ok(())
    }

    /// The hot path uses typed values, not JSON, reflection or dynamic dispatch.
    pub fn step(&mut self, steps: u32) -> Result<()> {
        if !(1..=MAX_STEPS).contains(&steps) {
            return Err(Error(format!("steps must be in 1..={MAX_STEPS}")));
        }
        for _ in 0..steps {
            self.step_by(FIXED_DT)?;
        }
        Ok(())
    }

    /// One tick of `dt` seconds, at most the fixed step (slow motion runs
    /// shorter ticks).
    pub fn step_by(&mut self, dt: f64) -> Result<()> {
        if !(dt > 0.0 && dt <= FIXED_DT) {
            return Err(Error("a tick lasts at most the fixed step".into()));
        }
        let tick = self
            .tick
            .checked_add(1)
            .ok_or_else(|| Error("tick overflow".into()))?;
        if !self.still {
            self.still = true;
            for entity in &mut self.entities {
                entity.position[0] += entity.velocity[0] * dt;
                entity.position[1] += entity.velocity[1] * dt;
                self.still &= entity.velocity == [0.0; 2];
            }
        }
        for system in &self.systems {
            (system.run)(&self.entities, &mut self.components, dt);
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
    fn entities_go_on_however_they_got_their_speed() {
        let mut world = World::default();
        let still = world.spawn("still".into(), [1.0; 2], [0.0; 2]).unwrap();
        world.step(2).unwrap();
        let place = |world: &World, id| world.get(id).unwrap().position[0];
        let quick = world.spawn("quick".into(), [0.0; 2], [60.0, 0.0]).unwrap();
        world.step(1).unwrap();
        assert!((place(&world, quick) - 1.0).abs() < 1e-9);
        world.set_velocity(quick, [0.0; 2]).unwrap();
        world.step(2).unwrap();
        world.set_velocity(still, [60.0, 0.0]).unwrap();
        world.step(1).unwrap();
        assert!((place(&world, still) - 2.0).abs() < 1e-9);
        assert!((place(&world, quick) - 1.0).abs() < 1e-9);
    }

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
    fn parked_entities_are_gone_until_unparked_and_follow_checkpoints() {
        let mut world = World::default();
        world.register_kind("health", ComponentKind::I64).unwrap();
        let ids: Vec<u32> = (0..3)
            .map(|at| {
                let id = world.spawn(format!("e{at}"), [0.0; 2], [1.0, 0.0]).unwrap();
                world.insert_component(id, "health", i64::from(id)).unwrap();
                id
            })
            .collect();
        world.park(ids[0]).unwrap();
        assert!(world.get(ids[0]).is_err() && world.park(ids[0]).is_err());
        assert!(world.is_parked(ids[0]));
        let checkpoint = world.checkpoint().unwrap();
        world.step(60).unwrap();
        world.unpark(ids[0]).unwrap();
        // It did not move meanwhile and kept its components.
        assert_eq!(world.get(ids[0]).unwrap().position, [0.0; 2]);
        for id in &ids {
            let column = world.components().column::<i64>("health").unwrap();
            assert_eq!(column.get(*id), Some(&i64::from(*id)));
        }
        // Back into the checkpoint's parked state from any later one.
        world.insert_component(ids[0], "health", 7_i64).unwrap();
        world.repark(checkpoint, ids[0]).unwrap();
        world.despawn(ids[1]).unwrap();
        assert!(world.repark(checkpoint, ids[1]).is_err());
        world.unpark(ids[0]).unwrap();
        let health = world.components().column::<i64>("health").unwrap();
        assert_eq!(health.get(ids[0]), Some(&i64::from(ids[0])));
        world.rollback(checkpoint).unwrap();
        assert!(world.is_parked(ids[0]) && world.get(ids[0]).is_err());
        assert!(world.discard_parked(ids[0]) && world.unpark(ids[0]).is_err());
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
