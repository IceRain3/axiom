//! Native 3D scene components and perspective camera.
use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_runtime::World;
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MESH_COMPONENT: &str = "mesh3d";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mesh3d {
    pub translation: [f32; 3],
    pub rotation_y: f32,
    pub scale: [f32; 3],
    pub color: [f32; 4],
}

impl Mesh3d {
    pub fn validate(&self) -> Result<()> {
        if self
            .translation
            .iter()
            .any(|v| !v.is_finite() || v.abs() > 1e6)
            || !self.rotation_y.is_finite()
            || self.scale.iter().any(|v| !(0.001..=1000.0).contains(v))
            || self.color.iter().any(|v| !(0.0..=1.0).contains(v))
        {
            return Err(Error("invalid 3D mesh transform or color".into()));
        }
        Ok(())
    }

    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::from_array(self.scale),
            Quat::from_rotation_y(self.rotation_y),
            Vec3::from_array(self.translation),
        )
    }

    pub fn schema() -> Value {
        json!({
            "type": "object", "additionalProperties": false,
            "required": ["translation", "rotation_y", "scale", "color"],
            "properties": {
                "translation": {"type": "array", "minItems": 3, "maxItems": 3,
                    "items": {"type": "number", "minimum": -1e6, "maximum": 1e6}},
                "rotation_y": {"type": "number"},
                "scale": {"type": "array", "minItems": 3, "maxItems": 3,
                    "items": {"type": "number", "minimum": 0.001, "maximum": 1000}},
                "color": {"type": "array", "minItems": 4, "maxItems": 4,
                    "items": {"type": "number", "minimum": 0, "maximum": 1}}
            }
        })
    }
}

/// Register a typed mesh column in a world before attaching meshes.
/// Meshes are part of World checkpoints, unlike the independent camera service.
pub fn register_meshes(world: &mut World) -> Result<()> {
    world
        .components_mut()
        .register(MESH_COMPONENT, Mesh3d::schema(), Mesh3d::validate)
}

/// The opaque pass's clear colour until a camera sets one (linear).
pub const DEFAULT_BACKGROUND: [f32; 3] = [0.012, 0.018, 0.032];

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Camera3d {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub fov_degrees: f32,
    /// What is up on the screen, about: a camera that is tilted has its own.
    #[serde(default = "world_up")]
    pub up: [f32; 3],
    /// Metres between which it sees things.
    #[serde(default = "nearest")]
    pub near: f32,
    #[serde(default = "farthest")]
    pub far: f32,
    /// An orthographic camera sees everything in its true size: from its
    /// middle to the upper edge of the picture so many metres. None: far
    /// things are smaller, by `fov_degrees`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orthographic: Option<f32>,
}

fn nearest() -> f32 {
    0.1
}

fn farthest() -> f32 {
    2000.0
}

fn world_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

impl Default for Camera3d {
    fn default() -> Self {
        Self {
            eye: [12.0, 9.0, 15.0],
            target: [0.0, 0.5, 0.0],
            fov_degrees: 50.0,
            up: world_up(),
            near: nearest(),
            far: farthest(),
            orthographic: None,
        }
    }
}

impl Camera3d {
    /// Angles a camera may see, up and down together.
    pub const FOV: std::ops::RangeInclusive<f32> = 1.0..=179.0;
    /// Where things begin to be seen, and where they end.
    pub const NEAR: std::ops::RangeInclusive<f32> = 0.001..=1000.0;
    pub const FAR: std::ops::RangeInclusive<f32> = 0.1..=100_000.0;
    /// Half of the height an orthographic camera sees.
    pub const HALF: std::ops::RangeInclusive<f32> = 0.001..=100_000.0;

    /// What is wrong with how far it sees; None: nothing.
    pub fn check_lens(near: f32, far: f32, orthographic: Option<f32>) -> Result<()> {
        let told = |what: &str, range: &std::ops::RangeInclusive<f32>, value: f32| {
            Error(format!(
                "{what} of a camera is from {} to {}, not {value}",
                range.start(),
                range.end()
            ))
        };
        for (what, range, value) in [
            ("the near plane", Self::NEAR, near),
            ("the far plane", Self::FAR, far),
            ("the size", Self::HALF, orthographic.unwrap_or(1.0)),
        ] {
            if !range.contains(&value) {
                return Err(told(what, &range, value));
            }
        }
        if far <= near * 1.001 {
            return Err(Error(format!(
                "the far plane of a camera ({far}) is beyond the near one ({near})"
            )));
        }
        Ok(())
    }

