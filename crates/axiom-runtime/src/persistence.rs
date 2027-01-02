//! Explicit, bounded world data persistence using trusted native registrations.
//! No systems, executable code, or service objects are deserialized.
use crate::IdMap;
use crate::{validate_name, validate_vector, Entity, World, MAX_ENTITIES};
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::Path;

pub const MAX_STATE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_STATE_VALUES: usize = 1_000_000;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ColumnState {
    pub(crate) name: String,
    pub(crate) schema: Value,
    pub(crate) values: Vec<(u32, Value)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldState {
    version: u32,
    next_id: u32,
    tick: u64,
    entities: Vec<Entity>,
    systems: Vec<String>,
    columns: Vec<ColumnState>,
}

fn validate_entity(entity: &Entity, next_id: u32) -> Result<()> {
    if entity.id == 0 || entity.id > next_id {
        return Err(Error("invalid saved entity ID".into()));
    }
    validate_name(&entity.name)?;
    validate_vector(entity.position)?;
    validate_vector(entity.velocity)
}

impl World {
    /// Capture live data at an explicit host boundary. This is not a tick
    /// operation. Both entity and component dense orders are preserved.
    pub fn encode_state(&self) -> Result<Vec<u8>> {
        for entity in &self.entities {
            validate_entity(entity, self.next_id)?;
        }
        if !self.parked.is_empty() {
            return Err(Error("a world with parked entities cannot be saved".into()));
        }
        let state = WorldState {
            version: 1,
            next_id: self.next_id,
            tick: self.tick,
            entities: self.entities.clone(),
            systems: self.system_names().into_iter().map(str::to_owned).collect(),
            columns: self.components.export_state()?,
        };
        let mut output = BoundedBytes(Vec::new());
        serde_json::to_writer(&mut output, &state).map_err(|error| Error(error.to_string()))?;
        Ok(output.0)
    }

    /// Replace world data only after validating the entire candidate. The
    /// receiver must already have the same component schemas and system order.
    /// No native type registration or code execution is driven by the file.
    /// Successful replacement invalidates old entity handles and checkpoints.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<()> {
        *self = self.decode_candidate(bytes)?;
        Ok(())
    }

    /// Prepare a detached candidate using the same native registrations,
    /// retaining one explicitly selected reset checkpoint. The host can
    /// validate cross-service invariants before replacing its live world.
    pub fn restored_with_checkpoint(&self, bytes: &[u8], checkpoint: u32) -> Result<Self> {
        let baseline = self
            .checkpoints
            .get(&checkpoint)
            .ok_or_else(|| Error("unknown retained checkpoint".into()))?;
        let mut candidate = self.decode_candidate(bytes)?;
        candidate.checkpoints.insert(checkpoint, baseline.clone());
        Ok(candidate)
    }

    fn decode_candidate(&self, bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_STATE_BYTES {
            return Err(Error("world state exceeds byte limit".into()));
        }
        let state: WorldState =
            serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        if state.version != 1 || state.entities.len() > MAX_ENTITIES {
            return Err(Error(
                "unsupported world state version or entity limit".into(),
            ));
        }
        if !state
            .systems
            .iter()
            .map(String::as_str)
            .eq(self.system_names())
        {
            return Err(Error("world state native system order mismatch".into()));
        }
        let mut indices = IdMap::default();
        for (index, entity) in state.entities.iter().enumerate() {
            validate_entity(entity, state.next_id)?;
            if indices.insert(entity.id, index).is_some() {
                return Err(Error("duplicate saved entity ID".into()));
            }
        }
        let components = self.components.import_state(state.columns, &indices)?;
        Ok(Self {
            entities: state.entities,
            still: false,
            indices,
            census: crate::another(),
            components,
            parked: Default::default(),
            tick: state.tick,
            next_id: self.next_id.max(state.next_id),
            systems: self.systems.clone(),
            checkpoints: Default::default(),
            next_checkpoint: self.next_checkpoint,
        })
    }

    /// Save a new file without replacing an existing file.
    pub fn save_state_new(&self, path: &Path) -> Result<()> {
        let bytes = self.encode_state()?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| Error(error.to_string()))?;
        file.write_all(&bytes)
            .map_err(|error| Error(error.to_string()))
    }

    pub fn load_state(&mut self, path: &Path) -> Result<()> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_STATE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        self.restore_state(&bytes)
    }
}

