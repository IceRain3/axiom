//! Host-selected native gameplay, independent of the legacy demo objectives.
use axiom_core::{Error, Result};
use axiom_input::InputState;
use axiom_physics::{contacts::ContactTracker, Body3d, BODY_COMPONENT};
use axiom_runtime::{Component, Components, World};
use axiom_scene::Transform;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component as PathComponent, Path};

pub const RUNTIME_VISUAL: &str = "runtime_visual";
pub const MAX_RUNTIME_OBJECTS: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeVisual {
    pub asset: Option<String>,
    pub transform: Transform,
    pub tint: [f32; 4],
}

impl RuntimeVisual {
    pub fn validate(&self) -> Result<()> {
        self.transform.matrix()?;
        if let Some(asset) = &self.asset {
            validate_asset_path(asset)?;
        }
        if self.tint.iter().any(|value| !(0.0..=1.0).contains(value)) {
            return Err(Error("invalid runtime visual tint".into()));
        }
        Ok(())
    }

    pub(crate) fn validate_assets(&self, assets: &BTreeSet<String>) -> Result<()> {
        self.validate()?;
        if self
            .asset
            .as_ref()
            .is_some_and(|asset| !assets.contains(asset))
        {
            return Err(Error(
                "runtime visual asset was not declared by host".into(),
            ));
        }
        Ok(())
    }
}

pub struct SpawnSpec {
    pub name: String,
    pub visual: RuntimeVisual,
    /// Optional authoritative physics pose. The visual transform supplies
    /// scale and the orientation of bodies without angular state.
    pub body: Option<Body3d>,
}

fn validate_asset_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, PathComponent::Normal(_)))
    {
        return Err(Error("invalid runtime asset path".into()));
    }
    Ok(())
}

pub(crate) fn allow_asset(assets: &mut BTreeSet<String>, path: &str) -> Result<()> {
    validate_asset_path(path)?;
    assets.insert(path.into());
    Ok(())
}

pub(crate) fn register_visuals(world: &mut World) -> Result<()> {
    use std::sync::{Arc, LazyLock};
    static SCHEMA: LazyLock<Arc<serde_json::Value>> = LazyLock::new(|| {
        Arc::new(
            serde_json::json!({"type":"object","additionalProperties":false,"required":["asset","transform","tint"],"properties":{
                "asset":{"type":["string","null"]},"transform":{"type":"object"},
                "tint":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number","minimum":0,"maximum":1}}
            }}),
        )
    });
    world
        .components_mut()
        .register(RUNTIME_VISUAL, SCHEMA.clone(), RuntimeVisual::validate)
}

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
    spawn_assets: &'a BTreeSet<String>,
    input: &'a InputState,
}

impl<'a> NativeTick<'a> {
    pub(crate) fn new(
        world: &'a mut World,
        entities: &'a BTreeMap<u32, u32>,
        contacts: Option<&'a ContactTracker>,
        spawn_assets: &'a BTreeSet<String>,
        input: &'a InputState,
    ) -> Self {
        Self {
            world,
            entities,
            contacts,
            spawn_assets,
            input,
        }
    }

    pub fn world(&self) -> &World {
        self.world
    }

    pub fn components_mut(&mut self) -> &mut Components {
        self.world.components_mut()
    }

    /// Spawn one independent visual entity in the actual game world.
    /// No asset I/O, scene editing or handle reuse occurs in this operation.
    pub fn spawn(&mut self, spec: SpawnSpec) -> Result<u32> {
        spec.visual.validate_assets(self.spawn_assets)?;
        if self
            .world
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?
            .len()
            >= MAX_RUNTIME_OBJECTS
        {
            return Err(Error(format!(
                "a native game has at most {MAX_RUNTIME_OBJECTS} objects of its own at once; despawn some first"
            )));
        }
        if let Some(body) = &spec.body {
            body.validate()?;
            if self
                .world
                .components()
                .column::<Body3d>(BODY_COMPONENT)?
                .len()
                >= crate::MAX_BODIES
            {
                return Err(Error("game body capacity exceeded".into()));
            }
        }
        let entity = self.world.spawn(spec.name, [0.0; 2], [0.0; 2])?;
        let result = (|| {
            self.world
                .insert_component(entity, RUNTIME_VISUAL, spec.visual)?;
            if let Some(body) = spec.body {
                self.world.insert_component(entity, BODY_COMPONENT, body)?;
            }
            Ok(entity)
        })();
        if result.is_err() {
            self.world.despawn(entity)?;
        }
        result
    }

    /// Remove only a runtime-spawned entity. Authored topology is immutable.
    pub fn despawn(&mut self, entity: u32) -> Result<()> {
        if self
            .world
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?
            .get(entity)
            .is_none()
        {
            return Err(Error("not a live runtime object".into()));
        }
        self.world.despawn(entity)
    }

    /// Attach trusted typed gameplay data to a live entity.
    pub fn insert_component<T: Component>(
        &mut self,
        entity: u32,
        name: &str,
        value: T,
    ) -> Result<()> {
        if matches!(name, RUNTIME_VISUAL | BODY_COMPONENT) {
            return Err(Error("use native visual/body APIs".into()));
        }
        self.world.insert_component(entity, name, value)
    }

    pub fn set_visual(&mut self, entity: u32, visual: RuntimeVisual) -> Result<()> {
        visual.validate_assets(self.spawn_assets)?;
        if self
            .world
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?
            .get(entity)
            .is_none()
        {
            return Err(Error("not a live runtime object".into()));
        }
        self.world.insert_component(entity, RUNTIME_VISUAL, visual)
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
