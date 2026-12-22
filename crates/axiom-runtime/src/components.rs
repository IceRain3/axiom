//! Type-erased registry with dense, native typed component columns.
use crate::persistence::{ColumnState, MAX_STATE_VALUES};
use axiom_core::{Error, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{BTreeMap, HashMap};

pub const MAX_COMPONENT_TYPES: usize = 32;

pub trait Component: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {}

impl<T> Component for T where T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {}

#[derive(Clone)]
pub struct Column<T> {
    ids: Vec<u32>,
    values: Vec<T>,
    indices: HashMap<u32, usize>,
    validate: fn(&T) -> Result<()>,
}

impl<T> Column<T> {
    fn new(validate: fn(&T) -> Result<()>) -> Self {
        Self {
            ids: Vec::new(),
            values: Vec::new(),
            indices: HashMap::new(),
            validate,
        }
    }

    fn insert(&mut self, id: u32, value: T) -> Result<()> {
        (self.validate)(&value)?;
        if let Some(&index) = self.indices.get(&id) {
            self.values[index] = value;
        } else {
            self.indices.insert(id, self.values.len());
            self.ids.push(id);
            self.values.push(value);
        }
        Ok(())
    }

    fn remove(&mut self, id: u32) -> bool {
        let Some(index) = self.indices.remove(&id) else {
            return false;
        };
        self.ids.swap_remove(index);
        self.values.swap_remove(index);
        if let Some(&moved) = self.ids.get(index) {
            self.indices.insert(moved, index);
        }
        true
    }

    /// Resolve a live entity to its current dense index. The index is valid
    /// only until structural mutation of this column.
    pub fn dense_index(&self, id: u32) -> Option<usize> {
        self.indices.get(&id).copied()
    }

    pub fn get(&self, id: u32) -> Option<&T> {
        self.values.get(*self.indices.get(&id)?)
    }

    /// The caller is trusted native code and must preserve component invariants.
    pub fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        self.values.get_mut(*self.indices.get(&id)?)
    }

    /// Dense native values, in the same order as iter().
    /// Trusted systems must preserve the registered component invariants.
    pub fn values_mut(&mut self) -> &mut [T] {
        &mut self.values
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Visit the intersection in the smaller column's dense order (left on ties).
    /// Resolve entity IDs rather than assuming the two dense arrays align.
    pub fn for_each_join<U>(&self, other: &Column<U>, mut visit: impl FnMut(u32, &T, &U)) {
        if self.len() <= other.len() {
            for (id, left) in self.iter() {
                if let Some(right) = other.get(id) {
                    visit(id, left, right);
                }
            }
        } else {
            for (id, right) in other.iter() {
                if let Some(left) = self.get(id) {
                    visit(id, left, right);
                }
            }
        }
    }

    /// Read left, write right. Only matching IDs are visited, with one lookup
    /// per candidate. Trusted callers must preserve component invariants.
    pub fn for_each_join_mut<U>(
        &self,
        other: &mut Column<U>,
        mut visit: impl FnMut(u32, &T, &mut U),
    ) {
        if self.len() <= other.len() {
            for (id, left) in self.iter() {
                if let Some(right) = other.get_mut(id) {
                    visit(id, left, right);
                }
            }
        } else {
            for (id, right) in other.iter_mut() {
                if let Some(left) = self.get(id) {
                    visit(id, left, right);
                }
            }
        }
    }

    /// Write both distinct columns. No allocation, serialization or type
    /// erasure occurs during traversal. Values must retain their invariants.
    pub fn for_each_join_both_mut<U>(
        &mut self,
        other: &mut Column<U>,
        mut visit: impl FnMut(u32, &mut T, &mut U),
    ) {
        if self.len() <= other.len() {
            for (id, left) in self.iter_mut() {
                if let Some(right) = other.get_mut(id) {
                    visit(id, left, right);
                }
            }
        } else {
            for (id, right) in other.iter_mut() {
                if let Some(left) = self.get_mut(id) {
                    visit(id, left, right);
                }
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> {
        self.ids.iter().copied().zip(&self.values)
    }

    /// The caller is trusted native code and must preserve component invariants.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut T)> {
        self.ids.iter().copied().zip(&mut self.values)
    }
}

trait Storage: Send + Sync {
    fn clone_box(&self) -> Box<dyn Storage>;
    fn empty_box(&self) -> Box<dyn Storage>;
    fn export_values(&self, remaining: &mut usize) -> Result<Vec<(u32, Value)>>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn contains(&self, id: u32) -> bool;
    fn remove(&mut self, id: u32) -> bool;
    /// Move one entity's value out into a column of its own.
    fn take(&mut self, id: u32) -> Option<Box<dyn Storage>>;
    /// Move every value of a column of the same type in.
    fn absorb(&mut self, other: Box<dyn Storage>);
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    fn set_json(&mut self, id: u32, value: Value) -> Result<()>;
    fn get_json(&self, id: u32) -> Result<Value>;
}

impl<T: Component> Storage for Column<T> {
    fn clone_box(&self) -> Box<dyn Storage> {
        Box::new(self.clone())
    }

    fn empty_box(&self) -> Box<dyn Storage> {
        Box::new(Self::new(self.validate))
    }

    fn export_values(&self, remaining: &mut usize) -> Result<Vec<(u32, Value)>> {
        if self.len() > *remaining {
            return Err(Error("world state component value limit exceeded".into()));
        }
        *remaining -= self.len();
        self.iter()
            .map(|(id, value)| {
                (self.validate)(value)?;
                let encoded =
                    serde_json::to_value(value).map_err(|error| Error(error.to_string()))?;
                // Ensure the representation can be read by the registered
                // native type before a save is published.
                let decoded: T = serde_json::from_value(encoded.clone())
                    .map_err(|error| Error(error.to_string()))?;
                (self.validate)(&decoded)?;
                Ok((id, encoded))
            })
            .collect()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn contains(&self, id: u32) -> bool {
        self.indices.contains_key(&id)
    }

    fn remove(&mut self, id: u32) -> bool {
        Column::remove(self, id)
    }

    fn take(&mut self, id: u32) -> Option<Box<dyn Storage>> {
        let value = self.get(id)?.clone();
        Column::remove(self, id);
        let mut column = Self::new(self.validate);
        column.indices.insert(id, 0);
        column.ids.push(id);
        column.values.push(value);
        Some(Box::new(column))
    }

    fn absorb(&mut self, other: Box<dyn Storage>) {
        let Ok(other) = other.into_any().downcast::<Self>() else {
            return;
        };
        for (id, value) in other.ids.into_iter().zip(other.values) {
            // The value was validated when it was first inserted.
            Column::remove(self, id);
            self.indices.insert(id, self.values.len());
            self.ids.push(id);
            self.values.push(value);
        }
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn set_json(&mut self, id: u32, value: Value) -> Result<()> {
        let value = serde_json::from_value(value).map_err(|error| Error(error.to_string()))?;
        self.insert(id, value)
    }

    fn get_json(&self, id: u32) -> Result<Value> {
        let value = self
            .get(id)
            .ok_or_else(|| Error("entity does not have this component".into()))?;
        serde_json::to_value(value).map_err(|error| Error(error.to_string()))
    }
}

struct Entry {
    schema: Value,
    storage: Box<dyn Storage>,
}

impl Clone for Entry {
    fn clone(&self) -> Self {
        Self {
            schema: self.schema.clone(),
            storage: self.storage.clone_box(),
        }
    }
}

/// The components of an entity set aside by [`crate::World::park`].
#[derive(Default)]
pub(crate) struct ParkedComponents(Vec<(String, Box<dyn Storage>)>);

impl Clone for ParkedComponents {
    fn clone(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|(name, storage)| (name.clone(), storage.clone_box()))
                .collect(),
        )
    }
}

#[derive(Clone, Default)]
pub struct Components {
    entries: BTreeMap<String, Entry>,
}

/// Runtime-declarable types; native Rust plugins can register other types.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    Bool,
    I64,
    F64,
    String,
    Vec2,
}

pub(crate) fn builtin(name: &str) -> bool {
    matches!(name, "name" | "position" | "velocity")
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Components {
    pub(crate) fn park(&mut self, id: u32) -> ParkedComponents {
        ParkedComponents(
            self.entries
                .iter_mut()
                .filter_map(|(name, entry)| Some((name.clone(), entry.storage.take(id)?)))
                .collect(),
        )
    }

    pub(crate) fn unpark(&mut self, parked: ParkedComponents) {
        for (name, storage) in parked.0 {
            if let Some(entry) = self.entries.get_mut(&name) {
                entry.storage.absorb(storage);
            }
        }
    }

    pub fn register<T: Component>(
        &mut self,
        name: &str,
        schema: Value,
        validate: fn(&T) -> Result<()>,
    ) -> Result<()> {
        if !valid_name(name) || builtin(name) || self.entries.contains_key(name) {
            return Err(Error(format!("invalid or duplicate component: {name}")));
        }
        if self.entries.len() >= MAX_COMPONENT_TYPES {
            return Err(Error("component type limit reached".into()));
        }
        self.entries.insert(
            name.into(),
            Entry {
                schema,
                storage: Box::new(Column::<T>::new(validate)),
            },
        );
        Ok(())
    }

    pub fn register_kind(&mut self, name: &str, kind: ComponentKind) -> Result<()> {
        match kind {
            ComponentKind::Bool => {
                self.register(name, json!({"type": "boolean"}), |_: &bool| Ok(()))
            }
            ComponentKind::I64 => self.register(name, json!({"type": "integer"}), |_: &i64| Ok(())),
            ComponentKind::F64 => self.register(name, json!({"type": "number"}), |v: &f64| {
                if v.is_finite() {
                    Ok(())
                } else {
                    Err(Error("expected a finite number".into()))
                }
            }),
            ComponentKind::String => self.register(
                name,
                json!({"type": "string", "maxLength": 256}),
                |v: &String| {
                    if v.chars().count() <= 256 {
                        Ok(())
                    } else {
                        Err(Error("component string exceeds 256 characters".into()))
                    }
                },
            ),
            ComponentKind::Vec2 => self.register(
                name,
                json!({"type": "array", "minItems": 2, "maxItems": 2,
                    "items": {"type": "number", "minimum": -1e9, "maximum": 1e9}}),
                |v: &[f64; 2]| crate::validate_vector(*v),
            ),
        }
    }

    pub fn column<T: Component>(&self, name: &str) -> Result<&Column<T>> {
        self.entries
            .get(name)
            .and_then(|entry| entry.storage.as_any().downcast_ref())
            .ok_or_else(|| Error(format!("unknown component or type mismatch: {name}")))
    }

    pub fn column_mut<T: Component>(&mut self, name: &str) -> Result<&mut Column<T>> {
        self.entries
            .get_mut(name)
            .and_then(|entry| entry.storage.as_any_mut().downcast_mut())
            .ok_or_else(|| Error(format!("unknown component or type mismatch: {name}")))
    }

    /// Borrow two distinct registered columns in caller-specified order.
    /// The bounded registry is traversed once, before any entity iteration.
    /// No registry mutation or allocation occurs on success.
    pub fn columns_mut<A: Component, B: Component>(
        &mut self,
        left: &str,
        right: &str,
    ) -> Result<(&mut Column<A>, &mut Column<B>)> {
        if left == right {
            return Err(Error(
                "mutable component access requires distinct columns".into(),
            ));
        }
        let mut a = None;
        let mut b = None;
        for (name, entry) in &mut self.entries {
            if name == left {
                a = entry.storage.as_any_mut().downcast_mut::<Column<A>>();
            } else if name == right {
                b = entry.storage.as_any_mut().downcast_mut::<Column<B>>();
            }
            if a.is_some() && b.is_some() {
                break;
            }
        }
        let a = a.ok_or_else(|| Error(format!("unknown component or type mismatch: {left}")))?;
        let b = b.ok_or_else(|| Error(format!("unknown component or type mismatch: {right}")))?;
        Ok((a, b))
    }

    /// Borrow one read-only and one writable column without aliasing.
    pub fn columns_read_write<A: Component, B: Component>(
        &mut self,
        read: &str,
        write: &str,
    ) -> Result<(&Column<A>, &mut Column<B>)> {
        let (a, b) = self.columns_mut::<A, B>(read, write)?;
        Ok((a, b))
    }

    pub(crate) fn insert<T: Component>(&mut self, name: &str, id: u32, value: T) -> Result<()> {
        self.column_mut::<T>(name)?.insert(id, value)
    }

    pub(crate) fn registered(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub(crate) fn descriptors(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|(name, entry)| json!({"name": name, "schema": entry.schema}))
            .collect()
    }

    pub(crate) fn contains(&self, name: &str, id: u32) -> bool {
        self.entries
            .get(name)
            .is_some_and(|entry| entry.storage.contains(id))
    }

    pub(crate) fn get_json(&self, name: &str, id: u32) -> Result<Value> {
        self.entries
            .get(name)
            .ok_or_else(|| Error(format!("unknown component: {name}")))?
            .storage
            .get_json(id)
    }

    pub(crate) fn set_json(&mut self, name: &str, id: u32, value: Value) -> Result<()> {
        self.entries
            .get_mut(name)
            .ok_or_else(|| Error(format!("unknown component: {name}")))?
            .storage
            .set_json(id, value)
    }

    pub(crate) fn remove(&mut self, name: &str, id: u32) -> Result<bool> {
        Ok(self
            .entries
            .get_mut(name)
            .ok_or_else(|| Error(format!("unknown component: {name}")))?
            .storage
            .remove(id))
    }

    pub(crate) fn export_state(&self) -> Result<Vec<ColumnState>> {
        let mut remaining = MAX_STATE_VALUES;
        self.entries
            .iter()
            .map(|(name, entry)| {
                Ok(ColumnState {
                    name: name.clone(),
                    schema: entry.schema.clone(),
                    values: entry.storage.export_values(&mut remaining)?,
                })
            })
            .collect()
    }

    /// Build new columns using only trusted, already installed native
    /// registrations. Preserve each saved dense order, not just its ID set.
    pub(crate) fn import_state(
        &self,
        columns: Vec<ColumnState>,
        entities: &HashMap<u32, usize>,
    ) -> Result<Self> {
        if columns.len() != self.entries.len() {
            return Err(Error("world state component registry mismatch".into()));
        }
        let mut result = Self::default();
        let mut remaining = MAX_STATE_VALUES;
        for ((name, registered), saved) in self.entries.iter().zip(columns) {
            if *name != saved.name || registered.schema != saved.schema {
                return Err(Error("world state component schema mismatch".into()));
            }
            if saved.values.len() > remaining || saved.values.len() > entities.len() {
                return Err(Error("world state component value limit exceeded".into()));
            }
            remaining -= saved.values.len();
            let mut storage = registered.storage.empty_box();
            for (id, value) in saved.values {
                if !entities.contains_key(&id) || storage.contains(id) {
                    return Err(Error("invalid or duplicate saved component entity".into()));
                }
                storage.set_json(id, value)?;
            }
            result.entries.insert(
                name.clone(),
                Entry {
                    schema: registered.schema.clone(),
                    storage,
                },
            );
        }
        Ok(result)
    }

    pub(crate) fn remove_entity(&mut self, id: u32) {
        for entry in self.entries.values_mut() {
            entry.storage.remove(id);
        }
    }
}
