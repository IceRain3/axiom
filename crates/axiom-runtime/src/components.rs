//! Type-erased registry with dense, native typed component columns.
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
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn contains(&self, id: u32) -> bool;
    fn remove(&mut self, id: u32) -> bool;
    fn set_json(&mut self, id: u32, value: Value) -> Result<()>;
    fn get_json(&self, id: u32) -> Result<Value>;
}

impl<T: Component> Storage for Column<T> {
    fn clone_box(&self) -> Box<dyn Storage> {
        Box::new(self.clone())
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

    pub(crate) fn remove_entity(&mut self, id: u32) {
        for entry in self.entries.values_mut() {
            entry.storage.remove(id);
        }
    }
}
