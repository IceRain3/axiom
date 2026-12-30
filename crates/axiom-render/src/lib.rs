//! Inspectable 2D and 3D rendering with native frame extraction.
#![forbid(unsafe_code)]

pub mod effects;
pub mod environment;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "gpu")]
pub mod gpu3d;
pub mod graph;
pub mod lamp_shadows;
pub mod lighting;
pub mod postprocess;
pub mod shadows;

#[cfg(test)]
mod shader_tests {
    #[test]
    fn post_shader_validates_without_gpu() {
        validate(include_str!("post.wgsl"));
    }

    #[test]
    fn shadow_shader_validates_without_gpu() {
        validate(include_str!("shadow.wgsl"));
    }

    #[test]
    fn view_depth_shader_validates_without_gpu() {
        validate(include_str!("view_depth.wgsl"));
    }

    #[test]
    fn history_shader_validates_without_gpu() {
        validate(include_str!("history.wgsl"));
    }

    #[test]
    fn mesh_shader_validates_without_gpu() {
        validate(include_str!("mesh.wgsl"));
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn effect_shaders_validate_without_gpu() {
        for source in crate::gpu3d::effect_shader_sources() {
            validate(&source);
        }
    }

    fn validate(source: &str) {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }
}
pub mod scene3d;
pub mod shader;
pub mod visibility;

use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_runtime::World;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderSettings {
    pub center: [f64; 2],
    pub vertical_span: f64,
    pub radius: f64,
    pub background: [f32; 4],
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self {
            center: [0.0; 2],
            vertical_span: 20.0,
            radius: 0.16,
            background: [0.008, 0.012, 0.025, 1.0],
        }
    }
}