    /// Half of the height it sees so far away.
    pub fn half_height(&self, distance: f32) -> f32 {
        let wide = (self.fov_degrees.to_radians() * 0.5).tan();
        self.orthographic.unwrap_or(wide * distance)
    }

    pub fn forward(&self) -> Vec3 {
        (Vec3::from_array(self.target) - Vec3::from_array(self.eye)).normalize_or_zero()
    }

    /// How far something is for this camera, squared: from its eye, or from
    /// the plane of an orthographic one.
    pub fn away(&self, place: Vec3) -> f32 {
        let to = place - Vec3::from_array(self.eye);
        match self.orthographic {
            Some(_) => {
                let depth = to.dot(self.forward());
                depth * depth.abs()
            }
            None => to.length_squared(),
        }
    }

    /// The right and up axes of the picture.
    pub fn axes(&self) -> [Vec3; 2] {
        let forward =
            (Vec3::from_array(self.target) - Vec3::from_array(self.eye)).normalize_or_zero();
        let mut right = forward.cross(Vec3::from_array(self.up)).normalize_or_zero();
        if right == Vec3::ZERO {
            right = Vec3::X;
        }
        [right, right.cross(forward).normalize_or_zero()]
    }

    /// World to clip space: depth 0 at the near plane, 1 at the far one.
    pub fn view_projection(&self, aspect: f32) -> Result<Mat4> {
        self.projected(aspect, self.near, self.far)
    }

    /// The same with the depth the other way round, 1 at the near plane, as
    /// things are drawn: numbers are finest near 0, which far things need.
    #[cfg(feature = "gpu")]
    pub(crate) fn drawn(&self, aspect: f32) -> Result<Mat4> {
        self.projected(aspect, self.far, self.near)
    }

    fn projected(&self, aspect: f32, near: f32, far: f32) -> Result<Mat4> {
        let eye = Vec3::from_array(self.eye);
        let target = Vec3::from_array(self.target);
        let up = Vec3::from_array(self.up);
        let direction = target - eye;
        if !eye.is_finite()
            || !target.is_finite()
            || eye.abs().max_element() > 1e6
            || target.abs().max_element() > 1e6
            || !(0.001..=1000.0).contains(&aspect)
            || !Self::FOV.contains(&self.fov_degrees)
            || direction.length_squared() < 1e-6
            || !up.is_finite()
            || !(1e-6..=1e6).contains(&up.length_squared())
            || direction.normalize().cross(up.normalize()).length_squared() < 1e-6
        {
            return Err(Error("invalid 3D camera".into()));
        }
        Self::check_lens(self.near, self.far, self.orthographic)?;
        let lens = match self.orthographic {
            Some(half) => {
                let wide = half * aspect;
                Mat4::orthographic_rh(-wide, wide, -half, half, near, far)
            }
            None => Mat4::perspective_rh(self.fov_degrees.to_radians(), aspect, near, far),
        };
        Ok(lens * Mat4::look_at_rh(eye, target, up.normalize()))
    }

    fn schema() -> Value {
        let vector = json!({"type": "array", "minItems": 3, "maxItems": 3,
            "items": {"type": "number", "minimum": -1e6, "maximum": 1e6}});
        json!({"type": "object", "additionalProperties": false,
            "required": ["eye", "target", "fov_degrees"],
            "properties": {"eye": vector, "target": vector,
                "fov_degrees": {"type": "number", "minimum": 1, "maximum": 179}}})
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct Instance3d {
    pub model: [[f32; 4]; 4],
    /// Tint. An alpha of [`UNLIT`] draws the instance unlit (its colour
    /// as is, values above 1 bloom) and keeps it out of shadow maps:
    /// particles and other effects. [`faded`] adds how opaque it is.
    pub color: [f32; 4],
    /// Numbers of the object for custom shaders (`in.values`).
    pub values: [f32; 4],
    /// How it glows, and 1; zeros: the way its material does.
    pub glow: [f32; 4],
}

impl Instance3d {
    /// See [`Self::glow`].
    pub fn glowing(glow: Option<[f32; 3]>) -> [f32; 4] {
        glow.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0])
    }
}

