//! Type-erased registry with dense, native typed component columns.
use crate::persistence::{ColumnState, MAX_STATE_VALUES};
use crate::IdMap;
use axiom_core::{Error, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};

pub const MAX_COMPONENT_TYPES: usize = 32;

pub trait Component: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {}

impl<T> Component for T where T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static {}

pub struct Column<T> {
    ids: Vec<u32>,
    values: Vec<T>,
    indices: IdMap<usize>,
    validate: fn(&T) -> Result<()>,
    derived: Mutex<Derived>,
    memory: Option<Box<dyn Memory>>,
    /// The entities whose values may have changed, for a second reader.
    watched: Mutex<Watched>,
}

/// What a system remembers from step to step beside the values of a column.
/// Unlike derived data it cannot be made anew, so copies of the column (a
/// checkpoint) have it too. Saved worlds begin without.
trait Memory: Send + Sync {
    fn copy(&self) -> Box<dyn Memory>;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

impl<M: Clone + Send + Sync + 'static> Memory for M {
    fn copy(&self) -> Box<dyn Memory> {
        Box::new(self.clone())
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Which values of a column may have changed since its derived data was
/// last brought up to date.
#[derive(Debug, Default)]
pub struct Changes {
    /// Any of them.
    pub all: bool,
    /// Those at these dense indices; indices past the end are gone.
    pub places: Vec<usize>,
}

/// More changes than this are not told apart.
const MAX_CHANGES: usize = 4096;

impl Changes {
    fn note(&mut self, index: usize) {
        if self.all || self.places.last() == Some(&index) {
            return;
        }
        if self.places.len() == MAX_CHANGES {
            self.note_all();
        } else {
            self.places.push(index);
        }
    }

    fn note_all(&mut self) {
        self.all = true;
        self.places.clear();
    }
}

/// Entities since somebody asked; while nobody does it says all.
struct Watched {
    all: bool,
    ids: Vec<u32>,
}

impl Default for Watched {
    fn default() -> Self {
        Self {
            all: true,
            ids: Vec::new(),
        }
    }
}

impl Watched {
    fn note_all(&mut self) {
        self.all = true;
        self.ids.clear();
    }

    fn note(&mut self, id: u32, most: usize) {
        if self.all || self.ids.last() == Some(&id) {
            return;
        }
        if self.ids.len() >= most {
            self.note_all();
        } else {
            self.ids.push(id);
        }
    }
}

/// What a system keeps about a column (an index of it), and what it has to
/// look at again. A copy of the column begins without.
#[derive(Default)]
struct Derived {
    data: Option<Box<dyn Any + Send>>,
    changes: Changes,
}

impl Derived {
    fn take<D: Default + 'static>(&mut self) -> (Box<D>, Changes) {
        let mut changes = std::mem::take(&mut self.changes);
        let data = self.data.take().and_then(|data| data.downcast().ok());
        // Kept data that got lost, or belongs to someone else, is made anew.
        if data.is_none() {
            changes.note_all();
        }
        (data.unwrap_or_default(), changes)
    }
}

impl<T: Clone> Clone for Column<T> {
    fn clone(&self) -> Self {
        Self {
            ids: self.ids.clone(),
            values: self.values.clone(),
            indices: self.indices.clone(),
            validate: self.validate,
            derived: Mutex::default(),
            watched: Mutex::default(),
            memory: self.memory.as_deref().map(Memory::copy),
        }
    }
}

impl<T> Column<T> {
    fn new(validate: fn(&T) -> Result<()>) -> Self {
        Self {
            ids: Vec::new(),
            values: Vec::new(),
            indices: IdMap::default(),
            validate,
            derived: Mutex::default(),
            watched: Mutex::default(),
            memory: None,
        }
    }

    fn changes(&mut self) -> &mut Changes {
        let derived = self.derived.get_mut();
        &mut derived.unwrap_or_else(PoisonError::into_inner).changes
    }

    fn watched(&mut self) -> &mut Watched {
        let watched = self.watched.get_mut();
        watched.unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&mut self, index: usize, id: u32) {
        self.changes().note(index);
        let most = self.values.len() + 64;
        self.watched().note(id, most);
    }

    fn note_all(&mut self) {
        self.changes().note_all();
        self.watched().note_all();
    }

    /// The entities whose values were added, removed or may have been changed
    /// since this was asked last, some of them more than once; false: any.
    /// There is one such reader, besides the one of [`Self::derived`].
    pub fn take_watched(&self) -> (bool, Vec<u32>) {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        let all = std::mem::replace(&mut watched.all, false);
        (!all, std::mem::take(&mut watched.ids))
    }

