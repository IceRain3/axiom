//! World-level component API, sequential native systems and in-memory checkpoints.
use crate::components::{builtin, valid_name};
use crate::IdMap;
use crate::{Component, ComponentKind, Components, Entity, World};
use axiom_core::{Error, Result};
use serde_json::{json, Value};

const MAX_CHECKPOINTS: usize = 4;
const MAX_SYSTEMS: usize = 64;

/// Native systems run once per tick after the built-in movement system.
pub type SystemFn = fn(&[Entity], &mut Components, f64);

/// Registration-time ordering constraints for a native system. All referenced
/// names must exist in the current schedule or the same registration batch.
pub struct SystemSpec<'a> {
    pub name: &'a str,
    pub after: &'a [&'a str],
    pub before: &'a [&'a str],
    pub run: SystemFn,
}

#[derive(Clone)]
pub(crate) struct System {
    name: String,
    after: Vec<String>,
    before: Vec<String>,
    pub(crate) run: SystemFn,
}

fn compile_systems(systems: &[System]) -> Result<Vec<System>> {
    let count = systems.len();
    let mut edges = vec![vec![false; count]; count];
    let mut incoming = vec![0; count];
    let mut add_edge = |from: usize, to: usize| {
        if !edges[from][to] {
            edges[from][to] = true;
            incoming[to] += 1;
        }
    };
    let resolve = |name: &str| {
        systems
            .iter()
            .position(|system| system.name == name)
            .ok_or_else(|| Error(format!("unknown system dependency: {name}")))
    };
    for (index, system) in systems.iter().enumerate() {
        for name in &system.after {
            if name != "movement" {
                add_edge(resolve(name)?, index);
            }
        }
        for name in &system.before {
            if name == "movement" {
                return Err(Error("native systems cannot precede movement".into()));
            }
            add_edge(index, resolve(name)?);
        }
    }
    let mut emitted = vec![false; count];
    let mut ordered = Vec::with_capacity(count);
    for _ in 0..count {
        let index = (0..count)
            .find(|&index| !emitted[index] && incoming[index] == 0)
            .ok_or_else(|| Error("cycle in native system dependencies".into()))?;
        emitted[index] = true;
        ordered.push(systems[index].clone());
        for (next, &edge) in edges[index].iter().enumerate() {
            if edge {
                incoming[next] -= 1;
            }
        }
    }
    Ok(ordered)
}

/// An entity set aside by [`World::park`].
#[derive(Clone)]
pub(crate) struct Parked {
    pub(crate) entity: Entity,
    pub(crate) components: crate::components::ParkedComponents,
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    parked: std::collections::BTreeMap<u32, Parked>,
    entities: Vec<Entity>,
    indices: IdMap<usize>,
    tick: u64,
    components: Components,
    systems: Vec<System>,
}

impl World {
    pub fn components(&self) -> &Components {
        &self.components
    }

    pub fn components_mut(&mut self) -> &mut Components {
        &mut self.components
    }

    pub fn register_kind(&mut self, name: &str, kind: ComponentKind) -> Result<()> {
        self.components.register_kind(name, kind)
    }

    pub fn insert_component<T: Component>(&mut self, id: u32, name: &str, value: T) -> Result<()> {
        self.get(id)?;
        self.components.insert(name, id, value)
    }

    pub fn set_custom(&mut self, id: u32, name: &str, value: Value) -> Result<()> {
        self.get(id)?;
        self.components.set_json(name, id, value)
    }

    pub fn get_component(&self, id: u32, name: &str) -> Result<Value> {
        let entity = self.get(id)?;
        match name {
            "name" => Ok(json!(entity.name)),
            "position" => Ok(json!(entity.position)),
            "velocity" => Ok(json!(entity.velocity)),
            _ => self.components.get_json(name, id),
        }
    }

    pub fn remove_component(&mut self, id: u32, name: &str) -> Result<bool> {
        self.get(id)?;
        if builtin(name) {
            return Err(Error("built-in fields cannot be removed".into()));
        }
        self.components.remove(name, id)
    }

    pub fn component_descriptors(&self) -> Vec<Value> {
        let vector = json!({"type": "array", "minItems": 2, "maxItems": 2,
            "items": {"type": "number", "minimum": -1e9, "maximum": 1e9}});
        let mut result = vec![
            json!({"name": "name", "schema": {"type": "string", "minLength": 1, "maxLength": 128}}),
            json!({"name": "position", "schema": vector}),
            json!({"name": "velocity", "schema": vector}),
        ];
        result.extend(self.components.descriptors());
        result
    }