/// An alpha of an [`Instance3d`] colour with how opaque the instance is,
/// 0 to 1. One that lets something through is drawn after the opaque ones.
pub fn faded(alpha: f32, opacity: f32) -> f32 {
    alpha - 0.49 * (1.0 - opacity.clamp(0.0, 1.0))
}

/// How opaque an instance is (see [`faded`]).
pub fn opacity(alpha: f32) -> f32 {
    1.0 - (alpha.round() - alpha) / 0.49
}

/// Alpha of an [`Instance3d`] colour that marks an unlit, shadowless instance.
pub const UNLIT: f32 = 2.0;
/// Alphas of lit instances with Mesh Renderer shadow options: cast none,
/// receive none, neither, or only cast (not drawn in the main pass).
pub const NO_SHADOW_CAST: f32 = 3.0;
pub const NO_SHADOW_RECEIVE: f32 = 4.0;
pub const NO_SHADOWS: f32 = 5.0;
pub const SHADOWS_ONLY: f32 = 6.0;

/// Added to any of these alphas: the instance is drawn over the world, with
/// the field of view of [`crate::gpu3d::Renderer3d::set_front_view`].
pub const IN_FRONT: f32 = 10.0;

/// An alpha without [`IN_FRONT`], and whether it had it.
pub fn in_front(alpha: f32) -> (f32, bool) {
    if alpha.round() >= IN_FRONT {
        (alpha - IN_FRONT, true)
    } else {
        (alpha, false)
    }
}

/// The alpha a lit instance is drawn with: whether it casts and receives
/// shadows, or is only a shadow caster.
pub fn shadow_alpha(cast: bool, receive: bool, shadows_only: bool) -> f32 {
    match (shadows_only, cast, receive) {
        (true, _, _) => SHADOWS_ONLY,
        (false, true, true) => 1.0,
        (false, false, true) => NO_SHADOW_CAST,
        (false, true, false) => NO_SHADOW_RECEIVE,
        (false, false, false) => NO_SHADOWS,
    }
}

#[derive(Default)]
pub struct Frame3d {
    pub instances: Vec<Instance3d>,
}

impl Frame3d {
    pub fn extract(&mut self, world: &World) -> Result<()> {
        self.extract_with(world, |_, mesh| *mesh)
    }

    #[cfg(feature = "physics")]
    pub fn extract_physics(&mut self, world: &World) -> Result<()> {
        use axiom_physics::{Body3d, BODY_COMPONENT};

        let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
        self.extract_with(world, |id, mesh| {
            let mut mesh = *mesh;
            if let Some(body) = bodies.get(id) {
                mesh.translation = body.position;
            }
            mesh
        })
    }

    /// Allow a native host to resolve authoritative transforms, e.g. from physics.
    pub fn extract_with(
        &mut self,
        world: &World,
        mut resolve: impl FnMut(u32, &Mesh3d) -> Mesh3d,
    ) -> Result<()> {
        let meshes = world.components().column::<Mesh3d>(MESH_COMPONENT)?;
        self.instances.clear();
        for (id, mesh) in meshes.iter() {
            let mesh = resolve(id, mesh);
            mesh.validate()?;
            self.instances.push(Instance3d {
                model: mesh.matrix().to_cols_array_2d(),
                color: mesh.color,
                values: [0.0; 4],
                glow: [0.0; 4],
            });
        }
        Ok(())
    }
}

pub struct Scene3dPlugin;