/// Stop serialization at the output byte budget rather than building an
/// unbounded encoded byte vector. Native serde implementations are trusted.
struct BoundedBytes(Vec<u8>);

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_STATE_BYTES - self.0.len() {
            return Err(std::io::Error::other("world state exceeds byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Components, Entity};
    use serde_json::json;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Counter {
        value: i64,
    }

    fn validate(counter: &Counter) -> Result<()> {
        if counter.value < 0 {
            return Err(Error("negative counter".into()));
        }
        Ok(())
    }

    fn increment(_: &[Entity], components: &mut Components, _: f64) {
        for counter in components
            .column_mut::<Counter>("counter")
            .unwrap()
            .values_mut()
        {
            counter.value += 1;
        }
    }

    fn configured() -> World {
        let mut world = World::default();
        world
            .components_mut()
            .register("counter", json!({"type":"object"}), validate)
            .unwrap();
        world.register_system("increment", increment).unwrap();
        world
    }

    fn add(world: &mut World, name: &str) -> u32 {
        world.spawn(name.into(), [0.0; 2], [1.0, 0.0]).unwrap()
    }

    #[test]
    fn restores_native_data_order_high_water_and_code() {
        let mut source = configured();
        let a = add(&mut source, "a");
        let b = add(&mut source, "b");
        let c = add(&mut source, "c");
        let d = add(&mut source, "d");
        for id in [c, a, b] {
            source
                .insert_component(
                    id,
                    "counter",
                    Counter {
                        value: i64::from(id),
                    },
                )
                .unwrap();
        }
        source.despawn(b).unwrap();
        source.despawn(d).unwrap();
        source.step(2).unwrap();
        let bytes = source.encode_state().unwrap();
        let mut restored = configured();
        let checkpoint = restored.checkpoint().unwrap();
        restored.restore_state(&bytes).unwrap();
        assert_eq!(restored.encode_state().unwrap(), bytes);
        assert!(restored.rollback(checkpoint).is_err());
        assert_eq!(restored.tick(), 2);
        let ids: Vec<_> = restored
            .components()
            .column::<Counter>("counter")
            .unwrap()
            .iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, [c, a]);
        restored.step(1).unwrap();
        assert_eq!(
            restored
                .components()
                .column::<Counter>("counter")
                .unwrap()
                .get(a)
                .unwrap()
                .value,
            i64::from(a) + 3
        );
        assert!(add(&mut restored, "fresh") > d);
    }

    #[test]
    fn invalid_restore_is_atomic_and_schema_is_host_owned() {
        let mut world = configured();
        let id = add(&mut world, "a");
        world
            .insert_component(id, "counter", Counter { value: 7 })
            .unwrap();
        let checkpoint = world.checkpoint().unwrap();
        let bytes = world.encode_state().unwrap();
        let state: Value = serde_json::from_slice(&bytes).unwrap();
        for field in ["version", "systems", "schema", "id", "value", "duplicate"] {
            let mut bad = state.clone();
            match field {
                "version" => bad["version"] = json!(2),
                "systems" => bad["systems"] = json!(["movement"]),
                "schema" => bad["columns"][0]["schema"] = json!({"type":"number"}),
                "id" => bad["columns"][0]["values"][0][0] = json!(999),
                "value" => bad["columns"][0]["values"][0][1] = json!({"value":-1}),
                "duplicate" => {
                    let entry = bad["columns"][0]["values"][0].clone();
                    bad["columns"][0]["values"]
                        .as_array_mut()
                        .unwrap()
                        .push(entry);
                }
                _ => unreachable!(),
            }
            assert!(world
                .restore_state(&serde_json::to_vec(&bad).unwrap())
                .is_err());
            assert_eq!(world.encode_state().unwrap(), bytes);
        }
        assert!(World::default().restore_state(&bytes).is_err());
        world.rollback(checkpoint).unwrap();
        assert_eq!(world.encode_state().unwrap(), bytes);
    }

    #[test]
    fn receiving_world_id_watermark_is_not_rewound() {
        let source = configured();
        let mut receiver = configured();
        let old = add(&mut receiver, "old");
        receiver
            .restore_state(&source.encode_state().unwrap())
            .unwrap();
        assert!(receiver.get(old).is_err());
        assert!(add(&mut receiver, "new") > old);
    }
}
