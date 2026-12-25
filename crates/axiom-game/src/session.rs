//! Saved game-session data; native code and authored content remain host-owned.
use crate::{
    native::{RuntimeVisual, MAX_RUNTIME_OBJECTS, RUNTIME_VISUAL},
    Body3d, Event, Game, BODY_COMPONENT,
};
use axiom_core::{Error, Result};
use axiom_physics::contacts::ContactTracker;
use axiom_runtime::World;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;

pub const MAX_SESSION_BYTES: usize = 72 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    version: u32,
    definition: Value,
    world: Value,
    events: Vec<Event>,
    animation_time: Option<f32>,
}

struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_SESSION_BYTES - self.0.len() {
            return Err(std::io::Error::other("game session exceeds byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Game {
    fn validate_session_world(&self, candidate: &World, removed: &BTreeSet<u32>) -> Result<()> {
        let bodies = candidate.components().column::<Body3d>(BODY_COMPONENT)?;
        let allowed: BTreeSet<_> = self.stage.entities.values().copied().collect();
        if self.native_mode {
            let visuals = candidate
                .components()
                .column::<RuntimeVisual>(RUNTIME_VISUAL)?;
            if visuals.len() > MAX_RUNTIME_OBJECTS || bodies.len() > crate::MAX_BODIES {
                return Err(Error("saved runtime object/body capacity exceeded".into()));
            }
            for (id, visual) in visuals.iter() {
                if allowed.contains(&id) {
                    return Err(Error("runtime visual attached to authored node".into()));
                }
                visual.validate_assets(&self.spawn_assets)?;
            }
            if candidate
                .entities()
                .iter()
                .any(|entity| !allowed.contains(&entity.id) && visuals.get(entity.id).is_none())
            {
                return Err(Error("saved runtime entity is missing its visual".into()));
            }
        } else if candidate
            .entities()
            .iter()
            .any(|entity| !allowed.contains(&entity.id))
        {
            return Err(Error("unknown saved game entity".into()));
        }
        for object in &self.stage.objects {
            let exists = candidate.get(object.entity).is_ok();
            if if self.script.is_some() {
                exists == removed.contains(&object.node)
            } else {
                !exists && !object.pickup
            } {
                return Err(Error("saved game node removal mismatch".into()));
            }
            if bodies.get(object.entity).is_some()
                != (exists && self.body_entities.contains(&object.entity))
            {
                return Err(Error("saved game body membership mismatch".into()));
            }
        }
        if self.player != 0
            && !bodies
                .get(self.player)
                .is_some_and(|body| body.inverse_mass > 0.0)
        {
            return Err(Error("saved session has no dynamic player".into()));
        }
        Ok(())
    }

    /// Capture the current session at a host boundary, not from a fixed hook.
    pub fn encode_session(&self) -> Result<Vec<u8>> {
        if self.has_behaviors() {
            return Err(Error(
                "scripted runtime session snapshots are not yet supported".into(),
            ));
        }
        let removed = if let Some(mut script) = self.script.clone() {
            script.restore_events(self.events().to_vec(), self.stage.world.tick())?
        } else {
            BTreeSet::new()
        };
        self.validate_session_world(&self.stage.world, &removed)?;
        let session = Session {
            version: 1,
            definition: self.session_definition.value(),
            world: serde_json::from_slice(&self.stage.world.encode_state()?)
                .map_err(|error| Error(error.to_string()))?,
            events: self.events().to_vec(),
            animation_time: self
                .stage
                .animation
                .as_ref()
                .map(axiom_animation::RuntimePose::time),
        };
        let mut output = Bounded(Vec::new());
        serde_json::to_writer(&mut output, &session).map_err(|error| Error(error.to_string()))?;
        Ok(output.0)
    }

    /// Validate every candidate before publishing any live state. Preserve
    /// the original authored reset checkpoint and native registrations.
    pub fn restore_session(&mut self, bytes: &[u8]) -> Result<()> {
        if self.has_behaviors() {
            return Err(Error(
                "scripted runtime session snapshots are not yet supported".into(),
            ));
        }
        if bytes.len() > MAX_SESSION_BYTES {
            return Err(Error("game session exceeds byte limit".into()));
        }
        let session: Session =
            serde_json::from_slice(bytes).map_err(|error| Error(error.to_string()))?;
        if session.version != 1 || session.definition != self.session_definition.value() {
            return Err(Error("incompatible authored game session".into()));
        }
        let next_epoch = self
            .reset_epoch
            .checked_add(1)
            .ok_or_else(|| Error("game reset epoch exhausted".into()))?;
        let world_bytes =
            serde_json::to_vec(&session.world).map_err(|error| Error(error.to_string()))?;
        let candidate = self
            .stage
            .world
            .restored_with_checkpoint(&world_bytes, self.stage.checkpoint)?;
        let mut script = self.script.clone();
        let removed = if let Some(script) = &mut script {
            script.restore_events(session.events, candidate.tick())?
        } else {
            if !session.events.is_empty() {
                return Err(Error("unexpected saved rule events".into()));
            }
            BTreeSet::new()
        };
        self.validate_session_world(&candidate, &removed)?;
        let mut animation = self.stage.animation.clone();
        match (&mut animation, session.animation_time) {
            (Some(pose), Some(time)) => pose.seek(time)?,
            (None, None) => {}
            _ => return Err(Error("saved animation presence mismatch".into())),
        }
        let contacts = self
            .contacts
            .as_ref()
            .map(|tracker| -> Result<ContactTracker> {
                let mut next = ContactTracker::new(tracker.config())?;
                next.rebase(&candidate)?;
                Ok(next)
            })
            .transpose()?;
        self.stage.world = candidate;
        self.script = script;
        self.stage.animation = animation;
        self.stage.hold(None);
        self.contacts = contacts;
        self.reset_epoch = next_epoch;
        self.event_baseline = self.events().len();
        Ok(())
    }

    pub fn save_session_new(&self, path: &Path) -> Result<()> {
        let bytes = self.encode_session()?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| Error(error.to_string()))?;
        file.write_all(&bytes)
            .map_err(|error| Error(error.to_string()))
    }

    pub fn load_session(&mut self, path: &Path) -> Result<()> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|error| Error(error.to_string()))?
            .take(MAX_SESSION_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| Error(error.to_string()))?;
        self.restore_session(&bytes)
    }
}