impl Plugin for Scene3dPlugin {
    fn name(&self) -> &'static str {
        "render3d"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["world"]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(Camera3d::default())?;
        let empty = json!({"type": "object", "additionalProperties": false});
        context.command(
            "initialize",
            "Register the typed cube mesh component in the current world.",
            empty.clone(),
            json!({"type": "object", "required": ["component"], "properties": {
                "component": {"const": MESH_COMPONENT}
            }}),
            |services, input| {
                crate::empty(&input)?;
                let world = services
                    .get_mut::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                register_meshes(world)?;
                Ok(json!({"component": MESH_COMPONENT}))
            },
        )?;
        context.read_command(
            "camera",
            "Inspect the perspective camera.",
            empty.clone(),
            Camera3d::schema(),
            |services, input| {
                crate::empty(&input)?;
                let camera = services
                    .get::<Camera3d>()
                    .ok_or_else(|| Error("missing 3D camera".into()))?;
                Ok(json!(camera))
            },
        )?;
        context.command(
            "configure_camera",
            "Replace the perspective camera.",
            Camera3d::schema(),
            Camera3d::schema(),
            |services, input| {
                let camera: Camera3d =
                    serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                camera.view_projection(1.0)?;
                *services
                    .get_mut::<Camera3d>()
                    .ok_or_else(|| Error("missing 3D camera".into()))? = camera;
                Ok(json!(camera))
            },
        )?;
        context.read_command(
            "count",
            "Count entities with registered cube meshes.",
            empty,
            json!({"type": "object", "required": ["instances"],
                "properties": {"instances": {"type": "integer"}}}),
            |services, input| {
                crate::empty(&input)?;
                let world = services
                    .get::<World>()
                    .ok_or_else(|| Error("missing world".into()))?;
                let count = world
                    .components()
                    .column::<Mesh3d>(MESH_COMPONENT)?
                    .iter()
                    .count();
                Ok(json!({"instances": count}))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use axiom_runtime::RuntimePlugin;

    fn mesh() -> Mesh3d {
        Mesh3d {
            translation: [1.0, 2.0, 3.0],
            rotation_y: 0.0,
            scale: [2.0; 3],
            color: [0.2, 0.4, 0.8, 1.0],
        }
    }

    #[test]
    fn native_meshes_extract_and_rollback() {
        let mut world = World::default();
        register_meshes(&mut world).unwrap();
        let id = world.spawn("cube".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, MESH_COMPONENT, mesh()).unwrap();
        let checkpoint = world.checkpoint().unwrap();
        let mut frame = Frame3d::default();
        frame.extract(&world).unwrap();
        assert_eq!(frame.instances.len(), 1);
        assert_eq!(frame.instances[0].model[3], [1.0, 2.0, 3.0, 1.0]);
        world.despawn(id).unwrap();
        frame.extract(&world).unwrap();
        assert!(frame.instances.is_empty());
        world.rollback(checkpoint).unwrap();
        frame.extract(&world).unwrap();
        assert_eq!(frame.instances.len(), 1);
    }

    #[test]
    fn camera_rejects_degenerate_view() {
        let camera = Camera3d::default();
        assert!(camera.view_projection(16.0 / 9.0).unwrap().is_finite());
        let invalid = Camera3d {
            eye: camera.target,
            ..camera
        };
        assert!(invalid.view_projection(1.0).is_err());
    }

    #[test]
    fn reflected_mesh_registration_and_validation() {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)
            .unwrap()
            .add(Scene3dPlugin)
            .unwrap();
        engine.invoke("render3d.initialize", json!({})).unwrap();
        let entity = engine
            .invoke("world.spawn", json!({"name": "cube"}))
            .unwrap();
        let id = entity["id"].as_u64().unwrap();
        engine
            .invoke(
                "world.set_component",
                json!({
                    "id": id, "component": MESH_COMPONENT, "value": mesh()
                }),
            )
            .unwrap();
        let mut bad = mesh();
        bad.scale[0] = 0.0;
        assert!(engine
            .invoke(
                "world.set_component",
                json!({
                    "id": id, "component": MESH_COMPONENT, "value": bad
                })
            )
            .is_err());
        assert_eq!(
            engine.invoke("render3d.count", json!({})).unwrap()["instances"],
            1
        );
        assert_eq!(
            engine
                .invoke(
                    "world.get_component",
                    json!({
                        "id": id, "component": MESH_COMPONENT
                    })
                )
                .unwrap(),
            json!(mesh())
        );
    }
}