    /// Data one system derives from this column, kept with it. `update`
    /// gets it with what changed since the last time, and must bring it up
    /// to date; it is made anew when there is none.
    pub fn derived<D: Default + Send + 'static, R>(
        &self,
        update: impl FnOnce(&mut D, &Changes, &Self) -> R,
    ) -> R {
        let mut derived = self.derived.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut data, changes) = derived.take::<D>();
        let result = update(&mut data, &changes, self);
        derived.data = Some(data);
        result
    }

    /// Like [`Self::derived`], for a system that changes the values too and
    /// keeps the data in step with that itself.
    pub fn derived_mut<D: Default + Send + 'static, R>(
        &mut self,
        update: impl FnOnce(&mut D, &Changes, &mut [T]) -> R,
    ) -> R {
        self.watched().note_all();
        let derived = self.derived.get_mut();
        let derived = derived.unwrap_or_else(PoisonError::into_inner);
        let (mut data, changes) = derived.take::<D>();
        let result = update(&mut data, &changes, &mut self.values);
        derived.data = Some(data);
        result
    }

    /// Like [`Self::derived_mut`], with a memory that copies of the column
    /// keep, and the entities of the values.
    pub fn step_mut<D: Default + Send + 'static, M, R>(
        &mut self,
        update: impl FnOnce(&mut D, &mut M, &Changes, &[u32], &mut [T]) -> R,
    ) -> R
    where
        M: Default + Clone + Send + Sync + 'static,
    {
        self.watched().note_all();
        let all =
            |data: &mut D, memory: &mut M, changes: &Changes, ids: &[u32], values: &mut [T]| {
                (update(data, memory, changes, ids, values), Vec::new())
            };
        self.step_some(all)
    }

    /// [`Self::step_mut`] of a system that tells, by dense index, which values
    /// it changed.
    pub fn step_some<D: Default + Send + 'static, M, R>(
        &mut self,
        update: impl FnOnce(&mut D, &mut M, &Changes, &[u32], &mut [T]) -> (R, Vec<usize>),
    ) -> R
    where
        M: Default + Clone + Send + Sync + 'static,
    {
        let memory = self.memory.take().map(Memory::into_any);
        let memory = memory.and_then(|memory| memory.downcast::<M>().ok());
        let mut memory = memory.unwrap_or_default();
        let derived = self.derived.get_mut();
        let derived = derived.unwrap_or_else(PoisonError::into_inner);
        let (mut data, changes) = derived.take::<D>();
        let (result, places) = update(
            &mut data,
            &mut memory,
            &changes,
            &self.ids,
            &mut self.values,
        );
        derived.data = Some(data);
        self.memory = Some(memory);
        let most = self.values.len() + 64;
        for at in places {
            let id = self.ids[at];
            self.watched().note(id, most);
        }
        result
    }

    fn insert(&mut self, id: u32, value: T) -> Result<()> {
        (self.validate)(&value)?;
        if let Some(&index) = self.indices.get(&id) {
            self.values[index] = value;
            self.note(index, id);
        } else {
            self.push(id, value);
        }
        Ok(())
    }

    fn push(&mut self, id: u32, value: T) {
        let index = self.values.len();
        self.indices.insert(id, index);
        self.ids.push(id);
        self.values.push(value);
        self.note(index, id);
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
        self.note(index, id);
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
        let index = *self.indices.get(&id)?;
        self.note(index, id);
        self.values.get_mut(index)
    }

    /// Entities, in the dense order of [`Self::values`].
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }

    /// Dense native values, in the same order as iter().
    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// Dense native values, in the same order as iter().
    /// Trusted systems must preserve the registered component invariants.
    pub fn values_mut(&mut self) -> &mut [T] {
        self.note_all();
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
        self.note_all();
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
    /// The same values under other entity ids.
    fn renamed(self: Box<Self>, id: &dyn Fn(u32) -> u32) -> Box<dyn Storage>;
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
        column.push(id, value);
        Some(Box::new(column))
    }

    fn absorb(&mut self, other: Box<dyn Storage>) {
        let Ok(other) = other.into_any().downcast::<Self>() else {
            return;
        };
        for (id, value) in other.ids.into_iter().zip(other.values) {
            // The value was validated when it was first inserted.
            Column::remove(self, id);
            self.push(id, value);
        }
    }

    fn renamed(mut self: Box<Self>, id: &dyn Fn(u32) -> u32) -> Box<dyn Storage> {
        for known in &mut self.ids {
            *known = id(*known);
        }
        let places = self.ids.iter().enumerate();
        self.indices = places.map(|(at, id)| (*id, at)).collect();
        self.changes().note_all();
        self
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
    schema: Arc<Value>,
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

impl ParkedComponents {
    pub(crate) fn renamed(self, id: &dyn Fn(u32) -> u32) -> Self {
        let columns = self.0.into_iter();
        Self(
            columns
                .map(|(name, storage)| (name, storage.renamed(id)))
                .collect(),
        )
    }
}

impl Components {
    /// Take in the types another world has and this one does not.
    pub(crate) fn learn(&mut self, other: &Self) -> Result<()> {
        for (name, entry) in &other.entries {
            if self.entries.contains_key(name) {
                continue;
            }
            if self.entries.len() >= MAX_COMPONENT_TYPES {
                return Err(Error("component type limit reached".into()));
            }
            let entry = Entry {
                schema: entry.schema.clone(),
                storage: entry.storage.empty_box(),
            };
            self.entries.insert(name.clone(), entry);
        }
        Ok(())
    }

    /// Move the values of another world in under other entity ids.
    pub(crate) fn absorb(&mut self, other: Self, id: &dyn Fn(u32) -> u32) {
        for (name, entry) in other.entries {
            if let Some(own) = self.entries.get_mut(&name) {
                own.storage.absorb(entry.storage.renamed(id));
            }
        }
    }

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
        schema: impl Into<Arc<Value>>,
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
                schema: schema.into(),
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

    /// The column of a component when the world has it.
    pub fn find<T: Component>(&self, name: &str) -> Option<&Column<T>> {
        let entry = self.entries.get(name)?;
        entry.storage.as_any().downcast_ref()
    }

    pub fn column<T: Component>(&self, name: &str) -> Result<&Column<T>> {
        self.find(name)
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
            .map(|(name, entry)| json!({"name": name, "schema": *entry.schema}))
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
                    schema: (*entry.schema).clone(),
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
        entities: &IdMap<usize>,
    ) -> Result<Self> {
        if columns.len() != self.entries.len() {
            return Err(Error("world state component registry mismatch".into()));
        }
        let mut result = Self::default();
        let mut remaining = MAX_STATE_VALUES;
        for ((name, registered), saved) in self.entries.iter().zip(columns) {
            if *name != saved.name || *registered.schema != saved.schema {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_of_a_column_remember_what_its_system_did() {
        let mut column = Column::<i64>::new(|_| Ok(()));
        column.insert(7, 1).unwrap();
        let step = |column: &mut Column<i64>| {
            column.step_mut(|_: &mut u8, steps: &mut u32, _, ids, values| {
                assert_eq!((ids, values.len()), (&[7][..], 1));
                *steps += 1;
                *steps
            })
        };
        assert_eq!((step(&mut column), step(&mut column)), (1, 2));
        let mut copy = column.clone();
        assert_eq!((step(&mut column), step(&mut copy)), (3, 3));
        // Another system's memory begins anew.
        column.step_mut(|_: &mut u8, other: &mut Vec<u8>, _, _, _| assert!(other.is_empty()));
    }

    #[test]
    fn a_second_reader_hears_who_was_changed() {
        let mut column = Column::<i64>::new(|_| Ok(()));
        for id in 1..=5 {
            column.insert(id, 0).unwrap();
        }
        assert!(!column.take_watched().0, "nobody asked before");
        assert_eq!(column.take_watched(), (true, vec![]));
        *column.get_mut(2).unwrap() = 1;
        column.remove(1);
        column.insert(9, 3).unwrap();
        assert_eq!(column.take_watched(), (true, vec![2, 1, 9]));
        column.step_some(|_: &mut (), _: &mut (), _, ids, values| {
            values[0] += 1;
            assert_eq!(ids[0], 5);
            ((), vec![0])
        });
        assert_eq!(column.take_watched(), (true, vec![5]));
        column.step_mut(|_: &mut (), _: &mut (), _, _, _| ());
        assert!(!column.take_watched().0);
        column.values_mut()[0] = 4;
        assert!(!column.take_watched().0);
        assert!(!column.clone().take_watched().0, "a copy knows nothing");
    }

    #[test]
    fn derived_data_learns_of_every_change() {
        let mut column = Column::<i64>::new(|_| Ok(()));
        for id in 1..=5 {
            column.insert(id, i64::from(id)).unwrap();
        }
        // A copy that follows the values by what it is told alone.
        let follow = |column: &Column<i64>| {
            column.derived(|copy: &mut Vec<i64>, changes, column| {
                copy.resize(column.len(), 0);
                if changes.all {
                    copy.copy_from_slice(column.values());
                }
                for &at in &changes.places {
                    if let Some(value) = column.values().get(at) {
                        copy[at] = *value;
                    }
                }
                assert_eq!(copy, column.values());
                (changes.all, changes.places.len())
            })
        };
        assert!(follow(&column).0);
        assert_eq!(follow(&column), (false, 0));
        *column.get_mut(2).unwrap() = 20;
        assert_eq!(follow(&column), (false, 1));
        Column::remove(&mut column, 1);
        column.insert(9, 9).unwrap();
        column.insert(3, 30).unwrap();
        follow(&column);
        Column::remove(&mut column, 9);
        follow(&column);
        column.values_mut()[0] = 7;
        assert!(follow(&column).0);
        assert!(follow(&column.clone()).0, "a copy begins anew");
        column.derived_mut(|copy: &mut Vec<i64>, _, values| {
            values[1] = 5;
            copy.copy_from_slice(values);
        });
        assert_eq!(follow(&column), (false, 0));
        for _ in 0..MAX_CHANGES {
            column.get_mut(2);
            column.get_mut(3);
        }
        assert!(follow(&column).0);
    }
}