impl RenderSettings {
    pub fn validate(&self) -> Result<()> {
        if self.center.iter().any(|v| !v.is_finite() || v.abs() > 1e9)
            || !(0.01..=1e6).contains(&self.vertical_span)
            || !(0.001..=1e4).contains(&self.radius)
            || self.background.iter().any(|v| !(0.0..=1.0).contains(v))
        {
            return Err(Error("invalid render settings".into()));
        }
        Ok(())
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct Instance {
    pub center: [f32; 2],
    pub half_extent: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Default)]
pub struct Frame {
    pub instances: Vec<Instance>,
    pub background: [f32; 4],
}

const PALETTE: [[f32; 4]; 5] = [
    [0.08, 0.72, 0.95, 1.0],
    [0.12, 0.90, 0.55, 1.0],
    [0.96, 0.36, 0.18, 1.0],
    [0.72, 0.30, 0.96, 1.0],
    [0.95, 0.76, 0.22, 1.0],
];

impl Frame {
    /// Extract visible entities. Reuses allocation across frames.
    /// Camera coordinates are relative to the center; world Y increases upward.
    pub fn extract(
        &mut self,
        world: &World,
        settings: &RenderSettings,
        width: u32,
        height: u32,
    ) -> Result<()> {
        settings.validate()?;
        if width == 0 || height == 0 {
            return Err(Error("viewport must be nonzero".into()));
        }
        self.instances.clear();
        self.background = settings.background;
        let half_y = settings.vertical_span * 0.5;
        let half_x = half_y * f64::from(width) / f64::from(height);
        let extent = [
            (settings.radius / half_x) as f32,
            (settings.radius / half_y) as f32,
        ];
        for entity in world.entities() {
            let x = entity.position[0] - settings.center[0];
            let y = entity.position[1] - settings.center[1];
            if !x.is_finite()
                || !y.is_finite()
                || x.abs() > half_x + settings.radius
                || y.abs() > half_y + settings.radius
            {
                continue;
            }
            self.instances.push(Instance {
                center: [(x / half_x) as f32, (y / half_y) as f32],
                half_extent: extent,
                color: PALETTE[entity.id as usize % PALETTE.len()],
            });
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Viewport {
    width: u32,
    height: u32,
}

fn empty(input: &Value) -> Result<()> {
    if input.as_object().is_some_and(|object| object.is_empty()) {
        Ok(())
    } else {
        Err(Error("expected an empty object".into()))
    }
}

fn settings_schema() -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["center", "vertical_span", "radius", "background"],
        "properties": {
            "center": {"type": "array", "minItems": 2, "maxItems": 2,
                "items": {"type": "number", "minimum": -1e9, "maximum": 1e9}},
            "vertical_span": {"type": "number", "minimum": 0.01, "maximum": 1e6},
            "radius": {"type": "number", "minimum": 0.001, "maximum": 1e4},
            "background": {"type": "array", "minItems": 4, "maxItems": 4,
                "items": {"type": "number", "minimum": 0, "maximum": 1}}
        }
    })
}

pub struct RenderPlugin;

impl Plugin for RenderPlugin {
    fn name(&self) -> &'static str {
        "render"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["world"]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(RenderSettings::default())?;
        context.read_command(
            "settings",
            "Inspect the 2D camera and render settings.",
            json!({"type": "object", "additionalProperties": false}),
            settings_schema(),
            |services, input| {
                empty(&input)?;
                let settings = services
                    .get::<RenderSettings>()
                    .ok_or_else(|| Error("missing render settings".into()))?;
                Ok(json!(settings))
            },
        )?;
        context.command(
            "configure",
            "Replace the 2D camera and render settings.",
            settings_schema(),
            settings_schema(),
            |services, input| {
                let value: RenderSettings =
                    serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                value.validate()?;
                *services
                    .get_mut::<RenderSettings>()
                    .ok_or_else(|| Error("missing render settings".into()))? = value;
                Ok(json!(value))
            },
        )?;
        context.read_command(
            "visible",
            "Count visible entities for a viewport, without creating a GPU surface.",
            json!({"type": "object", "required": ["width", "height"],
            "additionalProperties": false, "properties": {
                "width": {"type": "integer", "minimum": 1, "maximum": u32::MAX},
                "height": {"type": "integer", "minimum": 1, "maximum": u32::MAX}
            }}),
            json!({"type": "object", "required": ["instances", "tick"], "properties": {
                "instances": {"type": "integer"}, "tick": {"type": "integer"}
            }}),
            |services, input| {
                let viewport: Viewport =
                    serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                let world = services
                    .get::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                let settings = services
                    .get::<RenderSettings>()
                    .ok_or_else(|| Error("missing render settings".into()))?;
                let mut frame = Frame::default();
                frame.extract(world, settings, viewport.width, viewport.height)?;
                Ok(json!({"instances": frame.instances.len(), "tick": world.tick()}))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use axiom_runtime::RuntimePlugin;

    #[test]
    fn camera_preserves_aspect_and_culls() {
        let mut world = World::default();
        world.spawn("center".into(), [0.0; 2], [0.0; 2]).unwrap();
        world
            .spawn("outside".into(), [40.0, 0.0], [0.0; 2])
            .unwrap();
        let mut frame = Frame::default();
        frame
            .extract(&world, &RenderSettings::default(), 1600, 800)
            .unwrap();
        assert_eq!(frame.instances.len(), 1);
        let instance = frame.instances[0];
        assert_eq!(instance.center, [0.0; 2]);
        assert!((instance.half_extent[1] - 2.0 * instance.half_extent[0]).abs() < 1e-6);
    }

    #[test]
    fn invalid_camera_does_not_replace_settings() {
        let mut engine = Engine::new();
        assert!(engine.add(RenderPlugin).is_err());
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(RenderPlugin)
            .unwrap();
        let initial = engine.invoke("render.settings", json!({})).unwrap();
        let mut invalid = initial.clone();
        invalid["vertical_span"] = json!(0);
        assert!(engine.invoke("render.configure", invalid).is_err());
        assert_eq!(
            engine.invoke("render.settings", json!({})).unwrap(),
            initial
        );
    }

    #[test]
    fn reflected_visibility_tracks_world() {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(RenderPlugin)
            .unwrap();
        engine
            .invoke("world.spawn", json!({"name": "a", "velocity": [60, 0]}))
            .unwrap();
        let viewport = json!({"width": 800, "height": 800});
        assert_eq!(
            engine.invoke("render.visible", viewport.clone()).unwrap()["instances"],
            1
        );
        engine.invoke("world.step", json!({"steps": 60})).unwrap();
        assert_eq!(
            engine.invoke("render.visible", viewport).unwrap()["instances"],
            0
        );
    }
}
