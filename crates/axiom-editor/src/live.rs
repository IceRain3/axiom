//! Validated live visual transactions. The desktop host supplies current
//! authoritative values at a control boundary, never from a second simulation.
use axiom_assets::MaterialSettings;
use axiom_core::{Engine, Error, Plugin, PluginContext, Result, Services};
use axiom_render::{
    environment::EnvironmentSettings, lighting::LightRig, postprocess::PostSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visual {
    pub materials: BTreeMap<String, MaterialSettings>,
    pub lighting: LightRig,
    pub post: PostSettings,
    pub environment: EnvironmentSettings,
    pub shadows: bool,
    pub local_enabled: bool,
    pub normal_mapping: bool,
}

impl Visual {
    pub fn validate(&self, assets: &BTreeMap<String, bool>) -> Result<()> {
        self.lighting.validate()?;
        self.post.validate()?;
        self.environment.validate()?;
        if self.materials.len() != assets.len() || self.materials.len() > axiom_assets::MAX_ASSETS {
            return Err(Error("visual state does not match loaded assets".into()));
        }
        for (path, material) in &self.materials {
            let normal = assets
                .get(path)
                .ok_or_else(|| Error(format!("unknown loaded asset: {path}")))?;
            material.validate(*normal)?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VisualPatch {
    pub materials: BTreeMap<String, MaterialSettings>,
    pub lighting: Option<LightRig>,
    pub post: Option<PostSettings>,
    pub environment: Option<EnvironmentSettings>,
    pub shadows: Option<bool>,
    pub local_enabled: Option<bool>,
    pub normal_mapping: Option<bool>,
}

#[derive(Default)]
pub struct LiveState {
    visual: Visual,
    assets: BTreeMap<String, bool>,
    editable: bool,
    undo: Option<(Visual, Visual)>,
}

impl LiveState {
    /// Refresh from the actual host, preserving the last external transaction.
    pub fn sync(&mut self, visual: Visual, assets: BTreeMap<String, bool>, editable: bool) {
        self.visual = visual;
        self.assets = assets;
        self.editable = editable;
    }

    pub fn visual(&self) -> &Visual {
        &self.visual
    }

    fn require_editable(&self) -> Result<()> {
        if !self.editable {
            return Err(Error(
                "visual edits unavailable in Play, animation preview or gizmo drag".into(),
            ));
        }
        Ok(())
    }

    fn patch(&mut self, patch: VisualPatch) -> Result<()> {
        self.require_editable()?;
        let mut next = self.visual.clone();
        next.materials.extend(patch.materials);
        if let Some(value) = patch.lighting {
            next.lighting = value;
        }
        if let Some(value) = patch.post {
            next.post = value;
        }
        if let Some(value) = patch.environment {
            next.environment = value;
        }
        if let Some(value) = patch.shadows {
            next.shadows = value;
        }
        if let Some(value) = patch.local_enabled {
            next.local_enabled = value;
        }
        if let Some(value) = patch.normal_mapping {
            next.normal_mapping = value;
        }
        next.validate(&self.assets)?;
        if next != self.visual {
            self.undo = Some((self.visual.clone(), next.clone()));
            self.visual = next;
        }
        Ok(())
    }

    fn can_undo(&self) -> bool {
        self.editable
            && self
                .undo
                .as_ref()
                .is_some_and(|(_, after)| after == &self.visual)
    }

    fn undo(&mut self) -> Result<()> {
        self.require_editable()?;
        if !self.can_undo() {
            return Err(Error(
                "no undoable external edit, or visual state changed since edit".into(),
            ));
        }
        let (before, _) = self.undo.as_ref().expect("checked undo");
        before.validate(&self.assets)?;
        self.visual = before.clone();
        self.undo = None;
        Ok(())
    }

    fn observation(&self) -> Value {
        json!({"visual":self.visual,"assets":self.assets,"editable":self.editable,"can_undo":self.can_undo()})
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}
fn number(min: f32, max: f32) -> Value {
    json!({"type":"number","minimum":min,"maximum":max})
}
fn vector(n: usize, min: f32, max: f32) -> Value {
    json!({"type":"array","minItems":n,"maxItems":n,"items":number(min,max)})
}
fn nullable(value: Value) -> Value {
    json!({"anyOf":[value,{"type":"null"}]})
}
fn visual_schema(patch: bool) -> Value {
    let material = object(
        json!({
            "tint":vector(4,0.0,1.0),
            "pbr":nullable(object(json!({"metallic":number(0.0,1.0),"roughness":number(0.045,1.0),"emissive":vector(3,0.0,16.0)}),&["metallic","roughness","emissive"])),
            "normal_strength":number(0.0,2.0),"normal_flip_y":{"type":"boolean"}
        }),
        &["tint", "pbr", "normal_strength", "normal_flip_y"],
    );
    let directional = object(
        json!({"direction":vector(3,-1e6,1e6),"color":vector(3,0.0,1.0),"intensity":number(0.0,32.0)}),
        &["direction", "color", "intensity"],
    );
    let cone = object(
        json!({"direction":vector(3,-1e6,1e6),"inner_degrees":number(1.0,85.0),"outer_degrees":number(2.0,89.0)}),
        &["direction", "inner_degrees", "outer_degrees"],
    );
    let local = object(
        json!({"position":vector(3,-1e5,1e5),"color":vector(3,0.0,1.0),"intensity":number(0.0,128.0),"range":number(0.1,1000.0),"cone":nullable(cone)}),
        &["position", "color", "intensity", "range"],
    );
    let properties = json!({
        "materials":{"type":"object","maxProperties":16,"additionalProperties":material},
        "lighting":object(json!({"directional":directional,"local":{"type":"array","maxItems":8,"items":local}}),&["directional","local"]),
        "post":object(json!({"enabled":{"type":"boolean"},"bloom":{"type":"boolean"},"exposure_ev":number(-4.0,4.0),"threshold":number(0.1,16.0),"strength":number(0.0,2.0)}),&["enabled","bloom","exposure_ev","threshold","strength"]),
        "environment":object(json!({"enabled":{"type":"boolean"},"intensity":number(0.0,4.0),"rotation_degrees":number(-360.0,360.0)}),&["enabled","intensity","rotation_degrees"]),
        "shadows":{"type":"boolean"},"local_enabled":{"type":"boolean"},"normal_mapping":{"type":"boolean"}
    });
    let keys = [
        "materials",
        "lighting",
        "post",
        "environment",
        "shadows",
        "local_enabled",
        "normal_mapping",
    ];
    object(properties, if patch { &[] } else { &keys })
}

fn empty(input: &Value) -> Result<()> {
    if !input.as_object().is_some_and(|value| value.is_empty()) {
        return Err(Error("expected empty object".into()));
    }
    Ok(())
}

fn state(services: &mut Services) -> Result<&mut LiveState> {
    services
        .get_mut::<LiveState>()
        .ok_or_else(|| Error("missing live state".into()))
}

pub struct LivePlugin;

impl Plugin for LivePlugin {
    fn name(&self) -> &'static str {
        "live"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(LiveState::default())?;
        crate::live_scene::register(context)?;
        crate::live_game::register(context)?;
        let output = object(
            json!({"visual":visual_schema(false),"assets":{"type":"object","additionalProperties":{"type":"boolean"}},"editable":{"type":"boolean"},"can_undo":{"type":"boolean"}}),
            &["visual", "assets", "editable", "can_undo"],
        );
        context.read_command("visual", "Inspect current editor visual values, loaded asset paths/normal texture availability and edit status.", object(json!({}),&[]), output.clone(), |services,input| {
            empty(&input)?;
            Ok(services.get::<LiveState>().ok_or_else(|| Error("missing live state".into()))?.observation())
        })?;
        context.command("patch_visual", "Atomically replace supplied visual sections. Materials merge by loaded asset path; supplied material, lighting, post and environment records are complete values.", visual_schema(true), output.clone(), |services,input| {
            let patch: VisualPatch = serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
            let state = state(services)?;
            state.patch(patch)?;
            Ok(state.observation())
        })?;
        context.command("undo_visual", "Undo the last external visual edit only if current visual state still matches its result.", object(json!({}),&[]),output, |services,input| {
            empty(&input)?;
            let state = state(services)?;
            state.undo()?;
            Ok(state.observation())
        })
    }
}

pub fn engine() -> Result<Engine> {
    let mut engine = Engine::new();
    engine.add(LivePlugin)?;
    Ok(engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Engine {
        let mut engine = engine().unwrap();
        engine.services_mut().get_mut::<LiveState>().unwrap().sync(
            Visual {
                materials: BTreeMap::from([("demo.json".into(), MaterialSettings::default())]),
                ..Default::default()
            },
            BTreeMap::from([("demo.json".into(), false)]),
            true,
        );
        engine
    }

    #[test]
    fn visual_patch_is_atomic_and_undo_restores_exact_state() {
        let mut engine = fixture();
        let initial = engine.observe("live.visual", json!({})).unwrap()["visual"].clone();
        let reply = engine.invoke("live.patch_visual",json!({"shadows":true,"environment":{"enabled":true,"intensity":2.0,"rotation_degrees":90.0}})).unwrap();
        assert_eq!(reply["visual"]["shadows"], true);
        assert_eq!(reply["visual"]["environment"]["intensity"], 2.0);
        assert_eq!(reply["can_undo"], true);
        assert!(engine.invoke("live.patch_visual",json!({"shadows":false,"environment":{"enabled":true,"intensity":99.0,"rotation_degrees":0.0}})).is_err());
        assert_eq!(engine.observe("live.visual", json!({})).unwrap(), reply);
        assert_eq!(
            engine.invoke("live.undo_visual", json!({})).unwrap()["visual"],
            initial
        );
        assert!(engine.invoke("live.undo_visual", json!({})).is_err());
    }

    #[test]
    fn materials_validate_loaded_resources_and_preview_permission() {
        let mut engine = fixture();
        let material = MaterialSettings {
            tint: [0.1, 0.4, 1.0, 1.0],
            ..Default::default()
        };
        assert!(engine
            .invoke(
                "live.patch_visual",
                json!({"materials":{"unknown.json":material}})
            )
            .is_err());
        let reply = engine
            .invoke(
                "live.patch_visual",
                json!({"materials":{"demo.json":material}}),
            )
            .unwrap();
        assert_eq!(reply["visual"]["materials"]["demo.json"], json!(material));
        let state = engine.services_mut().get_mut::<LiveState>().unwrap();
        state.editable = false;
        assert!(engine
            .invoke("live.patch_visual", json!({"shadows":true}))
            .is_err());
        assert!(engine.invoke("live.undo_visual", json!({})).is_err());
        assert!(engine.observe("live.visual", json!({})).is_ok());
    }

    #[test]
    fn human_changes_prevent_stale_undo_and_observe_cannot_write() {
        let mut engine = fixture();
        assert!(engine
            .observe("live.patch_visual", json!({"shadows":true}))
            .is_err());
        engine
            .invoke("live.patch_visual", json!({"shadows":true}))
            .unwrap();
        let state = engine.services_mut().get_mut::<LiveState>().unwrap();
        state.visual.environment.intensity = 0.5;
        assert!(engine.invoke("live.undo_visual", json!({})).is_err());
        assert_eq!(
            engine.observe("live.visual", json!({})).unwrap()["visual"]["environment"]["intensity"],
            0.5
        );
    }
}
