//! Host-selected native gameplay, independent of the legacy demo objectives.
use axiom_core::{Error, Result};
use axiom_input::InputState;
use axiom_physics::contacts::ContactTracker;
use axiom_runtime::{Components, World};
use std::collections::BTreeMap;

pub type NativeHook = fn(&mut NativeTick<'_>) -> Result<()>;

/// A single game-specific role selected by the trusted Rust host. Store
/// mutable gameplay data in registered components, not in external globals.
#[derive(Clone, Copy)]
pub struct NativeLogic {
    pub id: &'static str,
    pub version: u32,
    pub before: Option<NativeHook>,
    pub after: Option<NativeHook>,
}

impl NativeLogic {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            || self.version == 0
            || (self.before.is_none() && self.after.is_none())
        {
            return Err(Error("invalid native game logic descriptor".into()));
        }
        Ok(())
    }
}

/// Access to the actual game's typed state and sampled input at a fixed
/// boundary. No second world, automatic JSON conversion or clock mutation.
pub struct NativeTick<'a> {
    world: &'a mut World,
    entities: &'a BTreeMap<u32, u32>,
    contacts: Option<&'a ContactTracker>,
    input: &'a InputState,
}

impl<'a> NativeTick<'a> {
    pub(crate) fn new(
        world: &'a mut World,
        entities: &'a BTreeMap<u32, u32>,
        contacts: Option<&'a ContactTracker>,
        input: &'a InputState,
    ) -> Self {
        Self {
            world,
            entities,
            contacts,
            input,
        }
    }

    pub fn world(&self) -> &World {
        self.world
    }

    pub fn components_mut(&mut self) -> &mut Components {
        self.world.components_mut()
    }

    pub fn input(&self) -> &InputState {
        self.input
    }

    pub fn entity_for_node(&self, node: u32) -> Option<u32> {
        self.entities.get(&node).copied()
    }

    /// Previous successful contact sample before simulation, current sample
    /// after simulation. None when contact tracking was not enabled.
    pub fn contacts(&self) -> Option<&ContactTracker> {
        self.contacts
    }
}