    /// Match all component names. Return total matches and a bounded page of IDs.
    pub fn query(&self, all: &[String], offset: usize, limit: usize) -> Result<(usize, Vec<u32>)> {
        if !(1..=1000).contains(&limit) || all.len() > 35 {
            return Err(Error("query exceeds filter or page limits".into()));
        }
        for name in all {
            if !builtin(name) && !self.components.registered(name) {
                return Err(Error(format!("unknown component: {name}")));
            }
        }
        let mut total = 0;
        let mut page = Vec::new();
        for entity in &self.entities {
            if all
                .iter()
                .all(|name| builtin(name) || self.components.contains(name, entity.id))
            {
                if total >= offset && page.len() < limit {
                    page.push(entity.id);
                }
                total += 1;
            }
        }
        Ok((total, page))
    }

    fn validate_system(&self, name: &str) -> Result<()> {
        if !valid_name(name)
            || name == "movement"
            || self.systems.iter().any(|system| system.name == name)
        {
            return Err(Error(format!("invalid or duplicate system: {name}")));
        }
        if self.systems.len() >= MAX_SYSTEMS {
            return Err(Error("system limit reached".into()));
        }
        Ok(())
    }

    pub fn register_system(&mut self, name: &str, run: SystemFn) -> Result<()> {
        self.register_systems(&[SystemSpec {
            name,
            after: &[],
            before: &[],
            run,
        }])
    }

    /// Atomically register and compile a batch. Existing and newly declared
    /// systems may be referenced in either direction. Ties use the previous
    /// schedule followed by new declaration order. The tick loop is unchanged.
    pub fn register_systems(&mut self, specs: &[SystemSpec<'_>]) -> Result<()> {
        if specs.len() > MAX_SYSTEMS - self.systems.len() {
            return Err(Error("system limit reached".into()));
        }
        let mut candidate = self.systems.clone();
        for spec in specs {
            self.validate_system(spec.name)?;
            if candidate.iter().any(|system| system.name == spec.name)
                || spec.after.len().saturating_add(spec.before.len()) > MAX_SYSTEMS
            {
                return Err(Error("duplicate system or dependency limit reached".into()));
            }
            candidate.push(System {
                name: spec.name.into(),
                after: spec.after.iter().map(|name| (*name).into()).collect(),
                before: spec.before.iter().map(|name| (*name).into()).collect(),
                run: spec.run,
            });
        }
        self.systems = compile_systems(&candidate)?;
        Ok(())
    }

    /// Register a component and its system together, without partial registration on error.
    pub fn register_component_system<T: Component>(
        &mut self,
        name: &str,
        schema: impl Into<std::sync::Arc<Value>>,
        validate: fn(&T) -> Result<()>,
        system: &str,
        run: SystemFn,
    ) -> Result<()> {
        self.validate_system(system)?;
        self.components.register(name, schema, validate)?;
        self.systems.push(System {
            name: system.into(),
            after: Vec::new(),
            before: Vec::new(),
            run,
        });
        Ok(())
    }

    pub fn system_names(&self) -> Vec<&str> {
        std::iter::once("movement")
            .chain(self.systems.iter().map(|system| system.name.as_str()))
            .collect()
    }

    /// Copy the native world state, including registered component types and systems.
    pub fn checkpoint(&mut self) -> Result<u32> {
        if self.checkpoints.len() >= MAX_CHECKPOINTS {
            return Err(Error("checkpoint limit reached; drop one first".into()));
        }
        let id = self
            .next_checkpoint
            .checked_add(1)
            .ok_or_else(|| Error("checkpoint IDs exhausted".into()))?;
        self.checkpoints.insert(
            id,
            Snapshot {
                parked: self.parked.clone(),
                entities: self.entities.clone(),
                indices: self.indices.clone(),
                tick: self.tick,
                components: self.components.clone(),
                systems: self.systems.clone(),
            },
        );
        self.next_checkpoint = id;
        Ok(id)
    }

    /// Restore a copy without recycling entity or checkpoint IDs.
    pub fn rollback(&mut self, id: u32) -> Result<()> {
        let snapshot = self
            .checkpoints
            .get(&id)
            .ok_or_else(|| Error(format!("unknown checkpoint: {id}")))?
            .clone();
        self.parked = snapshot.parked;
        self.entities = snapshot.entities;
        self.still = false;
        self.indices = snapshot.indices;
        self.census = crate::another();
        self.tick = snapshot.tick;
        self.components = snapshot.components;
        self.systems = snapshot.systems;
        Ok(())
    }

    /// Put an entity that was parked at a checkpoint back into that state,
    /// wherever it is now (a pooled object returning to its pool).
    pub fn repark(&mut self, checkpoint: u32, id: u32) -> Result<()> {
        let parked = self
            .checkpoints
            .get(&checkpoint)
            .and_then(|snapshot| snapshot.parked.get(&id))
            .ok_or_else(|| Error(format!("entity {id} was not parked at that checkpoint")))?
            .clone();
        if self.get(id).is_ok() {
            self.despawn(id)?;
        }
        self.parked.insert(id, parked);
        Ok(())
    }

    /// Move everything of another world in, parked entities as parked ones,
    /// as if it had been here at `checkpoint` already. Its ids grow by `by`,
    /// at least [`World::next_place`]; references to entities inside its
    /// components are the caller's to change before.
    pub fn adopt(&mut self, other: World, checkpoint: u32, by: u32) -> Result<()> {
        let count = other.entities.len() + other.parked.len();
        if self.entities.len() + self.parked.len() + count > crate::MAX_ENTITIES {
            return Err(Error("entity limit reached".into()));
        }
        let last = by
            .checked_add(other.next_id)
            .ok_or_else(|| Error("entity IDs exhausted".into()))?;
        if by < self.next_id {
            return Err(Error("the ids of the other world are taken".into()));
        }
        let snapshot = self
            .checkpoints
            .get_mut(&checkpoint)
            .ok_or_else(|| Error(format!("unknown checkpoint: {checkpoint}")))?;
        let id = move |id: u32| id + by;
        self.components.learn(&other.components)?;
        snapshot.components.learn(&other.components)?;
        snapshot.components.absorb(other.components.clone(), &id);
        self.components.absorb(other.components, &id);
        self.still = false;
        for mut entity in other.entities {
            entity.id = id(entity.id);
            self.census = crate::another();
            for (entities, indices) in [
                (&mut self.entities, &mut self.indices),
                (&mut snapshot.entities, &mut snapshot.indices),
            ] {
                indices.insert(entity.id, entities.len());
                entities.push(entity.clone());
            }
        }
        for (old, parked) in other.parked {
            let mut entity = parked.entity;
            entity.id = id(old);
            let components = parked.components.renamed(&id);
            let parked = Parked { entity, components };
            snapshot.parked.insert(id(old), parked.clone());
            self.parked.insert(id(old), parked);
        }
        self.next_id = last;
        Ok(())
    }

    /// What to add to the ids of a world [`World::adopt`] takes in next.
    pub fn next_place(&self) -> u32 {
        self.next_id
    }

    /// Forget entities for good, here and at a checkpoint: they do not come
    /// back with a rollback.
    pub fn forget(&mut self, checkpoint: u32, ids: &std::collections::HashSet<u32>) {
        fn keep(
            entities: &mut Vec<Entity>,
            indices: &mut IdMap<usize>,
            ids: &std::collections::HashSet<u32>,
        ) {
            entities.retain(|entity| !ids.contains(&entity.id));
            let places = entities.iter().enumerate();
            *indices = places.map(|(at, entity)| (entity.id, at)).collect();
        }
        for &id in ids {
            self.components.remove_entity(id);
            self.parked.remove(&id);
        }
        self.census = crate::another();
        keep(&mut self.entities, &mut self.indices, ids);
        if let Some(snapshot) = self.checkpoints.get_mut(&checkpoint) {
            for &id in ids {
                snapshot.components.remove_entity(id);
                snapshot.parked.remove(&id);
            }
            keep(&mut snapshot.entities, &mut snapshot.indices, ids);
        }
    }

    /// Bring every parked entity back; returns them for parking again.
    pub fn unpark_all(&mut self) -> Result<Vec<u32>> {
        let parked: Vec<u32> = self.parked.keys().copied().collect();
        for &id in &parked {
            self.unpark(id)?;
        }
        Ok(parked)
    }

    pub fn drop_checkpoint(&mut self, id: u32) -> Result<()> {
        self.checkpoints
            .remove(&id)
            .map(|_| ())
            .ok_or_else(|| Error(format!("unknown checkpoint: {id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FIXED_DT;

    #[test]
    fn typed_columns_and_queries() {
        let mut world = World::default();
        let a = world.spawn("a".into(), [0.0; 2], [0.0; 2]).unwrap();
        let b = world.spawn("b".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.register_kind("health", ComponentKind::I64).unwrap();
        world.insert_component(a, "health", 100_i64).unwrap();
        world.set_custom(b, "health", json!(70)).unwrap();
        assert!(world.set_custom(b, "health", json!("bad")).is_err());
        assert_eq!(world.get_component(b, "health").unwrap(), json!(70));
        assert_eq!(world.query(&["health".into()], 1, 1).unwrap(), (2, vec![b]));
        world.despawn(a).unwrap();
        assert_eq!(
            world.components().column::<i64>("health").unwrap().get(b),
            Some(&70)
        );
        assert!(world.components().column::<f64>("health").is_err());
        assert!(world.insert_component(a, "health", 3_i64).is_err());
        assert!(world.remove_component(b, "health").unwrap());
        assert_eq!(world.query(&["health".into()], 0, 100).unwrap().0, 0);
    }

    fn decay(_: &[Entity], components: &mut Components, dt: f64) {
        for (_, value) in components.column_mut::<f64>("energy").unwrap().iter_mut() {
            *value -= dt;
        }
    }

    #[test]
    fn systems_and_rollback_restore_state() {
        let mut world = World::default();
        let a = world.spawn("a".into(), [0.0; 2], [60.0, 0.0]).unwrap();
        world.register_kind("energy", ComponentKind::F64).unwrap();
        world.insert_component(a, "energy", 10.0_f64).unwrap();
        world.register_system("decay", decay).unwrap();
        let checkpoint = world.checkpoint().unwrap();
        world.step(1).unwrap();
        let energy = world.get_component(a, "energy").unwrap().as_f64().unwrap();
        assert!((energy - (10.0 - FIXED_DT)).abs() < 1e-10);
        let b = world.spawn("b".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.despawn(a).unwrap();
        world.register_kind("extra", ComponentKind::Bool).unwrap();
        world.rollback(checkpoint).unwrap();
        assert_eq!(world.tick(), 0);
        assert_eq!(world.get(a).unwrap().position, [0.0; 2]);
        assert_eq!(world.get_component(a, "energy").unwrap(), json!(10.0));
        assert!(world.get(b).is_err());
        assert!(world.query(&["extra".into()], 0, 10).is_err());
        assert_eq!(world.system_names(), vec!["movement", "decay"]);
        let c = world.spawn("c".into(), [0.0; 2], [0.0; 2]).unwrap();
        assert!(c > b);
        world.drop_checkpoint(checkpoint).unwrap();
        assert!(world.rollback(checkpoint).is_err());
    }

    #[test]
    fn another_world_is_taken_in_and_forgotten_again() {
        let mut world = World::default();
        world.register_kind("health", ComponentKind::I64).unwrap();
        let a = world.spawn("a".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(a, "health", 1_i64).unwrap();
        let checkpoint = world.checkpoint().unwrap();
        let mut other = World::default();
        other.register_kind("health", ComponentKind::I64).unwrap();
        other.register_kind("speed", ComponentKind::F64).unwrap();
        let live = other.spawn("live".into(), [0.0; 2], [0.0; 2]).unwrap();
        let pooled = other.spawn("pooled".into(), [0.0; 2], [0.0; 2]).unwrap();
        other.insert_component(live, "health", 2_i64).unwrap();
        other.insert_component(pooled, "speed", 3.0_f64).unwrap();
        other.park(pooled).unwrap();
        let by = world.next_place();
        world.adopt(other, checkpoint, by).unwrap();
        let (live, pooled) = (live + by, pooled + by);
        assert_eq!(world.get_component(live, "health").unwrap(), json!(2));
        assert!(world.is_parked(pooled) && world.get(pooled).is_err());
        world.unpark(pooled).unwrap();
        assert_eq!(world.get_component(pooled, "speed").unwrap(), json!(3.0));
        // A rollback has them as they came; a pooled one can go back.
        world.set_custom(live, "health", json!(9)).unwrap();
        world.repark(checkpoint, pooled).unwrap();
        world.despawn(live).unwrap();
        world.rollback(checkpoint).unwrap();
        assert_eq!(world.get_component(live, "health").unwrap(), json!(2));
        assert!(world.is_parked(pooled));
        let next = world.spawn("b".into(), [0.0; 2], [0.0; 2]).unwrap();
        assert!(next > pooled);
        world.forget(checkpoint, &[live, pooled].into());
        assert!(world.get(live).is_err() && !world.is_parked(pooled));
        world.rollback(checkpoint).unwrap();
        assert!(world.get(live).is_err() && !world.is_parked(pooled));
        assert_eq!(world.get_component(a, "health").unwrap(), json!(1));
        let late = World::default();
        assert!(world.adopt(late, checkpoint, 0).is_err(), "taken ids");
    }

    #[test]
    fn invalid_registration_and_checkpoint_limits() {
        let mut world = World::default();
        assert!(world
            .register_kind("position", ComponentKind::Bool)
            .is_err());
        assert!(world
            .register_kind("bad name", ComponentKind::Bool)
            .is_err());
        world.register_kind("tag", ComponentKind::Bool).unwrap();
        assert!(world.register_kind("tag", ComponentKind::I64).is_err());
        for _ in 0..MAX_CHECKPOINTS {
            world.checkpoint().unwrap();
        }
        assert!(world.checkpoint().is_err());
    }
}
