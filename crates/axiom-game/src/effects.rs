//! Effect components on scene objects (Unity's Effects category): Halo,
//! Lens Flare, Line Renderer, Trail Renderer, Projector and Visual Effect.
//! Settings are authored data; [`SceneEffects`] keeps their runtime state
//! (trail points, Visual Effect spawning) and, with the `render` feature,
//! fills an `axiom_render::effects::EffectFrame` for a view. Hosts drive it
//! like particles; nothing here touches JSON per frame.
use axiom_core::{Error, Result};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// Limits per scene.
pub const MAX_HALOS: usize = 512;
pub const MAX_LENS_FLARES: usize = 16;
pub const MAX_LINES: usize = 512;
pub const MAX_TRAILS: usize = 512;
pub const MAX_PROJECTORS: usize = 32;
pub const MAX_VISUAL_EFFECTS: usize = 16;
/// Points of one Line Renderer.
pub const MAX_LINE_POINTS: usize = 256;
/// Points one Trail Renderer keeps.
pub const MAX_TRAIL_POINTS: usize = 512;
/// Particles of one Visual Effect.
pub const MAX_VISUAL_EFFECT_PARTICLES: u32 = 131_072;

/// How an effect blends with the scene behind it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    /// Ordinary transparency.
    #[default]
    Alpha,
    /// Adds light (glows, fire, magic).
    Additive,
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|value| value.is_finite())
}

fn color_ok(color: &[f32]) -> bool {
    color.iter().all(|value| (0.0..=1.0).contains(value))
}

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

/// A soft glow around the object (Unity's Halo).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HaloSettings {
    pub color: [f32; 3],
    /// Diameter, metres.
    pub size: f32,
    /// Glow multiplier, 0..20; above 1 blooms with HDR post-processing.
    pub brightness: f32,
}

impl Default for HaloSettings {
    fn default() -> Self {
        Self {
            color: [1.0, 0.9, 0.6],
            size: 1.0,
            brightness: 1.0,
        }
    }
}

impl HaloSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color)
                && (0.01..=100.0).contains(&self.size)
                && (0.0..=20.0).contains(&self.brightness),
            "halo",
        )
    }
}

/// A lens flare where the object is, hidden when something is in front
/// (Unity's Lens Flare with a built-in flare).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LensFlareSettings {
    pub color: [f32; 3],
    /// 0..10.
    pub brightness: f32,
    /// A sun: the flare comes from infinitely far along the direction the
    /// object faces (-Z, like a directional light) instead of its position.
    pub directional: bool,
}

impl Default for LensFlareSettings {
    fn default() -> Self {
        Self {
            color: [1.0, 0.95, 0.85],
            brightness: 1.0,
            directional: false,
        }
    }
}

impl LensFlareSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color) && (0.0..=10.0).contains(&self.brightness),
            "lens flare",
        )
    }
}

/// A camera-facing ribbon through points (Unity's Line Renderer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LineSettings {
    pub points: Vec<[f32; 3]>,
    /// Points are world positions; otherwise they move with the object.
    pub world_space: bool,
    /// Connect the last point back to the first.
    pub looped: bool,
    /// Width at the start and the end, metres.
    pub width: [f32; 2],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    /// Colour multiplier, 0..20.
    pub brightness: f32,
    pub blend: Blend,
    /// Fade the ribbon's edges.
    pub soft_edges: bool,
}

impl Default for LineSettings {
    fn default() -> Self {
        Self {
            points: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            world_space: false,
            looped: false,
            width: [0.1, 0.1],
            color_start: [1.0; 4],
            color_end: [1.0; 4],
            brightness: 1.0,
            blend: Blend::Alpha,
            soft_edges: false,
        }
    }
}

impl LineSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (2..=MAX_LINE_POINTS).contains(&self.points.len())
                && self
                    .points
                    .iter()
                    .all(|point| finite(point) && point.iter().all(|v| v.abs() <= 1e6))
                && self.width.iter().all(|width| (0.0..=100.0).contains(width))
                && color_ok(&self.color_start)
                && color_ok(&self.color_end)
                && (0.0..=20.0).contains(&self.brightness),
            "line renderer",
        )
    }
}

/// A ribbon left behind a moving object (Unity's Trail Renderer).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrailSettings {
    /// Seconds a point of the trail lives.
    pub time: f32,
    /// A new point is added after moving this far, metres.
    pub min_vertex_distance: f32,
    /// Width at the object (start) and at the tail (end).
    pub width: [f32; 2],
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    pub brightness: f32,
    pub blend: Blend,
    pub soft_edges: bool,
    /// Add new points; off lets the trail fade out.
    pub emitting: bool,
}

impl Default for TrailSettings {
    fn default() -> Self {
        Self {
            time: 1.0,
            min_vertex_distance: 0.1,
            width: [0.3, 0.0],
            color_start: [1.0; 4],
            color_end: [1.0, 1.0, 1.0, 0.0],
            brightness: 1.0,
            blend: Blend::Alpha,
            soft_edges: true,
            emitting: true,
        }
    }
}

impl TrailSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.05..=30.0).contains(&self.time)
                && (0.001..=10.0).contains(&self.min_vertex_distance)
                && self.width.iter().all(|width| (0.0..=100.0).contains(width))
                && color_ok(&self.color_start)
                && color_ok(&self.color_end)
                && (0.0..=20.0).contains(&self.brightness),
            "trail renderer",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectorBlend {
    /// Darkens (blob shadows).
    #[default]
    Multiply,
    /// Adds light.
    Additive,
    /// Paints over by alpha (decals).
    Alpha,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectorShape {
    #[default]
    Disc,
    Square,
    /// The image file in `texture`.
    Texture,
}

/// Casts a colour or image onto the surfaces inside its frustum, along the
/// object's -Z axis (Unity's Projector).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectorSettings {
    pub orthographic: bool,
    /// Vertical field of view, degrees (perspective).
    pub fov: f32,
    /// Half height of the box, metres (orthographic).
    pub size: f32,
    /// Width / height.
    pub aspect: f32,
    pub near: f32,
    pub far: f32,
    pub color: [f32; 4],
    /// Colour multiplier for additive projectors, 0..20.
    pub brightness: f32,
    pub blend: ProjectorBlend,
    pub shape: ProjectorShape,
    /// Project-relative image path (PNG, JPEG) for the texture shape.
    pub texture: String,
    /// Fade towards the far plane, 0..1.
    pub falloff: f32,
}

impl Default for ProjectorSettings {
    fn default() -> Self {
        Self {
            orthographic: false,
            fov: 30.0,
            size: 1.0,
            aspect: 1.0,
            near: 0.1,
            far: 10.0,
            color: [0.0, 0.0, 0.0, 0.6],
            brightness: 1.0,
            blend: ProjectorBlend::Multiply,
            shape: ProjectorShape::Disc,
            texture: String::new(),
            falloff: 0.3,
        }
    }
}

impl ProjectorSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (1.0..=179.0).contains(&self.fov)
                && (0.01..=1000.0).contains(&self.size)
                && (0.05..=20.0).contains(&self.aspect)
                && (0.01..=1000.0).contains(&self.near)
                && self.far > self.near
                && self.far <= 10_000.0
                && color_ok(&self.color)
                && (0.0..=20.0).contains(&self.brightness)
                && (0.0..=1.0).contains(&self.falloff)
                && self.texture.len() <= 256
                && (self.shape != ProjectorShape::Texture || !self.texture.is_empty()),
            "projector",
        )?;
        if !self.texture.is_empty() {
            axiom_assets_path(&self.texture)?;
        }
        Ok(())
    }
}

/// The kinds of flat things sorted together; at the same place the first
/// ones are drawn first.
#[cfg(feature = "render")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Flat {
    Billboard,
    Shape,
    Map,
    Sprite,
    Text,
    Group,
}

/// A project-relative path without parent steps, drive letters or roots.
pub(crate) fn axiom_assets_path(path: &str) -> Result<()> {
    use std::path::{Component, Path};
    if path.is_empty()
        || path.len() > 256
        || path.contains(['\\', ':', '\0'])
        || Path::new(path)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Error("a texture must be a relative project path".into()));
    }
    Ok(())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnShape {
    Point,
    #[default]
    Sphere,
    Cone,
    Box,
}

/// GPU-simulated particles (Unity's Visual Effect, without the node graph:
/// fixed Spawn → Initialize → Update → Output blocks edited as settings).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VisualEffectSettings {
    /// Particles kept on the GPU; the oldest are replaced first.
    pub capacity: u32,
    /// Spawn: particles per second while playing and looping.
    pub rate: f32,
    /// Spawn: particles at once when the effect starts.
    pub burst: u32,
    pub looping: bool,
    pub play_on_start: bool,
    /// Initialize: where particles start, in the object's space.
    pub shape: SpawnShape,
    pub radius: f32,
    /// Cone half-angle, degrees.
    pub angle: f32,
    pub box_size: [f32; 3],
    /// Seconds, min and max.
    pub lifetime: [f32; 2],
    /// Start speed, min and max.
    pub speed: [f32; 2],
    /// Update: acceleration, m/s².
    pub gravity: [f32; 3],
    /// Update: velocity lost per second.
    pub drag: f32,
    /// Update: noise force and its spatial frequency.
    pub turbulence: f32,
    pub frequency: f32,
    /// Update: swirl around the object's +Y axis.
    pub swirl: f32,
    /// Output: colour at birth and death (alpha fades).
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    pub brightness: f32,
    /// Output: size at birth and death, metres.
    pub size: [f32; 2],
    pub world_space: bool,
    pub blend: Blend,
}

impl Default for VisualEffectSettings {
    fn default() -> Self {
        Self {
            capacity: 20_000,
            rate: 2_000.0,
            burst: 0,
            looping: true,
            play_on_start: true,
            shape: SpawnShape::Sphere,
            radius: 0.5,
            angle: 25.0,
            box_size: [1.0; 3],
            lifetime: [1.0, 2.0],
            speed: [0.2, 0.8],
            gravity: [0.0; 3],
            drag: 1.0,
            turbulence: 0.5,
            frequency: 1.0,
            swirl: 0.0,
            color_start: [0.4, 0.7, 1.0, 1.0],
            color_end: [0.8, 0.3, 1.0, 0.0],
            brightness: 2.0,
            size: [0.06, 0.0],
            world_space: true,
            blend: Blend::Additive,
        }
    }
}

impl VisualEffectSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (1..=MAX_VISUAL_EFFECT_PARTICLES).contains(&self.capacity)
                && (0.0..=1_000_000.0).contains(&self.rate)
                && self.burst <= self.capacity
                && (0.0..=1000.0).contains(&self.radius)
                && (0.0..=180.0).contains(&self.angle)
                && self
                    .box_size
                    .iter()
                    .all(|side| (0.0..=1000.0).contains(side))
                && (0.01..=60.0).contains(&self.lifetime[0])
                && (self.lifetime[0]..=60.0).contains(&self.lifetime[1])
                && (0.0..=1000.0).contains(&self.speed[0])
                && (self.speed[0]..=1000.0).contains(&self.speed[1])
                && self.gravity.iter().all(|g| (-1000.0..=1000.0).contains(g))
                && (0.0..=100.0).contains(&self.drag)
                && (0.0..=1000.0).contains(&self.turbulence)
                && (0.0..=100.0).contains(&self.frequency)
                && (-100.0..=100.0).contains(&self.swirl)
                && color_ok(&self.color_start)
                && color_ok(&self.color_end)
                && (0.0..=50.0).contains(&self.brightness)
                && self.size.iter().all(|size| (0.0..=100.0).contains(size)),
            "visual effect",
        )
    }
}

/// Limits of the miscellaneous components.
pub const MAX_BILLBOARDS: usize = 256;
pub const MAX_SPRITE_SHAPES: usize = 128;
/// Sprite Masks one view applies (the shader's limit).
pub const MAX_SPRITE_MASKS: usize = 8;
pub const MAX_FORCE_FIELDS: usize = 16;
pub const MAX_WIND_ZONES: usize = 16;
pub const MAX_GRIDS: usize = 64;
pub const MAX_VOLUMES: usize = 32;
pub const MAX_TERRAINS: usize = 8;
/// Points of one Sprite Shape.
pub const MAX_SHAPE_POINTS: usize = 128;

fn image_path_ok(path: &str) -> bool {
    path.is_empty()
        || (path.len() <= 512
            && !path.starts_with(['/', '\\'])
            && !path.contains(':')
            && !path.split(['/', '\\']).any(|part| part == ".."))
}

/// How a billboard turns to the camera.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillboardMode {
    /// Turns about the vertical only (trees, signs).
    #[default]
    Upright,
    /// Faces the camera fully.
    Facing,
}

/// A camera-facing image (Unity's Billboard Renderer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BillboardSettings {
    /// Image under the asset root (empty: a plain quad).
    pub texture: String,
    pub color: [f32; 4],
    /// Width and height, metres.
    pub size: [f32; 2],
    pub mode: BillboardMode,
    /// The object's origin at the image's bottom edge (else its centre).
    pub bottom_pivot: bool,
    pub blend: Blend,
}

impl Default for BillboardSettings {
    fn default() -> Self {
        Self {
            texture: String::new(),
            color: [1.0; 4],
            size: [1.0, 1.0],
            mode: BillboardMode::Upright,
            bottom_pivot: true,
            blend: Blend::Alpha,
        }
    }
}

impl BillboardSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            image_path_ok(&self.texture)
                && color_ok(&self.color)
                && self.size.iter().all(|v| (0.0..=1000.0).contains(v)),
            "Billboard Renderer",
        )
    }
}

/// How a sprite renderer shows through Sprite Masks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskInteraction {
    #[default]
    None,
    VisibleInsideMask,
    VisibleOutsideMask,
}

/// A 2D shape along a spline in the object's XY plane, filled and edged
/// (Unity's Sprite Shape Renderer with its profile's fill and edge).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteShapeSettings {
    pub points: Vec<[f32; 2]>,
    pub closed: bool,
    /// Round the corners (Catmull-Rom through the points).
    pub smooth: bool,
    pub fill: bool,
    pub fill_color: [f32; 4],
    /// Fill image (empty: plain colour), repeated every `tiling` metres.
    pub fill_texture: String,
    pub tiling: f32,
    pub edge_color: [f32; 4],
    /// Edge width, metres (0: no edge).
    pub edge_width: f32,
    pub mask_interaction: MaskInteraction,
}

impl Default for SpriteShapeSettings {
    fn default() -> Self {
        Self {
            points: vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]],
            closed: true,
            smooth: false,
            fill: true,
            fill_color: [0.45, 0.7, 0.35, 1.0],
            fill_texture: String::new(),
            tiling: 1.0,
            edge_color: [0.25, 0.18, 0.1, 1.0],
            edge_width: 0.15,
            mask_interaction: MaskInteraction::None,
        }
    }
}

impl SpriteShapeSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (2..=MAX_SHAPE_POINTS).contains(&self.points.len())
                && self
                    .points
                    .iter()
                    .all(|point| finite(point) && point.iter().all(|v| v.abs() <= 1e4))
                && color_ok(&self.fill_color)
                && color_ok(&self.edge_color)
                && image_path_ok(&self.fill_texture)
                && (0.01..=1000.0).contains(&self.tiling)
                && (0.0..=100.0).contains(&self.edge_width),
            "Sprite Shape Renderer",
        )
    }

    /// The outline in the object's space (smoothed when asked).
    pub fn outline(&self) -> Vec<glam::Vec2> {
        let points: Vec<glam::Vec2> = self.points.iter().map(|p| glam::Vec2::from(*p)).collect();
        if !self.smooth || points.len() < 3 {
            return points;
        }
        let count = points.len();
        let at = |index: isize| -> glam::Vec2 {
            if self.closed {
                points[index.rem_euclid(count as isize) as usize]
            } else {
                points[index.clamp(0, count as isize - 1) as usize]
            }
        };
        let segments = if self.closed { count } else { count - 1 };
        let mut out = Vec::with_capacity(segments * 8 + 1);
        for segment in 0..segments as isize {
            let (p0, p1, p2, p3) = (
                at(segment - 1),
                at(segment),
                at(segment + 1),
                at(segment + 2),
            );
            for step in 0..8 {
                let t = step as f32 / 8.0;
                let (t2, t3) = (t * t, t * t * t);
                out.push(
                    0.5 * ((2.0 * p1)
                        + (-p0 + p2) * t
                        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3),
                );
            }
        }
        if !self.closed {
            out.push(points[count - 1]);
        }
        out
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskShape {
    #[default]
    Rectangle,
    Ellipse,
}

/// Where sprite renderers show (Unity's Sprite Mask): a rectangle or an
/// ellipse in the object's XY plane.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteMaskSettings {
    pub shape: MaskShape,
    pub size: [f32; 2],
}

impl Default for SpriteMaskSettings {
    fn default() -> Self {
        Self {
            shape: MaskShape::Rectangle,
            size: [2.0, 2.0],
        }
    }
}

impl SpriteMaskSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.size.iter().all(|v| (0.001..=10_000.0).contains(v)),
            "Sprite Mask",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldShape {
    #[default]
    Sphere,
    Hemisphere,
    Cylinder,
    Box,
}

/// Forces on the particles inside a volume (Unity's Particle System Force
/// Field): along a direction, towards the centre, around the axis, drag.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ForceFieldSettings {
    pub shape: FieldShape,
    /// Inner and outer radius (box: half-size), metres; cylinder length.
    pub start_range: f32,
    pub end_range: f32,
    pub length: f32,
    /// Acceleration along the object's axes, m/s².
    pub direction: [f32; 3],
    /// Pull towards the centre (negative pushes), m/s².
    pub gravity: f32,
    /// 0: pull from the centre … 1: pull to the outer edge.
    pub gravity_focus: f32,
    /// Spin around the object's Y axis, rad/s, and the pull keeping
    /// particles on the circle.
    pub rotation_speed: f32,
    pub rotation_attraction: f32,
    /// Slows particles, per second.
    pub drag: f32,
}

impl Default for ForceFieldSettings {
    fn default() -> Self {
        Self {
            shape: FieldShape::Sphere,
            start_range: 0.0,
            end_range: 5.0,
            length: 5.0,
            direction: [0.0; 3],
            gravity: 2.0,
            gravity_focus: 0.0,
            rotation_speed: 0.0,
            rotation_attraction: 0.5,
            drag: 0.0,
        }
    }
}

impl ForceFieldSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.0..=10_000.0).contains(&self.start_range)
                && (0.0..=10_000.0).contains(&self.end_range)
                && self.start_range <= self.end_range
                && (0.0..=10_000.0).contains(&self.length)
                && finite(&self.direction)
                && self.direction.iter().all(|v| v.abs() <= 1000.0)
                && (-1000.0..=1000.0).contains(&self.gravity)
                && (0.0..=1.0).contains(&self.gravity_focus)
                && (-100.0..=100.0).contains(&self.rotation_speed)
                && (0.0..=1.0).contains(&self.rotation_attraction)
                && (0.0..=100.0).contains(&self.drag),
            "Particle System Force Field",
        )
    }

    /// Whether `local` (in the field's space) is inside, and how far
    /// between the start and end range (0..1).
    pub fn inside(&self, local: Vec3) -> Option<f32> {
        let (distance, inside) = match self.shape {
            FieldShape::Sphere => (local.length(), true),
            FieldShape::Hemisphere => (local.length(), local.y >= 0.0),
            FieldShape::Cylinder => (
                glam::Vec2::new(local.x, local.z).length(),
                local.y.abs() <= self.length * 0.5,
            ),
            FieldShape::Box => (local.abs().max_element(), true),
        };
        (inside && distance <= self.end_range && distance >= self.start_range).then(|| {
            let span = (self.end_range - self.start_range).max(1e-4);
            (distance - self.start_range) / span
        })
    }

    /// Acceleration on a particle at `local` (field space) moving at
    /// `velocity` (field space): None outside.
    pub fn force(&self, local: Vec3, velocity: Vec3) -> Option<Vec3> {
        let along = self.inside(local)?;
        let mut force = Vec3::from_array(self.direction);
        let toward = -local.normalize_or_zero();
        // Focus 0 pulls towards the centre; 1 towards the outer edge.
        let focus_radius = self.gravity_focus * self.end_range;
        let sign = if local.length() > focus_radius {
            1.0
        } else {
            -1.0
        };
        force += toward * self.gravity * sign;
        if self.rotation_speed != 0.0 {
            let radial = glam::Vec2::new(local.x, local.z);
            let tangent = Vec3::new(-radial.y, 0.0, radial.x);
            let target = tangent * self.rotation_speed;
            let current = Vec3::new(velocity.x, 0.0, velocity.z);
            force += (target - current) * self.rotation_attraction * 4.0;
        }
        force -= velocity * self.drag;
        let _ = along;
        Some(force)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindMode {
    /// Blows along the object's +Z everywhere.
    #[default]
    Directional,
    /// Blows outwards from the object within its radius.
    Spherical,
}

/// Wind on particles (Unity's Wind Zone; trees are not supported).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindZoneSettings {
    pub mode: WindMode,
    pub radius: f32,
    /// Strength, m/s² on particles.
    pub main: f32,
    /// Random gusting.
    pub turbulence: f32,
    pub pulse_magnitude: f32,
    /// Pulses per second.
    pub pulse_frequency: f32,
}

impl Default for WindZoneSettings {
    fn default() -> Self {
        Self {
            mode: WindMode::Directional,
            radius: 20.0,
            main: 1.0,
            turbulence: 1.0,
            pulse_magnitude: 0.5,
            pulse_frequency: 0.01,
        }
    }
}

impl WindZoneSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.0..=100_000.0).contains(&self.radius)
                && (-1000.0..=1000.0).contains(&self.main)
                && (0.0..=1000.0).contains(&self.turbulence)
                && (0.0..=1000.0).contains(&self.pulse_magnitude)
                && (0.0..=100.0).contains(&self.pulse_frequency),
            "Wind Zone",
        )
    }

    /// Wind acceleration at `position` (world) and `time` for the zone at
    /// `world` (None outside a spherical zone).
    pub fn force(&self, world: Mat4, position: Vec3, time: f32) -> Option<Vec3> {
        let center = world.w_axis.truncate();
        let direction = match self.mode {
            WindMode::Directional => world.z_axis.truncate().normalize_or_zero(),
            WindMode::Spherical => {
                let offset = position - center;
                let distance = offset.length();
                if distance > self.radius {
                    return None;
                }
                offset.normalize_or_zero() * (1.0 - distance / self.radius.max(1e-4))
            }
        };
        let pulse = 1.0
            + self.pulse_magnitude * (time * self.pulse_frequency * std::f32::consts::TAU).sin();
        // Cheap smooth noise from the position and time.
        let p = position * 0.35 + Vec3::splat(time * 1.3);
        let gust = Vec3::new(
            (p.y * 1.7 + p.z).sin(),
            (p.z * 1.3 + p.x).sin() * 0.3,
            (p.x * 1.9 + p.y).sin(),
        ) * self.turbulence;
        Some(direction * self.main * pulse + gust)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellLayout {
    #[default]
    Rectangle,
    Hexagon,
    Isometric,
}

/// Axis order of cells (Unity's Cell Swizzle).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellSwizzle {
    #[default]
    Xyz,
    Xzy,
    Yxz,
    Yzx,
    Zxy,
    Zyx,
}

/// A layout of cells for placing things (Unity's Grid).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GridSettings {
    pub cell_size: [f32; 3],
    pub cell_gap: [f32; 3],
    pub layout: CellLayout,
    pub swizzle: CellSwizzle,
}

impl Default for GridSettings {
    fn default() -> Self {
        Self {
            cell_size: [1.0, 1.0, 0.0],
            cell_gap: [0.0; 3],
            layout: CellLayout::Rectangle,
            swizzle: CellSwizzle::Xyz,
        }
    }
}

impl GridSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.cell_size.iter().all(|v| (0.0..=10_000.0).contains(v))
                && self.cell_size[0] > 0.0
                && self.cell_size[1] > 0.0
                && self
                    .cell_gap
                    .iter()
                    .all(|v| (-10_000.0..=10_000.0).contains(v)),
            "Grid",
        )
    }

    pub fn swizzle(&self, v: Vec3) -> Vec3 {
        match self.swizzle {
            CellSwizzle::Xyz => v,
            CellSwizzle::Xzy => Vec3::new(v.x, v.z, v.y),
            CellSwizzle::Yxz => Vec3::new(v.y, v.x, v.z),
            CellSwizzle::Yzx => Vec3::new(v.y, v.z, v.x),
            CellSwizzle::Zxy => Vec3::new(v.z, v.x, v.y),
            CellSwizzle::Zyx => Vec3::new(v.z, v.y, v.x),
        }
    }

    /// The local centre of cell `cell` (Unity's GetCellCenterLocal).
    pub fn cell_center(&self, cell: [i32; 3]) -> Vec3 {
        let size = Vec3::from_array(self.cell_size);
        let step = size + Vec3::from_array(self.cell_gap);
        let [x, y, z] = cell.map(|v| v as f32);
        let local = match self.layout {
            CellLayout::Rectangle => Vec3::new(x * step.x, y * step.y, z * step.z) + size * 0.5,
            CellLayout::Hexagon => {
                // Pointy-top rows, odd rows shifted by half a cell.
                let shift = if cell[1].rem_euclid(2) == 1 { 0.5 } else { 0.0 };
                Vec3::new((x + shift) * step.x, y * step.y * 0.75, z * step.z)
            }
            CellLayout::Isometric => {
                Vec3::new((x - y) * step.x * 0.5, (x + y) * step.y * 0.5, z * step.z)
            }
        };
        self.swizzle(local)
    }

    /// The cell holding local point `local` (Unity's LocalToCell).
    pub fn cell_of(&self, local: Vec3) -> [i32; 3] {
        // Search near a first guess: exact for rectangles, nearest centre
        // for the other layouts.
        let size = Vec3::from_array(self.cell_size).max(Vec3::splat(1e-4));
        let step = size + Vec3::from_array(self.cell_gap);
        let unswizzled = match self.swizzle {
            CellSwizzle::Xyz => local,
            CellSwizzle::Xzy => Vec3::new(local.x, local.z, local.y),
            CellSwizzle::Yxz => Vec3::new(local.y, local.x, local.z),
            CellSwizzle::Yzx => Vec3::new(local.z, local.x, local.y),
            CellSwizzle::Zxy => Vec3::new(local.y, local.z, local.x),
            CellSwizzle::Zyx => Vec3::new(local.z, local.y, local.x),
        };
        let guess = (unswizzled / step.max(Vec3::splat(1e-4))).floor();
        let mut best = (
            [guess.x as i32, guess.y as i32, guess.z as i32],
            f32::INFINITY,
        );
        for dy in -2..=2 {
            for dx in -2..=2 {
                let cell = [guess.x as i32 + dx, guess.y as i32 + dy, guess.z as i32];
                let distance = self.cell_center(cell).distance(local);
                if distance < best.1 {
                    best = (cell, distance);
                }
            }
        }
        best.0
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeShape {
    #[default]
    Box,
    Sphere,
}

/// How a Volume shows light brighter than the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneMapping {
    None,
    Reinhard,
    Aces,
}

#[cfg(feature = "render")]
impl From<ToneMapping> for axiom_render::postprocess::ToneMapping {
    fn from(own: ToneMapping) -> Self {
        match own {
            ToneMapping::None => Self::None,
            ToneMapping::Reinhard => Self::Reinhard,
            ToneMapping::Aces => Self::Aces,
        }
    }
}

/// Post-processing overrides near or everywhere (Unity's Volume with a
/// profile of overrides). Unset overrides keep the scene's values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VolumeSettings {
    /// Everywhere, or inside its shape (plus the blend distance).
    pub global: bool,
    pub shape: VolumeShape,
    /// Box size and sphere radius in the object's space.
    pub size: [f32; 3],
    pub radius: f32,
    pub blend_distance: f32,
    pub weight: f32,
    /// Higher priorities apply over lower ones.
    pub priority: f32,
    pub exposure_ev: Option<f32>,
    pub bloom_threshold: Option<f32>,
    pub bloom_strength: Option<f32>,
    /// 0 grey … 1 unchanged … 2 vivid.
    pub saturation: Option<f32>,
    pub contrast: Option<f32>,
    /// Multiplies the image.
    pub color_filter: Option<[f32; 3]>,
    /// Darkens the corners, 0..1.
    pub vignette: Option<f32>,
    /// The curve of brightness: `none` (colours are shown as they are),
    /// `reinhard` or `aces`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone_mapping: Option<ToneMapping>,
}

impl Default for VolumeSettings {
    fn default() -> Self {
        Self {
            global: true,
            shape: VolumeShape::Box,
            size: [10.0; 3],
            radius: 5.0,
            blend_distance: 0.0,
            weight: 1.0,
            priority: 0.0,
            exposure_ev: None,
            bloom_threshold: None,
            bloom_strength: None,
            saturation: Some(1.2),
            contrast: None,
            color_filter: None,
            vignette: Some(0.25),
            tone_mapping: None,
        }
    }
}

impl VolumeSettings {
    pub fn validate(&self) -> Result<()> {
        let within = |value: Option<f32>, min: f32, max: f32| {
            value.is_none_or(|value| (min..=max).contains(&value))
        };
        check(
            self.size.iter().all(|v| (0.0..=100_000.0).contains(v))
                && (0.0..=100_000.0).contains(&self.radius)
                && (0.0..=100_000.0).contains(&self.blend_distance)
                && (0.0..=1.0).contains(&self.weight)
                && (-10_000.0..=10_000.0).contains(&self.priority)
                && within(self.exposure_ev, -4.0, 4.0)
                && within(self.bloom_threshold, 0.1, 16.0)
                && within(self.bloom_strength, 0.0, 2.0)
                && within(self.saturation, 0.0, 2.0)
                && within(self.contrast, 0.0, 2.0)
                && self.color_filter.is_none_or(|color| color_ok(&color))
                && within(self.vignette, 0.0, 1.0),
            "Volume",
        )
    }

    /// How much the volume at `world` applies to a camera at `eye`
    /// (0 outside … its weight inside).
    pub fn influence(&self, world: Mat4, eye: Vec3) -> f32 {
        if self.global {
            return self.weight;
        }
        let inverse = world.inverse();
        if !inverse.is_finite() {
            return 0.0;
        }
        let (scale, _, _) = world.to_scale_rotation_translation();
        let local = inverse.transform_point3(eye);
        // Distance outside the shape, in metres (approximately, by the
        // object's largest scale).
        let unit = scale.abs().max_element().max(1e-4);
        let outside = match self.shape {
            VolumeShape::Box => {
                let half = Vec3::from_array(self.size) * 0.5;
                (local.abs() - half).max(Vec3::ZERO).length() * unit
            }
            VolumeShape::Sphere => (local.length() - self.radius).max(0.0) * unit,
        };
        if outside <= 0.0 {
            self.weight
        } else if self.blend_distance > 0.0 && outside < self.blend_distance {
            self.weight * (1.0 - outside / self.blend_distance)
        } else {
            0.0
        }
    }
}

/// Where a terrain's heights come from.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainSource {
    /// Hills from layered noise.
    #[default]
    Noise,
    /// A grey image: black low, white high.
    Heightmap,
    Flat,
}

/// A heightfield ground (Unity's Terrain). The editor generates its mesh
/// (the object's mesh) from these settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainSettings {
    /// Width (x), height (y) and length (z), metres.
    pub size: [f32; 3],
    /// Heights per side (9..129).
    pub resolution: u32,
    pub source: TerrainSource,
    pub seed: u32,
    /// Hills per side.
    pub frequency: f32,
    pub octaves: u32,
    pub heightmap: String,
    pub color: [f32; 3],
    /// Ground image (empty: plain colour), repeated `tiling` times.
    pub texture: String,
    pub tiling: f32,
}

impl Default for TerrainSettings {
    fn default() -> Self {
        Self {
            size: [50.0, 6.0, 50.0],
            resolution: 65,
            source: TerrainSource::Noise,
            seed: 1,
            frequency: 3.0,
            octaves: 4,
            heightmap: String::new(),
            color: [0.42, 0.55, 0.3],
            texture: String::new(),
            tiling: 10.0,
        }
    }
}

impl TerrainSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.size.iter().all(|v| (0.0..=10_000.0).contains(v))
                && self.size[0] >= 1.0
                && self.size[2] >= 1.0
                && (9..=129).contains(&self.resolution)
                && (0.01..=100.0).contains(&self.frequency)
                && (1..=8).contains(&self.octaves)
                && image_path_ok(&self.heightmap)
                && image_path_ok(&self.texture)
                && color_ok(&self.color)
                && (0.01..=1000.0).contains(&self.tiling),
            "Terrain",
        )
    }

    /// Heights (0..1 of the height) in rows of `resolution` along x, from
    /// -z to +z. `image` is the heightmap's grey values (width, height,
    /// 0..1 values) for the heightmap source.
    pub fn heights(&self, image: Option<(u32, u32, &[f32])>) -> Vec<f32> {
        let n = self.resolution as usize;
        let mut out = vec![0.0; n * n];
        match self.source {
            TerrainSource::Flat => {}
            TerrainSource::Heightmap => {
                if let Some((width, height, values)) = image {
                    let (width, height) = (width as usize, height as usize);
                    if width * height == values.len() && width > 0 && height > 0 {
                        for j in 0..n {
                            for i in 0..n {
                                let u = i as f32 / (n - 1) as f32 * (width - 1) as f32;
                                // Image rows go from the far edge (+z).
                                let v = (1.0 - j as f32 / (n - 1) as f32) * (height - 1) as f32;
                                let (x0, y0) = (u.floor() as usize, v.floor() as usize);
                                let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
                                let (fx, fy) = (u - x0 as f32, v - y0 as f32);
                                let at = |x: usize, y: usize| values[y * width + x];
                                let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
                                let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
                                out[j * n + i] = top * (1.0 - fy) + bottom * fy;
                            }
                        }
                    }
                }
            }
            TerrainSource::Noise => {
                for j in 0..n {
                    for i in 0..n {
                        let (x, z) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
                        let mut value = 0.0;
                        let mut amplitude = 0.5;
                        let mut frequency = self.frequency;
                        for octave in 0..self.octaves {
                            value += amplitude
                                * value_noise(
                                    x * frequency,
                                    z * frequency,
                                    self.seed.wrapping_add(octave * 7919),
                                );
                            amplitude *= 0.5;
                            frequency *= 2.0;
                        }
                        out[j * n + i] = value.clamp(0.0, 1.0);
                    }
                }
            }
        }
        out
    }
}

fn hash(x: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (z as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Smooth value noise in 0..1.
fn value_noise(x: f32, z: f32, seed: u32) -> f32 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sz) = (smooth(fx), smooth(fz));
    let (ix, iz) = (x0 as i32, z0 as i32);
    let a = hash(ix, iz, seed);
    let b = hash(ix + 1, iz, seed);
    let c = hash(ix, iz + 1, seed);
    let d = hash(ix + 1, iz + 1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sz
}

/// The kinds of effect component, with their command names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectKind {
    Halo,
    LensFlare,
    Line,
    Trail,
    Projector,
    VisualEffect,
    Billboard,
    SpriteShape,
    SpriteMask,
    ForceField,
    WindZone,
    Grid,
    Volume,
    Terrain,
    Tilemap,
    TilemapRenderer,
    Video,
    Director,
    UiDocument,
    FlareLayer,
    LodGroup,
    LightAnchor,
    LightProbeGroup,
    LightProbeProxyVolume,
    OcclusionArea,
    OcclusionPortal,
    ReflectionProbe,
    Skybox,
    SortingGroup,
    SpriteRenderer,
    StreamingController,
    DecalProjector,
    CanvasRenderer,
    TextMesh,
}

impl EffectKind {
    pub const ALL: [EffectKind; 34] = [
        EffectKind::Halo,
        EffectKind::LensFlare,
        EffectKind::Line,
        EffectKind::Trail,
        EffectKind::Projector,
        EffectKind::VisualEffect,
        EffectKind::Billboard,
        EffectKind::SpriteShape,
        EffectKind::SpriteMask,
        EffectKind::ForceField,
        EffectKind::WindZone,
        EffectKind::Grid,
        EffectKind::Volume,
        EffectKind::Terrain,
        EffectKind::Tilemap,
        EffectKind::TilemapRenderer,
        EffectKind::Video,
        EffectKind::Director,
        EffectKind::UiDocument,
        EffectKind::FlareLayer,
        EffectKind::LodGroup,
        EffectKind::LightAnchor,
        EffectKind::LightProbeGroup,
        EffectKind::LightProbeProxyVolume,
        EffectKind::OcclusionArea,
        EffectKind::OcclusionPortal,
        EffectKind::ReflectionProbe,
        EffectKind::Skybox,
        EffectKind::SortingGroup,
        EffectKind::SpriteRenderer,
        EffectKind::StreamingController,
        EffectKind::DecalProjector,
        EffectKind::CanvasRenderer,
        EffectKind::TextMesh,
    ];

    pub fn name(self) -> &'static str {
        match self {
            EffectKind::Halo => "halo",
            EffectKind::LensFlare => "lens_flare",
            EffectKind::Line => "line_renderer",
            EffectKind::Trail => "trail_renderer",
            EffectKind::Projector => "projector",
            EffectKind::VisualEffect => "visual_effect",
            EffectKind::Billboard => "billboard_renderer",
            EffectKind::SpriteShape => "sprite_shape_renderer",
            EffectKind::SpriteMask => "sprite_mask",
            EffectKind::ForceField => "particle_system_force_field",
            EffectKind::WindZone => "wind_zone",
            EffectKind::Grid => "grid",
            EffectKind::Volume => "volume",
            EffectKind::Terrain => "terrain",
            EffectKind::Tilemap => "tilemap",
            EffectKind::TilemapRenderer => "tilemap_renderer",
            EffectKind::Video => "video_player",
            EffectKind::Director => "playable_director",
            EffectKind::UiDocument => "ui_document",
            EffectKind::FlareLayer => "flare_layer",
            EffectKind::LodGroup => "lod_group",
            EffectKind::LightAnchor => "light_anchor",
            EffectKind::LightProbeGroup => "light_probe_group",
            EffectKind::LightProbeProxyVolume => "light_probe_proxy_volume",
            EffectKind::OcclusionArea => "occlusion_area",
            EffectKind::OcclusionPortal => "occlusion_portal",
            EffectKind::ReflectionProbe => "reflection_probe",
            EffectKind::Skybox => "skybox",
            EffectKind::SortingGroup => "sorting_group",
            EffectKind::SpriteRenderer => "sprite_renderer",
            EffectKind::StreamingController => "streaming_controller",
            EffectKind::DecalProjector => "decal_projector",
            EffectKind::CanvasRenderer => "canvas_renderer",
            EffectKind::TextMesh => "text_mesh",
        }
    }

    /// Unity's component title.
    pub fn title(self) -> &'static str {
        match self {
            EffectKind::Halo => "Halo",
            EffectKind::LensFlare => "Lens Flare",
            EffectKind::Line => "Line Renderer",
            EffectKind::Trail => "Trail Renderer",
            EffectKind::Projector => "Projector",
            EffectKind::VisualEffect => "Visual Effect",
            EffectKind::Billboard => "Billboard Renderer",
            EffectKind::SpriteShape => "Sprite Shape Renderer",
            EffectKind::SpriteMask => "Sprite Mask",
            EffectKind::ForceField => "Particle System Force Field",
            EffectKind::WindZone => "Wind Zone",
            EffectKind::Grid => "Grid",
            EffectKind::Volume => "Volume",
            EffectKind::Terrain => "Terrain",
            EffectKind::Tilemap => "Tilemap",
            EffectKind::TilemapRenderer => "Tilemap Renderer",
            EffectKind::Video => "Video Player",
            EffectKind::Director => "Playable Director",
            EffectKind::UiDocument => "UI Document",
            EffectKind::FlareLayer => "Flare Layer",
            EffectKind::LodGroup => "LOD Group",
            EffectKind::LightAnchor => "Light Anchor",
            EffectKind::LightProbeGroup => "Light Probe Group",
            EffectKind::LightProbeProxyVolume => "Light Probe Proxy Volume",
            EffectKind::OcclusionArea => "Occlusion Area",
            EffectKind::OcclusionPortal => "Occlusion Portal",
            EffectKind::ReflectionProbe => "Reflection Probe",
            EffectKind::Skybox => "Skybox",
            EffectKind::SortingGroup => "Sorting Group",
            EffectKind::SpriteRenderer => "Sprite Renderer",
            EffectKind::StreamingController => "Streaming Controller",
            EffectKind::DecalProjector => "URP Decal Projector",
            EffectKind::CanvasRenderer => "Canvas Renderer",
            EffectKind::TextMesh => "Text Mesh",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Most of them in a scene.
    pub fn limit(self) -> usize {
        match self {
            EffectKind::Halo => MAX_HALOS,
            EffectKind::LensFlare => MAX_LENS_FLARES,
            EffectKind::Line => MAX_LINES,
            EffectKind::Trail => MAX_TRAILS,
            EffectKind::Projector => MAX_PROJECTORS,
            EffectKind::VisualEffect => MAX_VISUAL_EFFECTS,
            EffectKind::Billboard => MAX_BILLBOARDS,
            EffectKind::SpriteShape => MAX_SPRITE_SHAPES,
            EffectKind::SpriteMask => MAX_SPRITE_MASKS,
            EffectKind::ForceField => MAX_FORCE_FIELDS,
            EffectKind::WindZone => MAX_WIND_ZONES,
            EffectKind::Grid => MAX_GRIDS,
            EffectKind::Volume => MAX_VOLUMES,
            EffectKind::Terrain => MAX_TERRAINS,
            EffectKind::Tilemap => MAX_TILEMAPS,
            EffectKind::TilemapRenderer => MAX_TILEMAPS,
            EffectKind::Video => MAX_VIDEO_PLAYERS,
            EffectKind::Director => MAX_DIRECTORS,
            EffectKind::UiDocument => MAX_UI_DOCUMENTS,
            EffectKind::FlareLayer => MAX_FLARE_LAYERS,
            EffectKind::LodGroup => MAX_LOD_GROUPS,
            EffectKind::LightAnchor => MAX_LIGHT_ANCHORS,
            EffectKind::LightProbeGroup => MAX_LIGHT_PROBE_GROUPS,
            EffectKind::LightProbeProxyVolume => MAX_PROXY_VOLUMES,
            EffectKind::OcclusionArea => MAX_OCCLUSION_AREAS,
            EffectKind::OcclusionPortal => MAX_OCCLUSION_PORTALS,
            EffectKind::ReflectionProbe => MAX_REFLECTION_PROBES,
            EffectKind::Skybox => MAX_SKYBOXES,
            EffectKind::SortingGroup => MAX_SORTING_GROUPS,
            EffectKind::SpriteRenderer => MAX_SPRITE_RENDERERS,
            EffectKind::StreamingController => MAX_STREAMING_CONTROLLERS,
            EffectKind::DecalProjector => MAX_DECAL_PROJECTORS,
            EffectKind::CanvasRenderer => MAX_CANVAS_RENDERERS,
            EffectKind::TextMesh => MAX_TEXT_MESHES,
        }
    }
}

/// Different images of a scene's sprites, tiles, decals, projectors,
/// billboards, sprite shapes and skies.
pub const MAX_EFFECT_IMAGES: usize = 256;
pub const MAX_TILEMAPS: usize = 64;
pub const MAX_TILES: usize = 65_536;
pub const MAX_PALETTE: usize = 256;
pub const MAX_VIDEO_PLAYERS: usize = 8;
pub const MAX_DIRECTORS: usize = 32;
pub const MAX_UI_DOCUMENTS: usize = 16;
pub const MAX_FLARE_LAYERS: usize = 64;
pub const MAX_LOD_GROUPS: usize = 1024;
pub const MAX_LIGHT_ANCHORS: usize = 256;
pub const MAX_LIGHT_PROBE_GROUPS: usize = 64;
pub const MAX_PROXY_VOLUMES: usize = 64;
pub const MAX_OCCLUSION_AREAS: usize = 256;
pub const MAX_OCCLUSION_PORTALS: usize = 1024;
pub const MAX_REFLECTION_PROBES: usize = 64;
pub const MAX_SKYBOXES: usize = 64;
pub const MAX_SORTING_GROUPS: usize = 1024;
pub const MAX_SPRITE_RENDERERS: usize = 4096;
pub const MAX_STREAMING_CONTROLLERS: usize = 64;
pub const MAX_DECAL_PROJECTORS: usize = 256;
pub const MAX_CANVAS_RENDERERS: usize = 4096;
pub const MAX_TEXT_MESHES: usize = 1024;
/// Longest text of a Text Mesh, in bytes.
pub const MAX_TEXT_MESH_LENGTH: usize = 4096;
pub const MAX_TRACKS: usize = 32;
pub const MAX_TRACK_CLIPS: usize = 64;

/// One tile of a Tilemap's palette: an image, or one cell of an image cut
/// into `columns` × `rows` (a tile sheet), tinted by `color`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TileSettings {
    pub image: String,
    pub columns: u32,
    pub rows: u32,
    pub index: u32,
    pub color: [f32; 4],
}

impl Default for TileSettings {
    fn default() -> Self {
        Self {
            image: String::new(),
            columns: 1,
            rows: 1,
            index: 0,
            color: [1.0; 4],
        }
    }
}

impl TileSettings {
    /// UV corners (min, max) of the tile's cell in its image.
    pub fn uv(&self) -> ([f32; 2], [f32; 2]) {
        let (columns, rows) = (self.columns.max(1), self.rows.max(1));
        let index = self.index.min(columns * rows - 1);
        let (column, row) = (index % columns, index / columns);
        let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
        (
            [column as f32 * w, row as f32 * h],
            [(column + 1) as f32 * w, (row + 1) as f32 * h],
        )
    }
}

/// Unity's Tilemap: tiles on the cells of the parent Grid (or a 1 m grid
/// in the object's own space without one), drawn by a Tilemap Renderer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TilemapSettings {
    /// The tiles the map can use.
    pub palette: Vec<TileSettings>,
    /// Painted cells: [x, y, palette index].
    pub tiles: Vec<[i32; 3]>,
    /// Tint of the whole map.
    pub color: [f32; 4],
    /// Where a tile sits in its cell (0.5, 0.5: centred).
    pub anchor: [f32; 2],
    /// The palette tile the brush paints with.
    pub brush: u32,
}

impl Default for TilemapSettings {
    fn default() -> Self {
        Self {
            palette: Vec::new(),
            tiles: Vec::new(),
            color: [1.0; 4],
            anchor: [0.5, 0.5],
            brush: 0,
        }
    }
}

impl TilemapSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.palette.len() <= MAX_PALETTE
                && self.tiles.len() <= MAX_TILES
                && self.palette.iter().all(|tile| {
                    tile.image.len() <= 1024
                        && (1..=256).contains(&tile.columns)
                        && (1..=256).contains(&tile.rows)
                        && tile.index < tile.columns * tile.rows
                        && color_ok(&tile.color)
                })
                && self.tiles.iter().all(|[x, y, tile]| {
                    x.abs() <= 100_000
                        && y.abs() <= 100_000
                        && (0..MAX_PALETTE as i32).contains(tile)
                })
                && color_ok(&self.color)
                && self.anchor.iter().all(|v| (0.0..=1.0).contains(v)),
            "Tilemap",
        )
    }

    /// The palette tile at a cell.
    pub fn tile_at(&self, x: i32, y: i32) -> Option<u32> {
        self.tiles
            .iter()
            .find(|cell| cell[0] == x && cell[1] == y)
            .map(|cell| cell[2] as u32)
    }

    /// Paint (`Some`) or erase (`None`) a cell; true when it changed.
    pub fn paint(&mut self, x: i32, y: i32, tile: Option<u32>) -> bool {
        let position = self
            .tiles
            .iter()
            .position(|cell| cell[0] == x && cell[1] == y);
        match (position, tile) {
            (Some(index), Some(tile)) if self.tiles[index][2] == tile as i32 => false,
            (Some(index), Some(tile)) => {
                self.tiles[index][2] = tile as i32;
                true
            }
            (Some(index), None) => {
                self.tiles.remove(index);
                true
            }
            (None, Some(tile)) if self.tiles.len() < MAX_TILES => {
                self.tiles.push([x, y, tile as i32]);
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilemapMode {
    #[default]
    Chunk,
    Individual,
}

/// Unity's Tilemap Renderer: draws its object's Tilemap.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TilemapRendererSettings {
    pub mode: TilemapMode,
    /// Higher orders draw over lower ones.
    pub order_in_layer: i32,
    pub mask_interaction: MaskInteraction,
}

impl Default for TilemapRendererSettings {
    fn default() -> Self {
        Self {
            mode: TilemapMode::Chunk,
            order_in_layer: 0,
            mask_interaction: MaskInteraction::None,
        }
    }
}

impl TilemapRendererSettings {
    pub fn validate(&self) -> Result<()> {
        check(self.order_in_layer.abs() <= 32_767, "Tilemap Renderer")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoRenderMode {
    /// On the object's own mesh, in place of its base color texture.
    #[default]
    MaterialOverride,
    /// Behind everything, filling the camera's view.
    CameraFarPlane,
    /// In front of the scene, filling the camera's view.
    CameraNearPlane,
    /// Decoded for scripts only (time and state), not drawn.
    ApiOnly,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoAspect {
    Stretch,
    #[default]
    FitInside,
    FitOutside,
}

/// Unity's Video Player: a Motion-JPEG `.avi` or an animated `.gif`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VideoSettings {
    pub clip: String,
    pub play_on_awake: bool,
    pub looping: bool,
    pub playback_speed: f32,
    pub render_mode: VideoRenderMode,
    pub aspect: VideoAspect,
    /// Opacity on the camera planes.
    pub alpha: f32,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            clip: String::new(),
            play_on_awake: true,
            looping: true,
            playback_speed: 1.0,
            render_mode: VideoRenderMode::MaterialOverride,
            aspect: VideoAspect::FitInside,
            alpha: 1.0,
        }
    }
}

impl VideoSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.clip.len() <= 1024
                && (0.0..=10.0).contains(&self.playback_speed)
                && (0.0..=1.0).contains(&self.alpha),
            "Video Player",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectorWrap {
    /// Stay on the last frame.
    Hold,
    /// Start over.
    Loop,
    /// Stop and let go of the bound objects.
    #[default]
    None,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// The bound object is shown only during the track's clips.
    #[default]
    Activation,
    /// The bound object's Animator plays the named clip.
    Animation,
    /// The bound object's Audio Source plays during each clip.
    Audio,
    /// `on_signal(ctx, name)` is called on the director's scripts at each
    /// marker.
    Signal,
}

/// One clip (or signal marker) on a timeline track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimelineClip {
    /// Seconds from the timeline's start.
    pub start: f32,
    /// Seconds (signals ignore it).
    pub duration: f32,
    /// An animation clip's name (Animation tracks) or the signal's name.
    pub name: String,
}

impl Default for TimelineClip {
    fn default() -> Self {
        Self {
            start: 0.0,
            duration: 1.0,
            name: String::new(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimelineTrack {
    pub kind: TrackKind,
    pub name: String,
    /// The bound object (signals go to the director itself).
    pub target: Option<u32>,
    pub muted: bool,
    pub clips: Vec<TimelineClip>,
}

/// Unity's Playable Director with its Timeline: tracks of clips over time
/// that show and hide objects, play animation and sound and send signals.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DirectorSettings {
    pub play_on_awake: bool,
    pub wrap: DirectorWrap,
    pub initial_time: f32,
    pub tracks: Vec<TimelineTrack>,
}

impl Default for DirectorSettings {
    fn default() -> Self {
        Self {
            play_on_awake: true,
            wrap: DirectorWrap::None,
            initial_time: 0.0,
            tracks: Vec::new(),
        }
    }
}

impl DirectorSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.tracks.len() <= MAX_TRACKS
                && (0.0..=3600.0).contains(&self.initial_time)
                && self.tracks.iter().all(|track| {
                    track.name.chars().count() <= 64
                        && track.clips.len() <= MAX_TRACK_CLIPS
                        && track.clips.iter().all(|clip| {
                            (0.0..=3600.0).contains(&clip.start)
                                && (0.0..=3600.0).contains(&clip.duration)
                                && clip.name.chars().count() <= 128
                        })
                }),
            "Playable Director",
        )
    }

    /// The timeline's length: the end of its last clip.
    pub fn duration(&self) -> f32 {
        self.tracks
            .iter()
            .flat_map(|track| &track.clips)
            .map(|clip| clip.start + clip.duration)
            .fold(0.0, f32::max)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelScale {
    /// Pixels as authored.
    ConstantPixelSize,
    /// Scaled with the screen against the reference resolution.
    #[default]
    ScaleWithScreenSize,
}

/// Unity's UI Document: a UXML layout (with USS styles) drawn over the
/// game view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiDocumentSettings {
    /// A `.uxml` file under the asset root.
    pub source: String,
    /// Documents with a higher order draw on top.
    pub sort_order: i32,
    pub scale_mode: PanelScale,
    pub reference_resolution: [u32; 2],
    /// Extra scale (Constant Pixel Size).
    pub scale: f32,
}

impl Default for UiDocumentSettings {
    fn default() -> Self {
        Self {
            source: String::new(),
            sort_order: 0,
            scale_mode: PanelScale::ScaleWithScreenSize,
            reference_resolution: [1280, 720],
            scale: 1.0,
        }
    }
}

impl UiDocumentSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.source.len() <= 1024
                && (self.source.is_empty() || self.source.to_ascii_lowercase().ends_with(".uxml"))
                && self.sort_order.abs() <= 32_767
                && self
                    .reference_resolution
                    .iter()
                    .all(|v| (1..=16_384).contains(v))
                && (0.05..=20.0).contains(&self.scale),
            "UI Document",
        )
    }
}

// ------------------------------------------------------------ Rendering

/// Unity's Flare Layer: on a camera, that camera shows Lens Flares. While
/// no camera has one, every camera shows them (older scenes).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FlareLayerSettings {}

impl FlareLayerSettings {
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

/// One level of detail: shown while the group's height on screen (0..1
/// of the view) is at least `height` (and below the previous level's).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LodLevel {
    pub height: f32,
    /// Objects drawn at this level.
    pub renderers: Vec<u32>,
}

/// Unity's LOD Group: renderers swapped by how large the group appears;
/// below the last level everything is culled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LodGroupSettings {
    /// World size of the group (its largest extent).
    pub size: f32,
    pub levels: Vec<LodLevel>,
}

impl Default for LodGroupSettings {
    fn default() -> Self {
        Self {
            size: 1.0,
            levels: vec![
                LodLevel {
                    height: 0.6,
                    renderers: Vec::new(),
                },
                LodLevel {
                    height: 0.3,
                    renderers: Vec::new(),
                },
                LodLevel {
                    height: 0.1,
                    renderers: Vec::new(),
                },
            ],
        }
    }
}

impl LodGroupSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.001..=100_000.0).contains(&self.size)
                && (1..=8).contains(&self.levels.len())
                && self.levels.iter().all(|level| {
                    (0.0..=1.0).contains(&level.height) && level.renderers.len() <= 256
                })
                && self
                    .levels
                    .windows(2)
                    .all(|pair| pair[1].height < pair[0].height),
            "LOD Group",
        )
    }

    /// The level shown at a relative screen height (None: culled).
    pub fn level(&self, relative: f32) -> Option<usize> {
        self.levels
            .iter()
            .position(|level| relative >= level.height)
    }

    /// Height of the group on screen relative to the view's height.
    pub fn relative_height(&self, distance: f32, fov_degrees: f32, scale: f32) -> f32 {
        let half = (fov_degrees.to_radians() * 0.5).tan().max(1e-4);
        self.size * scale / (2.0 * distance.max(1e-3) * half)
    }
}

/// Unity's Light Anchor: places its light around a target by orbit
/// angles and distance, facing it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightAnchorSettings {
    /// The object aimed at (None: the world origin).
    pub target: Option<u32>,
    /// Degrees around the vertical axis.
    pub yaw: f32,
    /// Degrees above the horizon.
    pub pitch: f32,
    /// Degrees around the light's own axis.
    pub roll: f32,
    pub distance: f32,
}

impl Default for LightAnchorSettings {
    fn default() -> Self {
        Self {
            target: None,
            yaw: 0.0,
            pitch: 30.0,
            roll: 0.0,
            distance: 5.0,
        }
    }
}

impl LightAnchorSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (-360.0..=360.0).contains(&self.yaw)
                && (-90.0..=90.0).contains(&self.pitch)
                && (-360.0..=360.0).contains(&self.roll)
                && (0.01..=100_000.0).contains(&self.distance),
            "Light Anchor",
        )
    }

    /// The light's world position and rotation around `target` (its -Z,
    /// the way lights shine, points at the target).
    pub fn pose(&self, target: Vec3) -> (Vec3, glam::Quat) {
        let rotation = glam::Quat::from_euler(
            glam::EulerRot::YXZ,
            self.yaw.to_radians(),
            -self.pitch.to_radians(),
            self.roll.to_radians(),
        );
        (target + rotation * Vec3::Z * self.distance, rotation)
    }
}

/// Unity's Light Probe Group: probe positions (object space) where baked
/// lighting would be sampled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightProbeGroupSettings {
    pub probes: Vec<[f32; 3]>,
}

impl Default for LightProbeGroupSettings {
    fn default() -> Self {
        // Unity starts with a cube of eight probes.
        let probes = (0..8)
            .map(|i| {
                [
                    if i & 1 == 0 { -0.5 } else { 0.5 },
                    if i & 2 == 0 { -0.5 } else { 0.5 },
                    if i & 4 == 0 { -0.5 } else { 0.5 },
                ]
            })
            .collect();
        Self { probes }
    }
}

impl LightProbeGroupSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.probes.len() <= 4096
                && self
                    .probes
                    .iter()
                    .all(|probe| finite(probe) && probe.iter().all(|v| v.abs() <= 100_000.0)),
            "Light Probe Group",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyBounds {
    #[default]
    AutomaticLocal,
    AutomaticWorld,
    Custom,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyRefresh {
    #[default]
    Automatic,
    EveryFrame,
    ViaScripting,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyQuality {
    #[default]
    Normal,
    Low,
}

/// Unity's Light Probe Proxy Volume: a 3D grid of interpolated probes
/// for large objects.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightProbeProxyVolumeSettings {
    pub bounding_box: ProxyBounds,
    /// Custom box (object space).
    pub size: [f32; 3],
    pub origin: [f32; 3],
    /// Probes along each axis (1..32).
    pub resolution: [u32; 3],
    pub refresh: ProxyRefresh,
    pub quality: ProxyQuality,
}

impl Default for LightProbeProxyVolumeSettings {
    fn default() -> Self {
        Self {
            bounding_box: ProxyBounds::AutomaticLocal,
            size: [1.0; 3],
            origin: [0.0; 3],
            resolution: [4, 4, 4],
            refresh: ProxyRefresh::Automatic,
            quality: ProxyQuality::Normal,
        }
    }
}

impl LightProbeProxyVolumeSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.size.iter().all(|v| (0.001..=100_000.0).contains(v))
                && finite(&self.origin)
                && self.origin.iter().all(|v| v.abs() <= 100_000.0)
                && self.resolution.iter().all(|v| (1..=32).contains(v)),
            "Light Probe Proxy Volume",
        )
    }
}

/// Unity's Occlusion Area: a box of the scene for occlusion culling data.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OcclusionAreaSettings {
    pub size: [f32; 3],
    pub center: [f32; 3],
    /// The camera can be inside it.
    pub view_volume: bool,
}

impl Default for OcclusionAreaSettings {
    fn default() -> Self {
        Self {
            size: [1.0; 3],
            center: [0.0; 3],
            view_volume: true,
        }
    }
}

impl OcclusionAreaSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.size.iter().all(|v| (0.001..=100_000.0).contains(v))
                && finite(&self.center)
                && self.center.iter().all(|v| v.abs() <= 100_000.0),
            "Occlusion Area",
        )
    }
}

/// Unity's Occlusion Portal: an opening (a door) that can be closed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OcclusionPortalSettings {
    pub open: bool,
}

impl Default for OcclusionPortalSettings {
    fn default() -> Self {
        Self { open: true }
    }
}

impl OcclusionPortalSettings {
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeMode {
    #[default]
    Baked,
    Custom,
    Realtime,
}

/// Unity's Reflection Probe: a box whose surroundings reflect in shiny
/// surfaces inside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReflectionProbeSettings {
    pub mode: ProbeMode,
    pub importance: i32,
    pub intensity: f32,
    pub box_projection: bool,
    pub blend_distance: f32,
    pub size: [f32; 3],
    pub offset: [f32; 3],
    /// Cubemap side in pixels (16..2048, a power of two).
    pub resolution: u32,
    pub hdr: bool,
    pub shadow_distance: f32,
    pub near: f32,
    pub far: f32,
    /// The image of a Custom probe.
    pub custom: String,
}

impl Default for ReflectionProbeSettings {
    fn default() -> Self {
        Self {
            mode: ProbeMode::Baked,
            importance: 1,
            intensity: 1.0,
            box_projection: false,
            blend_distance: 1.0,
            size: [10.0; 3],
            offset: [0.0; 3],
            resolution: 128,
            hdr: true,
            shadow_distance: 100.0,
            near: 0.3,
            far: 1000.0,
            custom: String::new(),
        }
    }
}

impl ReflectionProbeSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0..=10_000).contains(&self.importance)
                && (0.0..=8.0).contains(&self.intensity)
                && (0.0..=1000.0).contains(&self.blend_distance)
                && self.size.iter().all(|v| (0.001..=100_000.0).contains(v))
                && finite(&self.offset)
                && self.offset.iter().all(|v| v.abs() <= 100_000.0)
                && self.resolution.is_power_of_two()
                && (16..=2048).contains(&self.resolution)
                && (0.0..=100_000.0).contains(&self.shadow_distance)
                && (0.01..=100_000.0).contains(&self.near)
                && self.far > self.near
                && self.far <= 100_000.0
                && self.custom.len() <= 1024,
            "Reflection Probe",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyMode {
    /// Top, horizon and ground colours blended by height.
    #[default]
    Gradient,
    /// An equirectangular (360° × 180°) image.
    Panorama,
}

/// Unity's Skybox component: the sky a camera draws behind the scene
/// (its Clear Flags set to Skybox).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkyboxSettings {
    pub mode: SkyMode,
    pub top: [f32; 3],
    pub horizon: [f32; 3],
    pub bottom: [f32; 3],
    pub image: String,
    pub tint: [f32; 3],
    pub exposure: f32,
    /// Degrees around the vertical axis.
    pub rotation: f32,
}

impl Default for SkyboxSettings {
    fn default() -> Self {
        Self {
            mode: SkyMode::Gradient,
            top: [0.22, 0.42, 0.78],
            horizon: [0.72, 0.8, 0.88],
            bottom: [0.32, 0.3, 0.28],
            image: String::new(),
            tint: [1.0; 3],
            exposure: 1.0,
            rotation: 0.0,
        }
    }
}

impl SkyboxSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.top)
                && color_ok(&self.horizon)
                && color_ok(&self.bottom)
                && color_ok(&self.tint)
                && (0.0..=8.0).contains(&self.exposure)
                && (-360.0..=360.0).contains(&self.rotation)
                && self.image.len() <= 1024,
            "Skybox",
        )
    }
}

/// Unity's Sorting Group: the 2D renderers of the object and its children
/// sort together by the group's order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SortingGroupSettings {
    pub order_in_layer: i32,
    /// Ignore enclosing groups.
    pub sort_at_root: bool,
}

impl SortingGroupSettings {
    pub fn validate(&self) -> Result<()> {
        check(self.order_in_layer.abs() <= 32_767, "Sorting Group")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpriteDrawMode {
    /// The image once, sized by its pixels (or `size`).
    #[default]
    Simple,
    /// The image repeated over `size`.
    Tiled,
}

/// Unity's Sprite Renderer: an image drawn on a quad in the object's XY
/// plane, unlit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteRendererSettings {
    pub image: String,
    pub color: [f32; 4],
    pub flip: [bool; 2],
    pub draw_mode: SpriteDrawMode,
    /// World size; zero: the image's own (pixels over pixels per unit).
    pub size: [f32; 2],
    pub pixels_per_unit: f32,
    /// Pivot within the sprite, 0..1 (0.5: the centre).
    pub pivot: [f32; 2],
    pub order_in_layer: i32,
    pub mask_interaction: MaskInteraction,
}

impl Default for SpriteRendererSettings {
    fn default() -> Self {
        Self {
            image: String::new(),
            color: [1.0; 4],
            flip: [false; 2],
            draw_mode: SpriteDrawMode::Simple,
            size: [0.0, 0.0],
            pixels_per_unit: 100.0,
            pivot: [0.5, 0.5],
            order_in_layer: 0,
            mask_interaction: MaskInteraction::None,
        }
    }
}

impl SpriteRendererSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color)
                && self.size.iter().all(|v| (0.0..=100_000.0).contains(v))
                && (0.01..=100_000.0).contains(&self.pixels_per_unit)
                && self.pivot.iter().all(|v| (0.0..=1.0).contains(v))
                && self.order_in_layer.abs() <= 32_767
                && self.image.len() <= 1024,
            "Sprite Renderer",
        )
    }
}

/// Unity's Streaming Controller: texture mip streaming hints of a camera.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StreamingControllerSettings {
    /// Mip map bias (-3..3).
    pub mip_bias: f32,
    /// Load textures for this camera before it is enabled.
    pub preload: bool,
}

impl StreamingControllerSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (-3.0..=3.0).contains(&self.mip_bias),
            "Streaming Controller",
        )
    }
}

/// URP's Decal Projector: an image projected along the object's -Z axis
/// onto surfaces inside its box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DecalProjectorSettings {
    pub image: String,
    pub color: [f32; 4],
    /// Width, height and projection depth.
    pub size: [f32; 3],
    /// The box's offset from the object (object space).
    pub pivot: [f32; 3],
    pub tiling: [f32; 2],
    pub offset: [f32; 2],
    pub opacity: f32,
    /// Not drawn farther than this from the camera.
    pub draw_distance: f32,
}

impl Default for DecalProjectorSettings {
    fn default() -> Self {
        Self {
            image: String::new(),
            color: [1.0; 4],
            size: [1.0, 1.0, 1.0],
            pivot: [0.0, 0.0, 0.5],
            tiling: [1.0, 1.0],
            offset: [0.0, 0.0],
            opacity: 1.0,
            draw_distance: 1000.0,
        }
    }
}

impl DecalProjectorSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color)
                && self.size.iter().all(|v| (0.001..=100_000.0).contains(v))
                && finite(&self.pivot)
                && self.pivot.iter().all(|v| v.abs() <= 100_000.0)
                && self.tiling.iter().all(|v| (0.01..=1000.0).contains(v))
                && self.offset.iter().all(|v| (-1000.0..=1000.0).contains(v))
                && (0.0..=1.0).contains(&self.opacity)
                && (0.0..=100_000.0).contains(&self.draw_distance)
                && self.image.len() <= 1024,
            "Decal Projector",
        )
    }
}

/// Unity's Canvas Renderer: draws a UI element of a Canvas.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasRendererSettings {
    /// Skip elements whose colour is fully transparent.
    pub cull_transparent_mesh: bool,
}

impl CanvasRendererSettings {
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

/// Unity's Text Mesh: a text in the scene on the object's XY plane, unlit,
/// without a Canvas. Lines break at line feeds only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextMeshSettings {
    pub text: String,
    /// A `.ttf` or `.otf` file of the project; empty: the bundled font.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
    /// Height of a line in the object's units.
    pub size: f32,
    pub color: [f32; 4],
    /// The point of the text that is at the object.
    pub alignment: crate::ui_widgets::TextAnchor,
    pub line_spacing: f32,
    /// Among the other 2D objects; lower ones are drawn first.
    pub order_in_layer: i32,
}

impl Default for TextMeshSettings {
    fn default() -> Self {
        Self {
            text: "New Text".into(),
            font: String::new(),
            size: 0.5,
            color: [1.0; 4],
            alignment: crate::ui_widgets::TextAnchor::MiddleCenter,
            line_spacing: 1.0,
            order_in_layer: 0,
        }
    }
}

impl TextMeshSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.text.len() <= MAX_TEXT_MESH_LENGTH
                && (0.01..=1000.0).contains(&self.size)
                && color_ok(&self.color)
                && (0.1..=10.0).contains(&self.line_spacing)
                && self.order_in_layer.abs() <= 32_767,
            "Text Mesh",
        )
    }
}

/// Is a path a video clip the Video Player reads?
pub fn is_video(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".avi") || lower.ends_with(".gif")
}

/// Effect components by object id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EffectComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub halos: BTreeMap<u32, HaloSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub lens_flares: BTreeMap<u32, LensFlareSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub lines: BTreeMap<u32, LineSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub trails: BTreeMap<u32, TrailSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projectors: BTreeMap<u32, ProjectorSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub visual_effects: BTreeMap<u32, VisualEffectSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub billboards: BTreeMap<u32, BillboardSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sprite_shapes: BTreeMap<u32, SpriteShapeSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sprite_masks: BTreeMap<u32, SpriteMaskSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub force_fields: BTreeMap<u32, ForceFieldSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub wind_zones: BTreeMap<u32, WindZoneSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub grids: BTreeMap<u32, GridSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub volumes: BTreeMap<u32, VolumeSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub terrains: BTreeMap<u32, TerrainSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tilemaps: BTreeMap<u32, TilemapSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tilemap_renderers: BTreeMap<u32, TilemapRendererSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub video_players: BTreeMap<u32, VideoSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub directors: BTreeMap<u32, DirectorSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub ui_documents: BTreeMap<u32, UiDocumentSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub flare_layers: BTreeMap<u32, FlareLayerSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub lod_groups: BTreeMap<u32, LodGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub light_anchors: BTreeMap<u32, LightAnchorSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub light_probe_groups: BTreeMap<u32, LightProbeGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub light_probe_proxy_volumes: BTreeMap<u32, LightProbeProxyVolumeSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub occlusion_areas: BTreeMap<u32, OcclusionAreaSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub occlusion_portals: BTreeMap<u32, OcclusionPortalSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reflection_probes: BTreeMap<u32, ReflectionProbeSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub skyboxes: BTreeMap<u32, SkyboxSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sorting_groups: BTreeMap<u32, SortingGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sprite_renderers: BTreeMap<u32, SpriteRendererSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub streaming_controllers: BTreeMap<u32, StreamingControllerSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub decal_projectors: BTreeMap<u32, DecalProjectorSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub canvas_renderers: BTreeMap<u32, CanvasRendererSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub text_meshes: BTreeMap<u32, TextMeshSettings>,
}

macro_rules! each_kind {
    ($self:ident, $map:ident => $body:expr) => {{
        {
            let $map = &$self.halos;
            $body
        }
        {
            let $map = &$self.lens_flares;
            $body
        }
        {
            let $map = &$self.lines;
            $body
        }
        {
            let $map = &$self.trails;
            $body
        }
        {
            let $map = &$self.projectors;
            $body
        }
        {
            let $map = &$self.visual_effects;
            $body
        }
        {
            let $map = &$self.billboards;
            $body
        }
        {
            let $map = &$self.sprite_shapes;
            $body
        }
        {
            let $map = &$self.sprite_masks;
            $body
        }
        {
            let $map = &$self.force_fields;
            $body
        }
        {
            let $map = &$self.wind_zones;
            $body
        }
        {
            let $map = &$self.grids;
            $body
        }
        {
            let $map = &$self.volumes;
            $body
        }
        {
            let $map = &$self.terrains;
            $body
        }
        {
            let $map = &$self.tilemaps;
            $body
        }
        {
            let $map = &$self.tilemap_renderers;
            $body
        }
        {
            let $map = &$self.video_players;
            $body
        }
        {
            let $map = &$self.directors;
            $body
        }
        {
            let $map = &$self.ui_documents;
            $body
        }
        {
            let $map = &$self.flare_layers;
            $body
        }
        {
            let $map = &$self.lod_groups;
            $body
        }
        {
            let $map = &$self.light_anchors;
            $body
        }
        {
            let $map = &$self.light_probe_groups;
            $body
        }
        {
            let $map = &$self.light_probe_proxy_volumes;
            $body
        }
        {
            let $map = &$self.occlusion_areas;
            $body
        }
        {
            let $map = &$self.occlusion_portals;
            $body
        }
        {
            let $map = &$self.reflection_probes;
            $body
        }
        {
            let $map = &$self.skyboxes;
            $body
        }
        {
            let $map = &$self.sorting_groups;
            $body
        }
        {
            let $map = &$self.sprite_renderers;
            $body
        }
        {
            let $map = &$self.streaming_controllers;
            $body
        }
        {
            let $map = &$self.decal_projectors;
            $body
        }
        {
            let $map = &$self.canvas_renderers;
            $body
        }
        {
            let $map = &$self.text_meshes;
            $body
        }
    }};
}

impl EffectComponents {
    pub fn is_empty(&self) -> bool {
        let mut empty = true;
        each_kind!(self, map => empty &= map.is_empty());
        empty
    }

    /// Every object id with at least one effect.
    pub fn objects(&self) -> std::collections::BTreeSet<u32> {
        let mut ids = std::collections::BTreeSet::new();
        each_kind!(self, map => ids.extend(map.keys().copied()));
        ids
    }

    /// Those of the scene, without prepared copies.
    fn count(&self, kind: EffectKind) -> usize {
        use crate::limits::of_the_scene;
        match kind {
            EffectKind::Halo => of_the_scene(self.halos.keys()),
            EffectKind::LensFlare => of_the_scene(self.lens_flares.keys()),
            EffectKind::Line => of_the_scene(self.lines.keys()),
            EffectKind::Trail => of_the_scene(self.trails.keys()),
            EffectKind::Projector => of_the_scene(self.projectors.keys()),
            EffectKind::VisualEffect => of_the_scene(self.visual_effects.keys()),
            EffectKind::Billboard => of_the_scene(self.billboards.keys()),
            EffectKind::SpriteShape => of_the_scene(self.sprite_shapes.keys()),
            EffectKind::SpriteMask => of_the_scene(self.sprite_masks.keys()),
            EffectKind::ForceField => of_the_scene(self.force_fields.keys()),
            EffectKind::WindZone => of_the_scene(self.wind_zones.keys()),
            EffectKind::Grid => of_the_scene(self.grids.keys()),
            EffectKind::Volume => of_the_scene(self.volumes.keys()),
            EffectKind::Terrain => of_the_scene(self.terrains.keys()),
            EffectKind::Tilemap => of_the_scene(self.tilemaps.keys()),
            EffectKind::TilemapRenderer => of_the_scene(self.tilemap_renderers.keys()),
            EffectKind::Video => of_the_scene(self.video_players.keys()),
            EffectKind::Director => of_the_scene(self.directors.keys()),
            EffectKind::UiDocument => of_the_scene(self.ui_documents.keys()),
            EffectKind::FlareLayer => of_the_scene(self.flare_layers.keys()),
            EffectKind::LodGroup => of_the_scene(self.lod_groups.keys()),
            EffectKind::LightAnchor => of_the_scene(self.light_anchors.keys()),
            EffectKind::LightProbeGroup => of_the_scene(self.light_probe_groups.keys()),
            EffectKind::LightProbeProxyVolume => {
                of_the_scene(self.light_probe_proxy_volumes.keys())
            }
            EffectKind::OcclusionArea => of_the_scene(self.occlusion_areas.keys()),
            EffectKind::OcclusionPortal => of_the_scene(self.occlusion_portals.keys()),
            EffectKind::ReflectionProbe => of_the_scene(self.reflection_probes.keys()),
            EffectKind::Skybox => of_the_scene(self.skyboxes.keys()),
            EffectKind::SortingGroup => of_the_scene(self.sorting_groups.keys()),
            EffectKind::SpriteRenderer => of_the_scene(self.sprite_renderers.keys()),
            EffectKind::StreamingController => of_the_scene(self.streaming_controllers.keys()),
            EffectKind::DecalProjector => of_the_scene(self.decal_projectors.keys()),
            EffectKind::CanvasRenderer => of_the_scene(self.canvas_renderers.keys()),
            EffectKind::TextMesh => of_the_scene(self.text_meshes.keys()),
        }
    }

    pub fn has(&self, id: u32, kind: EffectKind) -> bool {
        match kind {
            EffectKind::Halo => self.halos.contains_key(&id),
            EffectKind::LensFlare => self.lens_flares.contains_key(&id),
            EffectKind::Line => self.lines.contains_key(&id),
            EffectKind::Trail => self.trails.contains_key(&id),
            EffectKind::Projector => self.projectors.contains_key(&id),
            EffectKind::VisualEffect => self.visual_effects.contains_key(&id),
            EffectKind::Billboard => self.billboards.contains_key(&id),
            EffectKind::SpriteShape => self.sprite_shapes.contains_key(&id),
            EffectKind::SpriteMask => self.sprite_masks.contains_key(&id),
            EffectKind::ForceField => self.force_fields.contains_key(&id),
            EffectKind::WindZone => self.wind_zones.contains_key(&id),
            EffectKind::Grid => self.grids.contains_key(&id),
            EffectKind::Volume => self.volumes.contains_key(&id),
            EffectKind::Terrain => self.terrains.contains_key(&id),
            EffectKind::Tilemap => self.tilemaps.contains_key(&id),
            EffectKind::TilemapRenderer => self.tilemap_renderers.contains_key(&id),
            EffectKind::Video => self.video_players.contains_key(&id),
            EffectKind::Director => self.directors.contains_key(&id),
            EffectKind::UiDocument => self.ui_documents.contains_key(&id),
            EffectKind::FlareLayer => self.flare_layers.contains_key(&id),
            EffectKind::LodGroup => self.lod_groups.contains_key(&id),
            EffectKind::LightAnchor => self.light_anchors.contains_key(&id),
            EffectKind::LightProbeGroup => self.light_probe_groups.contains_key(&id),
            EffectKind::LightProbeProxyVolume => self.light_probe_proxy_volumes.contains_key(&id),
            EffectKind::OcclusionArea => self.occlusion_areas.contains_key(&id),
            EffectKind::OcclusionPortal => self.occlusion_portals.contains_key(&id),
            EffectKind::ReflectionProbe => self.reflection_probes.contains_key(&id),
            EffectKind::Skybox => self.skyboxes.contains_key(&id),
            EffectKind::SortingGroup => self.sorting_groups.contains_key(&id),
            EffectKind::SpriteRenderer => self.sprite_renderers.contains_key(&id),
            EffectKind::StreamingController => self.streaming_controllers.contains_key(&id),
            EffectKind::DecalProjector => self.decal_projectors.contains_key(&id),
            EffectKind::CanvasRenderer => self.canvas_renderers.contains_key(&id),
            EffectKind::TextMesh => self.text_meshes.contains_key(&id),
        }
    }

    /// The kinds an object has.
    pub fn kinds(&self, id: u32) -> Vec<EffectKind> {
        EffectKind::ALL
            .into_iter()
            .filter(|&kind| self.has(id, kind))
            .collect()
    }

    /// A component's settings as JSON (authoring commands only).
    pub fn get(&self, id: u32, kind: EffectKind) -> Option<Value> {
        fn json<T: Serialize>(value: Option<&T>) -> Option<Value> {
            value.and_then(|value| serde_json::to_value(value).ok())
        }
        match kind {
            EffectKind::Halo => json(self.halos.get(&id)),
            EffectKind::LensFlare => json(self.lens_flares.get(&id)),
            EffectKind::Line => json(self.lines.get(&id)),
            EffectKind::Trail => json(self.trails.get(&id)),
            EffectKind::Projector => json(self.projectors.get(&id)),
            EffectKind::VisualEffect => json(self.visual_effects.get(&id)),
            EffectKind::Billboard => json(self.billboards.get(&id)),
            EffectKind::SpriteShape => json(self.sprite_shapes.get(&id)),
            EffectKind::SpriteMask => json(self.sprite_masks.get(&id)),
            EffectKind::ForceField => json(self.force_fields.get(&id)),
            EffectKind::WindZone => json(self.wind_zones.get(&id)),
            EffectKind::Grid => json(self.grids.get(&id)),
            EffectKind::Volume => json(self.volumes.get(&id)),
            EffectKind::Terrain => json(self.terrains.get(&id)),
            EffectKind::Tilemap => json(self.tilemaps.get(&id)),
            EffectKind::TilemapRenderer => json(self.tilemap_renderers.get(&id)),
            EffectKind::Video => json(self.video_players.get(&id)),
            EffectKind::Director => json(self.directors.get(&id)),
            EffectKind::UiDocument => json(self.ui_documents.get(&id)),
            EffectKind::FlareLayer => json(self.flare_layers.get(&id)),
            EffectKind::LodGroup => json(self.lod_groups.get(&id)),
            EffectKind::LightAnchor => json(self.light_anchors.get(&id)),
            EffectKind::LightProbeGroup => json(self.light_probe_groups.get(&id)),
            EffectKind::LightProbeProxyVolume => json(self.light_probe_proxy_volumes.get(&id)),
            EffectKind::OcclusionArea => json(self.occlusion_areas.get(&id)),
            EffectKind::OcclusionPortal => json(self.occlusion_portals.get(&id)),
            EffectKind::ReflectionProbe => json(self.reflection_probes.get(&id)),
            EffectKind::Skybox => json(self.skyboxes.get(&id)),
            EffectKind::SortingGroup => json(self.sorting_groups.get(&id)),
            EffectKind::SpriteRenderer => json(self.sprite_renderers.get(&id)),
            EffectKind::StreamingController => json(self.streaming_controllers.get(&id)),
            EffectKind::DecalProjector => json(self.decal_projectors.get(&id)),
            EffectKind::CanvasRenderer => json(self.canvas_renderers.get(&id)),
            EffectKind::TextMesh => json(self.text_meshes.get(&id)),
        }
    }

    /// Add or replace a component from JSON (`None`: the defaults), or
    /// remove it. Settings are validated.
    pub fn set(
        &mut self,
        id: u32,
        kind: EffectKind,
        settings: Option<Option<Value>>,
    ) -> Result<()> {
        fn parse<T: serde::de::DeserializeOwned + Default>(value: Option<Value>) -> Result<T> {
            match value {
                None => Ok(T::default()),
                Some(value) => {
                    serde_json::from_value(value).map_err(|error| Error(error.to_string()))
                }
            }
        }
        let Some(value) = settings else {
            let removed = match kind {
                EffectKind::Halo => self.halos.remove(&id).is_some(),
                EffectKind::LensFlare => self.lens_flares.remove(&id).is_some(),
                EffectKind::Line => self.lines.remove(&id).is_some(),
                EffectKind::Trail => self.trails.remove(&id).is_some(),
                EffectKind::Projector => self.projectors.remove(&id).is_some(),
                EffectKind::VisualEffect => self.visual_effects.remove(&id).is_some(),
                EffectKind::Billboard => self.billboards.remove(&id).is_some(),
                EffectKind::SpriteShape => self.sprite_shapes.remove(&id).is_some(),
                EffectKind::SpriteMask => self.sprite_masks.remove(&id).is_some(),
                EffectKind::ForceField => self.force_fields.remove(&id).is_some(),
                EffectKind::WindZone => self.wind_zones.remove(&id).is_some(),
                EffectKind::Grid => self.grids.remove(&id).is_some(),
                EffectKind::Volume => self.volumes.remove(&id).is_some(),
                EffectKind::Terrain => self.terrains.remove(&id).is_some(),
                EffectKind::Tilemap => self.tilemaps.remove(&id).is_some(),
                EffectKind::TilemapRenderer => self.tilemap_renderers.remove(&id).is_some(),
                EffectKind::Video => self.video_players.remove(&id).is_some(),
                EffectKind::Director => self.directors.remove(&id).is_some(),
                EffectKind::UiDocument => self.ui_documents.remove(&id).is_some(),
                EffectKind::FlareLayer => self.flare_layers.remove(&id).is_some(),
                EffectKind::LodGroup => self.lod_groups.remove(&id).is_some(),
                EffectKind::LightAnchor => self.light_anchors.remove(&id).is_some(),
                EffectKind::LightProbeGroup => self.light_probe_groups.remove(&id).is_some(),
                EffectKind::LightProbeProxyVolume => {
                    self.light_probe_proxy_volumes.remove(&id).is_some()
                }
                EffectKind::OcclusionArea => self.occlusion_areas.remove(&id).is_some(),
                EffectKind::OcclusionPortal => self.occlusion_portals.remove(&id).is_some(),
                EffectKind::ReflectionProbe => self.reflection_probes.remove(&id).is_some(),
                EffectKind::Skybox => self.skyboxes.remove(&id).is_some(),
                EffectKind::SortingGroup => self.sorting_groups.remove(&id).is_some(),
                EffectKind::SpriteRenderer => self.sprite_renderers.remove(&id).is_some(),
                EffectKind::StreamingController => self.streaming_controllers.remove(&id).is_some(),
                EffectKind::DecalProjector => self.decal_projectors.remove(&id).is_some(),
                EffectKind::CanvasRenderer => self.canvas_renderers.remove(&id).is_some(),
                EffectKind::TextMesh => self.text_meshes.remove(&id).is_some(),
            };
            return check(
                removed,
                &format!("removal: the object has no {}", kind.title()),
            );
        };
        match kind {
            EffectKind::Halo => {
                let settings: HaloSettings = parse(value)?;
                settings.validate()?;
                self.halos.insert(id, settings);
            }
            EffectKind::LensFlare => {
                let settings: LensFlareSettings = parse(value)?;
                settings.validate()?;
                self.lens_flares.insert(id, settings);
            }
            EffectKind::Line => {
                let settings: LineSettings = parse(value)?;
                settings.validate()?;
                self.lines.insert(id, settings);
            }
            EffectKind::Trail => {
                let settings: TrailSettings = parse(value)?;
                settings.validate()?;
                self.trails.insert(id, settings);
            }
            EffectKind::Projector => {
                let settings: ProjectorSettings = parse(value)?;
                settings.validate()?;
                self.projectors.insert(id, settings);
            }
            EffectKind::VisualEffect => {
                let settings: VisualEffectSettings = parse(value)?;
                settings.validate()?;
                self.visual_effects.insert(id, settings);
            }
            EffectKind::Billboard => {
                let settings: BillboardSettings = parse(value)?;
                settings.validate()?;
                self.billboards.insert(id, settings);
            }
            EffectKind::SpriteShape => {
                let settings: SpriteShapeSettings = parse(value)?;
                settings.validate()?;
                self.sprite_shapes.insert(id, settings);
            }
            EffectKind::SpriteMask => {
                let settings: SpriteMaskSettings = parse(value)?;
                settings.validate()?;
                self.sprite_masks.insert(id, settings);
            }
            EffectKind::ForceField => {
                let settings: ForceFieldSettings = parse(value)?;
                settings.validate()?;
                self.force_fields.insert(id, settings);
            }
            EffectKind::WindZone => {
                let settings: WindZoneSettings = parse(value)?;
                settings.validate()?;
                self.wind_zones.insert(id, settings);
            }
            EffectKind::Grid => {
                let settings: GridSettings = parse(value)?;
                settings.validate()?;
                self.grids.insert(id, settings);
            }
            EffectKind::Volume => {
                let settings: VolumeSettings = parse(value)?;
                settings.validate()?;
                self.volumes.insert(id, settings);
            }
            EffectKind::Terrain => {
                let settings: TerrainSettings = parse(value)?;
                settings.validate()?;
                self.terrains.insert(id, settings);
            }
            EffectKind::Tilemap => {
                let settings: TilemapSettings = parse(value)?;
                settings.validate()?;
                self.tilemaps.insert(id, settings);
            }
            EffectKind::TilemapRenderer => {
                let settings: TilemapRendererSettings = parse(value)?;
                settings.validate()?;
                self.tilemap_renderers.insert(id, settings);
            }
            EffectKind::Video => {
                let settings: VideoSettings = parse(value)?;
                settings.validate()?;
                self.video_players.insert(id, settings);
            }
            EffectKind::Director => {
                let settings: DirectorSettings = parse(value)?;
                settings.validate()?;
                self.directors.insert(id, settings);
            }
            EffectKind::UiDocument => {
                let settings: UiDocumentSettings = parse(value)?;
                settings.validate()?;
                self.ui_documents.insert(id, settings);
            }
            EffectKind::FlareLayer => {
                let settings: FlareLayerSettings = parse(value)?;
                settings.validate()?;
                self.flare_layers.insert(id, settings);
            }
            EffectKind::LodGroup => {
                let settings: LodGroupSettings = parse(value)?;
                settings.validate()?;
                self.lod_groups.insert(id, settings);
            }
            EffectKind::LightAnchor => {
                let settings: LightAnchorSettings = parse(value)?;
                settings.validate()?;
                self.light_anchors.insert(id, settings);
            }
            EffectKind::LightProbeGroup => {
                let settings: LightProbeGroupSettings = parse(value)?;
                settings.validate()?;
                self.light_probe_groups.insert(id, settings);
            }
            EffectKind::LightProbeProxyVolume => {
                let settings: LightProbeProxyVolumeSettings = parse(value)?;
                settings.validate()?;
                self.light_probe_proxy_volumes.insert(id, settings);
            }
            EffectKind::OcclusionArea => {
                let settings: OcclusionAreaSettings = parse(value)?;
                settings.validate()?;
                self.occlusion_areas.insert(id, settings);
            }
            EffectKind::OcclusionPortal => {
                let settings: OcclusionPortalSettings = parse(value)?;
                settings.validate()?;
                self.occlusion_portals.insert(id, settings);
            }
            EffectKind::ReflectionProbe => {
                let settings: ReflectionProbeSettings = parse(value)?;
                settings.validate()?;
                self.reflection_probes.insert(id, settings);
            }
            EffectKind::Skybox => {
                let settings: SkyboxSettings = parse(value)?;
                settings.validate()?;
                self.skyboxes.insert(id, settings);
            }
            EffectKind::SortingGroup => {
                let settings: SortingGroupSettings = parse(value)?;
                settings.validate()?;
                self.sorting_groups.insert(id, settings);
            }
            EffectKind::SpriteRenderer => {
                let settings: SpriteRendererSettings = parse(value)?;
                settings.validate()?;
                self.sprite_renderers.insert(id, settings);
            }
            EffectKind::StreamingController => {
                let settings: StreamingControllerSettings = parse(value)?;
                settings.validate()?;
                self.streaming_controllers.insert(id, settings);
            }
            EffectKind::DecalProjector => {
                let settings: DecalProjectorSettings = parse(value)?;
                settings.validate()?;
                self.decal_projectors.insert(id, settings);
            }
            EffectKind::CanvasRenderer => {
                let settings: CanvasRendererSettings = parse(value)?;
                settings.validate()?;
                self.canvas_renderers.insert(id, settings);
            }
            EffectKind::TextMesh => {
                let settings: TextMeshSettings = parse(value)?;
                settings.validate()?;
                self.text_meshes.insert(id, settings);
            }
        }
        Ok(())
    }

    /// Drop every component of an object.
    pub fn remove_object(&mut self, id: u32) {
        self.halos.remove(&id);
        self.lens_flares.remove(&id);
        self.lines.remove(&id);
        self.trails.remove(&id);
        self.projectors.remove(&id);
        self.visual_effects.remove(&id);
        self.billboards.remove(&id);
        self.sprite_shapes.remove(&id);
        self.sprite_masks.remove(&id);
        self.force_fields.remove(&id);
        self.wind_zones.remove(&id);
        self.grids.remove(&id);
        self.volumes.remove(&id);
        self.terrains.remove(&id);
        self.tilemaps.remove(&id);
        self.tilemap_renderers.remove(&id);
        self.video_players.remove(&id);
        self.directors.remove(&id);
        self.ui_documents.remove(&id);
        self.flare_layers.remove(&id);
        self.lod_groups.remove(&id);
        self.light_anchors.remove(&id);
        self.light_probe_groups.remove(&id);
        self.light_probe_proxy_volumes.remove(&id);
        self.occlusion_areas.remove(&id);
        self.occlusion_portals.remove(&id);
        self.reflection_probes.remove(&id);
        self.skyboxes.remove(&id);
        self.sorting_groups.remove(&id);
        self.sprite_renderers.remove(&id);
        self.streaming_controllers.remove(&id);
        self.decal_projectors.remove(&id);
        self.canvas_renderers.remove(&id);
        self.text_meshes.remove(&id);
    }

    /// Keep only the objects `keep` accepts.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.halos.retain(|id, _| keep(*id));
        self.lens_flares.retain(|id, _| keep(*id));
        self.lines.retain(|id, _| keep(*id));
        self.trails.retain(|id, _| keep(*id));
        self.projectors.retain(|id, _| keep(*id));
        self.visual_effects.retain(|id, _| keep(*id));
        self.billboards.retain(|id, _| keep(*id));
        self.sprite_shapes.retain(|id, _| keep(*id));
        self.sprite_masks.retain(|id, _| keep(*id));
        self.force_fields.retain(|id, _| keep(*id));
        self.wind_zones.retain(|id, _| keep(*id));
        self.grids.retain(|id, _| keep(*id));
        self.volumes.retain(|id, _| keep(*id));
        self.terrains.retain(|id, _| keep(*id));
        self.tilemaps.retain(|id, _| keep(*id));
        self.tilemap_renderers.retain(|id, _| keep(*id));
        self.video_players.retain(|id, _| keep(*id));
        self.directors.retain(|id, _| keep(*id));
        self.ui_documents.retain(|id, _| keep(*id));
        self.flare_layers.retain(|id, _| keep(*id));
        self.lod_groups.retain(|id, _| keep(*id));
        self.light_anchors.retain(|id, _| keep(*id));
        self.light_probe_groups.retain(|id, _| keep(*id));
        self.light_probe_proxy_volumes.retain(|id, _| keep(*id));
        self.occlusion_areas.retain(|id, _| keep(*id));
        self.occlusion_portals.retain(|id, _| keep(*id));
        self.reflection_probes.retain(|id, _| keep(*id));
        self.skyboxes.retain(|id, _| keep(*id));
        self.sorting_groups.retain(|id, _| keep(*id));
        self.sprite_renderers.retain(|id, _| keep(*id));
        self.streaming_controllers.retain(|id, _| keep(*id));
        self.decal_projectors.retain(|id, _| keep(*id));
        self.canvas_renderers.retain(|id, _| keep(*id));
        self.text_meshes.retain(|id, _| keep(*id));
    }

    /// The components of `from` copied onto `to` (replacing `to`'s).
    pub fn copy_object(&mut self, from: &EffectComponents, source: u32, to: u32) {
        macro_rules! copy {
            ($field:ident) => {
                if let Some(settings) = from.$field.get(&source) {
                    self.$field.insert(to, settings.clone());
                }
            };
        }
        copy!(halos);
        copy!(lens_flares);
        copy!(lines);
        copy!(trails);
        copy!(projectors);
        copy!(visual_effects);
        copy!(billboards);
        copy!(sprite_shapes);
        copy!(sprite_masks);
        copy!(force_fields);
        copy!(wind_zones);
        copy!(grids);
        copy!(volumes);
        copy!(terrains);
        copy!(tilemaps);
        copy!(tilemap_renderers);
        copy!(video_players);
        copy!(directors);
        copy!(ui_documents);
        copy!(flare_layers);
        copy!(lod_groups);
        copy!(light_anchors);
        copy!(light_probe_groups);
        copy!(light_probe_proxy_volumes);
        copy!(occlusion_areas);
        copy!(occlusion_portals);
        copy!(reflection_probes);
        copy!(skyboxes);
        copy!(sorting_groups);
        copy!(sprite_renderers);
        copy!(streaming_controllers);
        copy!(decal_projectors);
        copy!(canvas_renderers);
        copy!(text_meshes);
    }

    /// Re-key every component through `map` (prefab instancing); entries
    /// whose id is not mapped are dropped.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> EffectComponents {
        macro_rules! rekey {
            ($field:ident) => {
                self.$field
                    .iter()
                    .filter_map(|(id, settings)| map(*id).map(|id| (id, settings.clone())))
                    .collect()
            };
        }
        EffectComponents {
            halos: rekey!(halos),
            lens_flares: rekey!(lens_flares),
            lines: rekey!(lines),
            trails: rekey!(trails),
            projectors: rekey!(projectors),
            visual_effects: rekey!(visual_effects),
            billboards: rekey!(billboards),
            sprite_shapes: rekey!(sprite_shapes),
            sprite_masks: rekey!(sprite_masks),
            force_fields: rekey!(force_fields),
            wind_zones: rekey!(wind_zones),
            grids: rekey!(grids),
            volumes: rekey!(volumes),
            terrains: rekey!(terrains),
            tilemaps: rekey!(tilemaps),
            tilemap_renderers: rekey!(tilemap_renderers),
            video_players: rekey!(video_players),
            // Track bindings follow their objects (unmapped ones stay).
            directors: self
                .directors
                .iter()
                .filter_map(|(id, settings)| {
                    let mut settings = settings.clone();
                    for track in &mut settings.tracks {
                        track.target = track.target.map(|target| map(target).unwrap_or(target));
                    }
                    map(*id).map(|id| (id, settings))
                })
                .collect(),
            ui_documents: rekey!(ui_documents),
            flare_layers: rekey!(flare_layers),
            light_probe_groups: rekey!(light_probe_groups),
            light_probe_proxy_volumes: rekey!(light_probe_proxy_volumes),
            occlusion_areas: rekey!(occlusion_areas),
            occlusion_portals: rekey!(occlusion_portals),
            reflection_probes: rekey!(reflection_probes),
            skyboxes: rekey!(skyboxes),
            sorting_groups: rekey!(sorting_groups),
            sprite_renderers: rekey!(sprite_renderers),
            streaming_controllers: rekey!(streaming_controllers),
            decal_projectors: rekey!(decal_projectors),
            canvas_renderers: rekey!(canvas_renderers),
            text_meshes: rekey!(text_meshes),
            // References to other objects follow them (unmapped ones stay).
            lod_groups: self
                .lod_groups
                .iter()
                .filter_map(|(id, settings)| {
                    let mut settings = settings.clone();
                    for level in &mut settings.levels {
                        for renderer in &mut level.renderers {
                            *renderer = map(*renderer).unwrap_or(*renderer);
                        }
                    }
                    map(*id).map(|id| (id, settings))
                })
                .collect(),
            light_anchors: self
                .light_anchors
                .iter()
                .filter_map(|(id, settings)| {
                    let mut settings = *settings;
                    settings.target = settings.target.map(|target| map(target).unwrap_or(target));
                    map(*id).map(|id| (id, settings))
                })
                .collect(),
        }
    }

    /// Limits and settings; `known` says whether an object id exists.
    /// The images the effects draw (project paths).
    pub fn images(&self) -> std::collections::BTreeSet<&str> {
        self.projectors
            .values()
            .filter(|projector| projector.shape == ProjectorShape::Texture)
            .map(|projector| projector.texture.as_str())
            .chain(self.billboards.values().map(|b| b.texture.as_str()))
            .chain(self.sprite_shapes.values().map(|s| s.fill_texture.as_str()))
            .chain(
                self.tilemaps
                    .values()
                    .flat_map(|map| map.palette.iter().map(|tile| tile.image.as_str())),
            )
            .chain(self.sprite_renderers.values().map(|s| s.image.as_str()))
            .chain(self.decal_projectors.values().map(|d| d.image.as_str()))
            .chain(
                self.skyboxes
                    .values()
                    .filter(|sky| sky.mode == SkyMode::Panorama)
                    .map(|sky| sky.image.as_str()),
            )
            .filter(|path| !path.is_empty())
            .collect()
    }

    /// Whether a game can show every image (it leaves out the ones over the
    /// limit, so builds and checks refuse them). `others` are the images of
    /// its particles.
    pub fn validate_images<'a>(&'a self, others: impl IntoIterator<Item = &'a str>) -> Result<()> {
        let mut images = self.images();
        images.extend(others);
        let count = images.len();
        if count > MAX_EFFECT_IMAGES {
            return Err(Error(format!(
                "sprites, tiles, decals and other effects use {count} different images; \
                 a scene can have at most {MAX_EFFECT_IMAGES}: put several pictures into \
                 one image"
            )));
        }
        Ok(())
    }

    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        for kind in EffectKind::ALL {
            let title = format!("{} components", kind.title());
            crate::limits::check(&title, kind.limit(), self.count(kind))?;
        }
        if self.objects().into_iter().any(|id| !known(id)) {
            return Err(Error("effect component on an unknown object".into()));
        }
        self.halos.values().try_for_each(HaloSettings::validate)?;
        self.lens_flares
            .values()
            .try_for_each(LensFlareSettings::validate)?;
        self.lines.values().try_for_each(LineSettings::validate)?;
        self.trails.values().try_for_each(TrailSettings::validate)?;
        self.projectors
            .values()
            .try_for_each(ProjectorSettings::validate)?;
        self.visual_effects
            .values()
            .try_for_each(VisualEffectSettings::validate)?;
        self.billboards
            .values()
            .try_for_each(BillboardSettings::validate)?;
        self.sprite_shapes
            .values()
            .try_for_each(SpriteShapeSettings::validate)?;
        self.sprite_masks
            .values()
            .try_for_each(SpriteMaskSettings::validate)?;
        self.force_fields
            .values()
            .try_for_each(ForceFieldSettings::validate)?;
        self.wind_zones
            .values()
            .try_for_each(WindZoneSettings::validate)?;
        self.grids.values().try_for_each(GridSettings::validate)?;
        self.volumes
            .values()
            .try_for_each(VolumeSettings::validate)?;
        self.terrains
            .values()
            .try_for_each(TerrainSettings::validate)?;
        self.tilemaps
            .values()
            .try_for_each(TilemapSettings::validate)?;
        self.tilemap_renderers
            .values()
            .try_for_each(TilemapRendererSettings::validate)?;
        self.video_players
            .values()
            .try_for_each(VideoSettings::validate)?;
        self.directors
            .values()
            .try_for_each(DirectorSettings::validate)?;
        self.ui_documents
            .values()
            .try_for_each(UiDocumentSettings::validate)?;
        self.flare_layers
            .values()
            .try_for_each(FlareLayerSettings::validate)?;
        self.lod_groups
            .values()
            .try_for_each(LodGroupSettings::validate)?;
        self.light_anchors
            .values()
            .try_for_each(LightAnchorSettings::validate)?;
        self.light_probe_groups
            .values()
            .try_for_each(LightProbeGroupSettings::validate)?;
        self.light_probe_proxy_volumes
            .values()
            .try_for_each(LightProbeProxyVolumeSettings::validate)?;
        self.occlusion_areas
            .values()
            .try_for_each(OcclusionAreaSettings::validate)?;
        self.occlusion_portals
            .values()
            .try_for_each(OcclusionPortalSettings::validate)?;
        self.reflection_probes
            .values()
            .try_for_each(ReflectionProbeSettings::validate)?;
        self.skyboxes
            .values()
            .try_for_each(SkyboxSettings::validate)?;
        self.sorting_groups
            .values()
            .try_for_each(SortingGroupSettings::validate)?;
        self.sprite_renderers
            .values()
            .try_for_each(SpriteRendererSettings::validate)?;
        self.streaming_controllers
            .values()
            .try_for_each(StreamingControllerSettings::validate)?;
        self.decal_projectors
            .values()
            .try_for_each(DecalProjectorSettings::validate)?;
        self.canvas_renderers
            .values()
            .try_for_each(CanvasRendererSettings::validate)?;
        self.text_meshes
            .values()
            .try_for_each(TextMeshSettings::validate)?;
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
struct TrailState {
    /// (position, time added), oldest first.
    points: VecDeque<(Vec3, f32)>,
}

#[derive(Debug, Clone, Copy)]
struct VfxState {
    playing: bool,
    accumulator: f32,
    /// Particles to spawn at the next step.
    pending: u32,
    restart: bool,
}

impl VfxState {
    fn new(settings: &VisualEffectSettings) -> Self {
        Self {
            playing: settings.play_on_start,
            accumulator: 0.0,
            pending: if settings.play_on_start {
                settings.burst
            } else {
                0
            },
            restart: true,
        }
    }
}

/// Runtime state of a scene's effect components.
#[derive(Debug, Default, Clone)]
pub struct SceneEffects {
    components: EffectComponents,
    trails: BTreeMap<u32, TrailState>,
    effects: BTreeMap<u32, VfxState>,
    /// How far the world had been moved the last time.
    shifted: Vec3,
    /// Effects stepped last (drawn in views).
    running: Vec<u32>,
    time: f32,
    epoch: Option<u64>,
    incarnations: BTreeMap<u32, u32>,
    /// Sprite Shapes as triangles in their objects' XY plane: fill
    /// triangles and edge triangles.
    shapes: BTreeMap<u32, (Vec<glam::Vec2>, Vec<glam::Vec2>)>,
    /// Object parents (Tilemaps use their parent's Grid; Sorting Groups
    /// gather their children).
    parents: BTreeMap<u32, u32>,
    /// The camera object being drawn for (Flare Layer, Skybox).
    view_camera: Option<u32>,
    /// Pixel sizes of images (Sprite Renderers).
    image_sizes: BTreeMap<String, [u32; 2]>,
    /// Objects that are not drawn now (`ctx.visible = false`).
    hidden: std::collections::BTreeSet<u32>,
}

/// Effects go on by this much at once at most, seconds: after a frame that
/// took longer they are where they would be after this.
pub const LONGEST_STEP: f32 = 0.25;

/// The time of a frame for effects and everything else that is only seen.
pub fn frame_step(elapsed: f64) -> f32 {
    if elapsed.is_finite() {
        (elapsed as f32).clamp(0.0, LONGEST_STEP)
    } else {
        0.0
    }
}

impl SceneEffects {
    /// Objects the next frames leave out; time goes on for them.
    pub fn set_hidden(&mut self, hidden: std::collections::BTreeSet<u32>) {
        self.hidden = hidden;
    }

    #[cfg(feature = "render")]
    fn seen(&self, id: u32) -> bool {
        !self.hidden.contains(&id)
    }

    /// The camera object the next frames are drawn for (None: the editor's
    /// scene camera).
    pub fn set_view_camera(&mut self, camera: Option<u32>) {
        self.view_camera = camera;
    }

    /// Pixel sizes of the loaded images (see [`EffectTextures::sizes`]).
    pub fn set_image_sizes(&mut self, sizes: &BTreeMap<String, [u32; 2]>) {
        if &self.image_sizes != sizes {
            self.image_sizes = sizes.clone();
        }
    }

    /// Whether Lens Flares show for the current camera: on a camera with a
    /// Flare Layer, or anywhere while no camera has one.
    pub fn flares_visible(&self) -> bool {
        let layers = &self.components.flare_layers;
        layers.is_empty()
            || self
                .view_camera
                .is_none_or(|camera| layers.contains_key(&camera))
    }

    /// Objects the LOD Groups hide from a camera.
    #[cfg(feature = "render")]
    pub fn lod_hidden(
        &self,
        camera: &axiom_render::scene3d::Camera3d,
        mut world: impl FnMut(u32) -> Option<Mat4>,
    ) -> std::collections::BTreeSet<u32> {
        let mut hidden = std::collections::BTreeSet::new();
        for (&id, group) in &self.components.lod_groups {
            let Some(matrix) = world(id) else { continue };
            let (scale, _, origin) = matrix.to_scale_rotation_translation();
            let away = Vec3::from_array(camera.eye).distance(origin).max(1e-3);
            let large = group.size * scale.abs().max_element();
            let relative = large / (2.0 * camera.half_height(away)).max(1e-7);
            let shown = group.level(relative);
            let keep: std::collections::BTreeSet<u32> = shown
                .map(|level| group.levels[level].renderers.iter().copied().collect())
                .unwrap_or_default();
            for level in &group.levels {
                hidden.extend(level.renderers.iter().filter(|node| !keep.contains(node)));
            }
        }
        hidden
    }

    /// The sky a camera object draws (Clear Flags: Skybox): its Skybox
    /// component, or the default gradient.
    #[cfg(feature = "render")]
    pub fn sky(
        &self,
        camera: Option<u32>,
        texture: impl FnOnce(&str) -> Option<u32>,
    ) -> axiom_render::effects::SkyDraw {
        let default = SkyboxSettings::default();
        let settings = camera
            .and_then(|camera| self.components.skyboxes.get(&camera))
            .unwrap_or(&default);
        let texture = (settings.mode == SkyMode::Panorama && !settings.image.is_empty())
            .then(|| texture(&settings.image))
            .flatten();
        axiom_render::effects::SkyDraw {
            top: settings.top,
            horizon: settings.horizon,
            bottom: settings.bottom,
            tint: settings.tint,
            exposure: settings.exposure,
            rotation: settings.rotation.to_radians(),
            texture,
        }
    }

    /// What a 2D renderer is sorted by: its enclosing Sorting Groups (the
    /// outermost first), then itself. Each by its order, then how near it is
    /// (`nearness`), so that far ones are drawn first, then `kind` and id to
    /// tell equal ones apart.
    #[cfg(feature = "render")]
    fn sorting_key(
        &self,
        id: u32,
        order: i32,
        kind: Flat,
        nearness: &mut impl FnMut(u32) -> i64,
    ) -> Vec<(i32, i64, Flat, u32)> {
        let mut chain = vec![(order, nearness(id), kind, id)];
        let mut current = Some(id);
        let mut steps = 0;
        while let Some(node) = current {
            if let Some(group) = self.components.sorting_groups.get(&node) {
                chain.push((group.order_in_layer, nearness(node), Flat::Group, node));
                if group.sort_at_root {
                    break;
                }
            }
            steps += 1;
            if steps > 256 {
                break;
            }
            current = self.parents.get(&node).copied();
        }
        chain.reverse();
        chain
    }

    /// Object parents: a Tilemap lays its tiles on its parent's Grid.
    pub fn set_parents(&mut self, parents: BTreeMap<u32, u32>) {
        self.parents = parents;
    }

    /// The Grid a Tilemap lays its tiles on: (grid object, settings).
    pub fn tilemap_grid(&self, id: u32) -> (Option<u32>, GridSettings) {
        match self
            .parents
            .get(&id)
            .and_then(|parent| Some((*parent, *self.components.grids.get(parent)?)))
        {
            Some((parent, grid)) => (Some(parent), grid),
            None => (None, GridSettings::default()),
        }
    }
    /// Take new settings: changed trails and Visual Effects start over.
    pub fn sync(&mut self, components: &EffectComponents) -> Result<()> {
        if &self.components == components {
            return Ok(());
        }
        components.validate(|_| true)?;
        self.trails
            .retain(|id, _| components.trails.contains_key(id));
        self.effects.retain(|id, _| {
            components.visual_effects.contains_key(id)
                && self.components.visual_effects.get(id) == components.visual_effects.get(id)
        });
        for (id, settings) in &components.visual_effects {
            self.effects
                .entry(*id)
                .or_insert_with(|| VfxState::new(settings));
        }
        self.shapes = components
            .sprite_shapes
            .iter()
            .map(|(id, shape)| (*id, shape_triangles(shape)))
            .collect();
        self.components = components.clone();
        Ok(())
    }

    /// The Force Fields and Wind Zones acting on particles, placed by
    /// `world`, at `time` seconds.
    pub fn external_forces(
        &self,
        mut world: impl FnMut(u32) -> Option<Mat4>,
        time: f32,
    ) -> crate::particles::ExternalForces {
        let mut forces = crate::particles::ExternalForces {
            time,
            ..Default::default()
        };
        for (&id, field) in &self.components.force_fields {
            if let Some(matrix) = world(id) {
                let inverse = matrix.inverse();
                if inverse.is_finite() {
                    forces.fields.push((matrix, inverse, *field));
                }
            }
        }
        for (&id, wind) in &self.components.wind_zones {
            if let Some(matrix) = world(id) {
                forces.winds.push((matrix, *wind));
            }
        }
        forces
    }

    pub fn components(&self) -> &EffectComponents {
        &self.components
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// Objects whose effects need simulating (trails and Visual Effects).
    pub fn simulated(&self) -> impl Iterator<Item = u32> + '_ {
        self.components
            .trails
            .keys()
            .chain(self.components.visual_effects.keys())
            .copied()
    }

    /// Start over: trails empty, Visual Effects restart (and burst).
    pub fn restart(&mut self) {
        self.restart_where(|_| true);
    }

    /// Restart the simulated effects `filter` accepts.
    pub fn restart_where(&mut self, filter: impl Fn(u32) -> bool) {
        for (id, trail) in &mut self.trails {
            if filter(*id) {
                trail.points.clear();
            }
        }
        for (id, state) in &mut self.effects {
            if filter(*id) {
                if let Some(settings) = self.components.visual_effects.get(id) {
                    if state.restart && state.accumulator == 0.0 && state.pending == settings.burst
                    {
                        continue;
                    }
                    *state = VfxState::new(settings);
                }
            }
        }
    }

    /// Restart when the game's reset epoch changed (R in Play).
    /// The world was moved this far since the start: trails come along
    /// ([`Game::world_shift`](crate::Game::world_shift)).
    pub fn follow_shift(&mut self, total: Vec3) {
        let by = total - std::mem::replace(&mut self.shifted, total);
        if by == Vec3::ZERO {
            return;
        }
        for trail in self.trails.values_mut() {
            for (place, _) in &mut trail.points {
                *place += by;
            }
        }
    }

    pub fn follow_epoch(&mut self, epoch: u64) {
        if self.epoch.replace(epoch).is_some_and(|old| old != epoch) {
            self.incarnations.clear();
            self.restart();
        }
    }

    /// Start over the objects that entered the game again since the last
    /// call (spawned or switched on): `incarnation` is
    /// [`Game::incarnation`](crate::Game::incarnation).
    pub fn follow_objects(&mut self, incarnation: impl Fn(u32) -> Option<u32>) {
        let mut entered = std::collections::BTreeSet::new();
        for id in self
            .trails
            .keys()
            .chain(self.effects.keys())
            .copied()
            .collect::<Vec<_>>()
        {
            let Some(now) = incarnation(id) else {
                continue;
            };
            if self
                .incarnations
                .insert(id, now)
                .is_some_and(|old| old != now)
            {
                entered.insert(id);
            }
        }
        if !entered.is_empty() {
            self.restart_where(|id| entered.contains(&id));
        }
    }

    /// Start (with its burst) or stop a Visual Effect.
    pub fn play(&mut self, id: u32, play: bool) {
        let Some(settings) = self.components.visual_effects.get(&id) else {
            return;
        };
        if let Some(state) = self.effects.get_mut(&id) {
            if play && !state.playing {
                state.pending = state.pending.saturating_add(settings.burst);
            }
            state.playing = play;
        }
    }

    /// Points of every trail (tests, profiling).
    pub fn trail_points(&self) -> usize {
        self.trails.values().map(|trail| trail.points.len()).sum()
    }

    /// Particles of the Visual Effects waiting to spawn (tests, profiling).
    pub fn pending_particles(&self) -> u32 {
        self.effects.values().map(|state| state.pending).sum()
    }

    /// Advance trails and Visual Effect spawning by `dt` for the objects
    /// `filter` accepts; `world` gives an object's world matrix.
    pub fn update(
        &mut self,
        dt: f32,
        mut world: impl FnMut(u32) -> Option<Mat4>,
        filter: impl Fn(u32) -> bool,
    ) {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, LONGEST_STEP)
        } else {
            0.0
        };
        self.time += dt;
        let now = self.time;
        self.running.clear();
        for (&id, settings) in &self.components.trails {
            if !filter(id) {
                continue;
            }
            let trail = self.trails.entry(id).or_default();
            while trail
                .points
                .front()
                .is_some_and(|&(_, born)| now - born > settings.time)
            {
                trail.points.pop_front();
            }
            let Some(matrix) = world(id) else {
                continue;
            };
            let position = matrix.w_axis.truncate();
            let far_enough = trail
                .points
                .back()
                .is_none_or(|&(last, _)| last.distance(position) >= settings.min_vertex_distance);
            if settings.emitting && far_enough && position.is_finite() {
                if trail.points.len() >= MAX_TRAIL_POINTS {
                    trail.points.pop_front();
                }
                trail.points.push_back((position, now));
            }
        }
        for (&id, settings) in &self.components.visual_effects {
            if !filter(id) {
                continue;
            }
            let state = self
                .effects
                .entry(id)
                .or_insert_with(|| VfxState::new(settings));
            if state.playing && settings.looping {
                state.accumulator += settings.rate * dt;
                let whole = state.accumulator.floor();
                state.accumulator -= whole;
                state.pending = state.pending.saturating_add(whole as u32);
            }
            state.pending = state.pending.min(settings.capacity);
            self.running.push(id);
        }
    }

    /// The Visual Effects to step this frame with `Renderer3d::step_visual_effects`;
    /// takes the pending spawns and restarts. Effects not in `update`'s
    /// filter are left out (and released by the renderer).
    #[cfg(feature = "render")]
    pub fn visual_effect_steps(
        &mut self,
        mut world: impl FnMut(u32) -> Option<Mat4>,
        out: &mut Vec<axiom_render::effects::VisualEffectDraw>,
    ) {
        use axiom_render::effects::{EffectBlend, VfxShape, VisualEffectDraw};
        out.clear();
        for &id in &self.running {
            let (Some(settings), Some(state)) = (
                self.components.visual_effects.get(&id),
                self.effects.get_mut(&id),
            ) else {
                continue;
            };
            let Some(emitter) = world(id) else {
                continue;
            };
            let shape = match settings.shape {
                SpawnShape::Point => VfxShape::Point,
                SpawnShape::Sphere => VfxShape::Sphere {
                    radius: settings.radius,
                },
                SpawnShape::Cone => VfxShape::Cone {
                    radius: settings.radius,
                    angle: settings.angle,
                },
                SpawnShape::Box => VfxShape::Box {
                    size: settings.box_size,
                },
            };
            let bright = |color: [f32; 4]| {
                [
                    color[0] * settings.brightness,
                    color[1] * settings.brightness,
                    color[2] * settings.brightness,
                    color[3],
                ]
            };
            out.push(VisualEffectDraw {
                id,
                capacity: settings.capacity,
                emitter: emitter.to_cols_array_2d(),
                shape,
                lifetime: settings.lifetime,
                speed: settings.speed,
                gravity: settings.gravity,
                drag: settings.drag,
                turbulence: settings.turbulence,
                frequency: settings.frequency,
                swirl: settings.swirl,
                color: [bright(settings.color_start), bright(settings.color_end)],
                size: settings.size,
                world_space: settings.world_space,
                blend: match settings.blend {
                    Blend::Alpha => EffectBlend::Alpha,
                    Blend::Additive => EffectBlend::Additive,
                },
                spawn: std::mem::take(&mut state.pending).min(settings.capacity),
                restart: std::mem::take(&mut state.restart),
            });
        }
    }

    /// Fill `frame` for a view from `eye` towards `target`: halos, lens
    /// flares, lines, trails, projectors and the stepped Visual Effects.
    /// `texture` finds a loaded projector image by path. Objects `world`
    /// does not know are skipped.
    #[cfg(feature = "render")]
    pub fn fill(
        &self,
        frame: &mut axiom_render::effects::EffectFrame,
        camera: &axiom_render::scene3d::Camera3d,
        world: impl FnMut(u32) -> Option<Mat4>,
        texture: impl Fn(&str) -> Option<u32>,
    ) {
        self.fill_with_texts(frame, camera, world, texture, |_| None);
    }

    #[cfg(feature = "render")]
    /// [`Self::fill`] with the Text Meshes among the other flat things;
    /// `text` gives their triangles ([`crate::text_mesh::TextMeshPainter`]).
    pub fn fill_with_texts(
        &self,
        frame: &mut axiom_render::effects::EffectFrame,
        camera: &axiom_render::scene3d::Camera3d,
        mut world: impl FnMut(u32) -> Option<Mat4>,
        texture: impl Fn(&str) -> Option<u32>,
        text: impl Fn(u32) -> Option<axiom_render::effects::SpriteBatch>,
    ) {
        use axiom_render::effects::{
            projector_matrix, shape, EffectBlend, FlareDraw, ProjectorDraw,
        };
        let blend = |blend: Blend| match blend {
            Blend::Alpha => EffectBlend::Alpha,
            Blend::Additive => EffectBlend::Additive,
        };
        let scaled = |color: [f32; 4], brightness: f32| {
            [
                color[0] * brightness,
                color[1] * brightness,
                color[2] * brightness,
                color[3],
            ]
        };
        let lerp = |a: [f32; 4], b: [f32; 4], t: f32| {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
                a[3] + (b[3] - a[3]) * t,
            ]
        };
        let eye = Vec3::from_array(camera.eye);
        let axes = camera.axes();
        for (&id, halo) in &self.components.halos {
            if !self.seen(id) {
                continue;
            }
            let Some(matrix) = world(id) else { continue };
            let centre = matrix.w_axis.truncate();
            // Drawn a little in front so the object does not cut it in half.
            let toward = (eye - centre).normalize_or_zero();
            let distance = eye.distance(centre);
            let centre = centre + toward * (halo.size * 0.5).min(distance * 0.5);
            let [r, g, b] = halo.color;
            let k = halo.brightness;
            frame.billboard(
                EffectBlend::Additive,
                centre,
                axes,
                [halo.size, halo.size],
                [r * k, g * k, b * k, 1.0],
                shape::GLOW,
            );
        }
        let flares = if self.flares_visible() {
            self.components.lens_flares.iter()
        } else {
            Default::default()
        };
        for (&id, flare) in flares {
            if !self.seen(id) {
                continue;
            }
            if frame.flares.len() >= axiom_render::effects::MAX_FLARES {
                break;
            }
            let Some(matrix) = world(id) else { continue };
            let position = if flare.directional {
                (-matrix.z_axis.truncate()).normalize_or_zero()
            } else {
                matrix.w_axis.truncate()
            };
            frame.flares.push(FlareDraw {
                position: position.to_array(),
                directional: flare.directional,
                color: flare.color,
                brightness: flare.brightness,
            });
        }
        for (&id, line) in &self.components.lines {
            if !self.seen(id) {
                continue;
            }
            let matrix = if line.world_space {
                Mat4::IDENTITY
            } else {
                let Some(matrix) = world(id) else { continue };
                matrix
            };
            let mut points: Vec<Vec3> = line
                .points
                .iter()
                .map(|&point| matrix.transform_point3(Vec3::from_array(point)))
                .collect();
            if line.looped {
                points.push(points[0]);
            }
            let last = (points.len() - 1).max(1) as f32;
            let start = scaled(line.color_start, line.brightness);
            let end = scaled(line.color_end, line.brightness);
            frame.ribbon(
                blend(line.blend),
                eye,
                points.iter().enumerate().map(|(index, &point)| {
                    let t = index as f32 / last;
                    (
                        point,
                        line.width[0] + (line.width[1] - line.width[0]) * t,
                        lerp(start, end, t),
                    )
                }),
                if line.soft_edges {
                    shape::RIBBON
                } else {
                    shape::SOLID
                },
            );
        }
        for (&id, settings) in &self.components.trails {
            if !self.seen(id) {
                continue;
            }
            let Some(trail) = self.trails.get(&id) else {
                continue;
            };
            // From the object (start) back to the oldest point (end).
            let head = world(id)
                .map(|matrix| (matrix.w_axis.truncate(), self.time))
                .filter(|(head, _)| {
                    trail
                        .points
                        .back()
                        .is_none_or(|(last, _)| last.distance(*head) > 1e-4)
                });
            let points: Vec<(Vec3, f32)> = head
                .into_iter()
                .chain(trail.points.iter().rev().copied())
                .collect();
            let start = scaled(settings.color_start, settings.brightness);
            let end = scaled(settings.color_end, settings.brightness);
            frame.ribbon(
                blend(settings.blend),
                eye,
                points.iter().map(|&(point, born)| {
                    let t = ((self.time - born) / settings.time).clamp(0.0, 1.0);
                    (
                        point,
                        settings.width[0] + (settings.width[1] - settings.width[0]) * t,
                        lerp(start, end, t),
                    )
                }),
                if settings.soft_edges {
                    shape::RIBBON
                } else {
                    shape::SOLID
                },
            );
        }
        for (&id, projector) in &self.components.projectors {
            if !self.seen(id) {
                continue;
            }
            if frame.projectors.len() >= axiom_render::effects::MAX_PROJECTORS {
                break;
            }
            let Some(matrix) = world(id) else { continue };
            let shape = match projector.shape {
                ProjectorShape::Disc => axiom_render::effects::ProjectorShape::Disc,
                ProjectorShape::Square => axiom_render::effects::ProjectorShape::Square,
                ProjectorShape::Texture => match texture(&projector.texture) {
                    Some(handle) => axiom_render::effects::ProjectorShape::Texture(handle),
                    None => continue,
                },
            };
            let brightness = if projector.blend == ProjectorBlend::Multiply {
                1.0
            } else {
                projector.brightness
            };
            frame.projectors.push(ProjectorDraw {
                view_projection: projector_matrix(
                    matrix,
                    (!projector.orthographic).then_some(projector.fov),
                    projector.size,
                    projector.aspect,
                    projector.near,
                    projector.far,
                )
                .to_cols_array_2d(),
                color: scaled(projector.color, brightness),
                blend: match projector.blend {
                    ProjectorBlend::Multiply => axiom_render::effects::ProjectorBlend::Multiply,
                    ProjectorBlend::Additive => axiom_render::effects::ProjectorBlend::Additive,
                    ProjectorBlend::Alpha => axiom_render::effects::ProjectorBlend::Alpha,
                },
                shape,
                falloff: projector.falloff,
                uv: ProjectorDraw::PLAIN_UV,
            });
        }
        // Decal Projectors: an orthographic box along the object's -Z.
        for (&id, decal) in &self.components.decal_projectors {
            if !self.seen(id) {
                continue;
            }
            if frame.projectors.len() >= axiom_render::effects::MAX_PROJECTORS {
                break;
            }
            let Some(matrix) = world(id) else { continue };
            if eye.distance(matrix.w_axis.truncate()) > decal.draw_distance {
                continue;
            }
            let shape = match (!decal.image.is_empty())
                .then(|| texture(&decal.image))
                .flatten()
            {
                Some(handle) => axiom_render::effects::ProjectorShape::Texture(handle),
                None if decal.image.is_empty() => axiom_render::effects::ProjectorShape::Square,
                None => continue,
            };
            let [width, height, depth] = decal.size;
            let [px, py, pz] = decal.pivot;
            let (scale, _, _) = matrix.to_scale_rotation_translation();
            let placed = matrix * Mat4::from_translation(Vec3::new(px, py, 0.0));
            let (sx, sy, sz) = (scale.x.abs(), scale.y.abs(), scale.z.abs());
            let near = (pz - depth * 0.5) * sz;
            let far = (pz + depth * 0.5) * sz;
            frame.projectors.push(ProjectorDraw {
                view_projection: projector_matrix(
                    placed,
                    None,
                    height * sy * 0.5,
                    (width * sx) / (height * sy).max(1e-4),
                    near,
                    far.max(near + 1e-3),
                )
                .to_cols_array_2d(),
                color: [
                    decal.color[0],
                    decal.color[1],
                    decal.color[2],
                    decal.color[3] * decal.opacity,
                ],
                blend: axiom_render::effects::ProjectorBlend::Alpha,
                shape,
                falloff: 0.0,
                uv: [
                    decal.tiling[0],
                    decal.tiling[1],
                    decal.offset[0],
                    decal.offset[1],
                ],
            });
        }
        let running = self.running.iter().copied();
        frame
            .visual_effects
            .extend(running.filter(|id| self.seen(*id)));
        self.fill_sprites(frame, axes, &mut world, &texture, &text);
    }

    /// Billboards, Sprite Shapes and Sprite Masks.
    #[cfg(feature = "render")]
    fn fill_sprites(
        &self,
        frame: &mut axiom_render::effects::EffectFrame,
        axes: [Vec3; 2],
        world: &mut impl FnMut(u32) -> Option<Mat4>,
        texture: &impl Fn(&str) -> Option<u32>,
        text: &impl Fn(u32) -> Option<axiom_render::effects::SpriteBatch>,
    ) {
        use axiom_render::effects::{
            sprite, EffectBlend, EffectVertex, SpriteBatch, SpriteMaskDraw,
        };
        let blend = |blend: Blend| match blend {
            Blend::Alpha => EffectBlend::Alpha,
            Blend::Additive => EffectBlend::Additive,
        };
        let image = |path: &str| (!path.is_empty()).then(|| texture(path)).flatten();
        for (&id, mask) in &self.components.sprite_masks {
            if !self.seen(id) {
                continue;
            }
            if frame.masks.len() >= axiom_render::effects::MAX_SPRITE_MASKS {
                break;
            }
            let Some(matrix) = world(id) else { continue };
            let placed = matrix * Mat4::from_scale(Vec3::new(mask.size[0], mask.size[1], 1.0));
            let inverse = placed.inverse();
            if inverse.is_finite() {
                frame.masks.push(SpriteMaskDraw {
                    world_to_mask: inverse.to_cols_array_2d(),
                    ellipse: mask.shape == MaskShape::Ellipse,
                });
            }
        }
        let mut budget = axiom_render::effects::MAX_EFFECT_VERTICES;
        // Everything flat in one list, far ones first where the orders are
        // the same.
        let back = axes[0].cross(axes[1]);
        let mut places: BTreeMap<u32, Option<Mat4>> = BTreeMap::new();
        let mut place = |id: u32| *places.entry(id).or_insert_with(|| world(id));
        // In millimetres: what is on one plane stays equal.
        let mut nearness = |id: u32| {
            place(id).map_or(0, |matrix| {
                (matrix.w_axis.truncate().dot(back) * 1000.0).round() as i64
            })
        };
        let components = &self.components;
        let billboards = components.billboards.keys();
        let shapes = components.sprite_shapes.keys();
        let maps = components
            .tilemap_renderers
            .iter()
            .filter(|(id, _)| components.tilemaps.contains_key(id));
        let sprites = components.sprite_renderers.iter();
        let texts = components
            .text_meshes
            .iter()
            .filter(|(id, _)| self.seen(**id))
            .take(MAX_TEXT_MESHES);
        let mut items: Vec<_> = billboards
            .map(|&id| (0, Flat::Billboard, id))
            .chain(shapes.map(|&id| (0, Flat::Shape, id)))
            .chain(maps.map(|(&id, map)| (map.order_in_layer, Flat::Map, id)))
            .chain(sprites.map(|(&id, sprite)| (sprite.order_in_layer, Flat::Sprite, id)))
            .chain(texts.map(|(&id, text)| (text.order_in_layer, Flat::Text, id)))
            .filter(|(.., id)| self.seen(*id))
            .map(|(order, kind, id)| (self.sorting_key(id, order, kind, &mut nearness), kind, id))
            .collect();
        items.sort();
        for (key, kind, id) in items {
            // What it is a part of says before what it comes.
            let order = key.first().map_or(0, |first| first.0);
            let from = frame.sprites.len();
            match kind {
                Flat::Group => {}
                Flat::Billboard => {
                    let billboard = &self.components.billboards[&id];
                    let Some(matrix) = place(id).filter(|_| budget >= 6) else {
                        continue;
                    };
                    let (scale, _, origin) = matrix.to_scale_rotation_translation();
                    let (right, up) = match billboard.mode {
                        BillboardMode::Facing => (axes[0], axes[1]),
                        BillboardMode::Upright => (
                            Vec3::new(axes[0].x, 0.0, axes[0].z)
                                .try_normalize()
                                .unwrap_or(Vec3::X),
                            Vec3::Y,
                        ),
                    };
                    let (width, height) = (
                        billboard.size[0] * scale.x.abs(),
                        billboard.size[1] * scale.y.abs(),
                    );
                    let center = if billboard.bottom_pivot {
                        origin + up * height * 0.5
                    } else {
                        origin
                    };
                    let corner = |dx: f32, dy: f32, uv: [f32; 2]| EffectVertex {
                        position: (center + right * width * 0.5 * dx + up * height * 0.5 * dy)
                            .to_array(),
                        shape: sprite::NO_MASK,
                        color: billboard.color,
                        uv,
                    };
                    let [a, b, c, d] = [
                        corner(-1.0, -1.0, [0.0, 1.0]),
                        corner(1.0, -1.0, [1.0, 1.0]),
                        corner(1.0, 1.0, [1.0, 0.0]),
                        corner(-1.0, 1.0, [0.0, 0.0]),
                    ];
                    budget -= 6;
                    frame.sprites.push(SpriteBatch {
                        texture: image(&billboard.texture),
                        blend: blend(billboard.blend),
                        vertices: vec![a, b, c, a, c, d],
                        ..Default::default()
                    });
                }
                Flat::Shape => {
                    let shape = &self.components.sprite_shapes[&id];
                    let (Some(matrix), Some((fill, edge))) = (place(id), self.shapes.get(&id))
                    else {
                        continue;
                    };
                    let interaction = match shape.mask_interaction {
                        MaskInteraction::None => sprite::NO_MASK,
                        MaskInteraction::VisibleInsideMask => sprite::VISIBLE_INSIDE,
                        MaskInteraction::VisibleOutsideMask => sprite::VISIBLE_OUTSIDE,
                    };
                    let at =
                        |point: glam::Vec2| matrix.transform_point3(point.extend(0.0)).to_array();
                    if shape.fill && !fill.is_empty() && budget >= fill.len() {
                        budget -= fill.len();
                        frame.sprites.push(SpriteBatch {
                            texture: image(&shape.fill_texture),
                            blend: EffectBlend::Alpha,
                            vertices: fill
                                .iter()
                                .map(|point| EffectVertex {
                                    position: at(*point),
                                    shape: interaction + sprite::REPEAT,
                                    color: shape.fill_color,
                                    uv: [point.x / shape.tiling, -point.y / shape.tiling],
                                })
                                .collect(),
                            ..Default::default()
                        });
                    }
                    if shape.edge_width > 0.0 && !edge.is_empty() && budget >= edge.len() {
                        budget -= edge.len();
                        frame.sprites.push(SpriteBatch {
                            texture: None,
                            blend: EffectBlend::Alpha,
                            vertices: edge
                                .iter()
                                .map(|point| EffectVertex {
                                    position: at(*point),
                                    shape: interaction,
                                    color: shape.edge_color,
                                    uv: [0.5, 0.5],
                                })
                                .collect(),
                            ..Default::default()
                        });
                    }
                }
                Flat::Sprite => {
                    let sprite = &self.components.sprite_renderers[&id];
                    let Some(matrix) = place(id).filter(|_| budget >= 6) else {
                        continue;
                    };
                    if let Some(batch) = self.sprite_quad(sprite, matrix, image(&sprite.image)) {
                        budget -= 6;
                        frame.sprites.push(batch);
                    }
                }
                Flat::Text => {
                    if let Some(batch) = text(id).filter(|text| budget >= text.vertices.len()) {
                        budget -= batch.vertices.len();
                        frame.sprites.push(batch);
                    }
                }
                Flat::Map => {
                    let map = &self.components.tilemaps[&id];
                    let renderer = self.components.tilemap_renderers[&id];
                    let (grid_object, grid) = self.tilemap_grid(id);
                    let Some(matrix) = place(grid_object.unwrap_or(id)) else {
                        continue;
                    };
                    let interaction = match renderer.mask_interaction {
                        MaskInteraction::None => sprite::NO_MASK,
                        MaskInteraction::VisibleInsideMask => sprite::VISIBLE_INSIDE,
                        MaskInteraction::VisibleOutsideMask => sprite::VISIBLE_OUTSIDE,
                    };
                    for (index, tile) in map.palette.iter().enumerate() {
                        let quads: Vec<[i32; 3]> = map
                            .tiles
                            .iter()
                            .filter(|cell| cell[2] == index as i32)
                            .copied()
                            .collect();
                        if quads.is_empty() || budget < quads.len() * 6 {
                            continue;
                        }
                        budget -= quads.len() * 6;
                        let ([u0, v0], [u1, v1]) = tile.uv();
                        let color = std::array::from_fn(|k| tile.color[k] * map.color[k]);
                        let mut vertices = Vec::with_capacity(quads.len() * 6);
                        for [x, y, _] in quads {
                            let [a, b, c, d] = tile_corners(&grid, map.anchor, x, y);
                            let vertex = |point: Vec3, uv: [f32; 2]| EffectVertex {
                                position: matrix.transform_point3(point).to_array(),
                                shape: interaction,
                                color,
                                uv,
                            };
                            let (a, b, c, d) = (
                                vertex(a, [u0, v1]),
                                vertex(b, [u1, v1]),
                                vertex(c, [u1, v0]),
                                vertex(d, [u0, v0]),
                            );
                            vertices.extend([a, b, c, a, c, d]);
                        }
                        frame.sprites.push(SpriteBatch {
                            texture: image(&tile.image),
                            blend: EffectBlend::Alpha,
                            vertices,
                            ..Default::default()
                        });
                    }
                }
            }
            // A group is one thing, and where it is.
            let whose = key.first().map_or(id, |first| first.3);
            let whose = place(whose).or_else(|| place(id));
            let at = whose.map(|matrix| matrix.w_axis.truncate().to_array());
            for batch in &mut frame.sprites[from..] {
                (batch.order, batch.place, batch.after) = (order, at, true);
            }
        }
    }

    /// A Sprite Renderer's quad in its object's XY plane.
    #[cfg(feature = "render")]
    fn sprite_quad(
        &self,
        sprite: &SpriteRendererSettings,
        matrix: Mat4,
        texture: Option<u32>,
    ) -> Option<axiom_render::effects::SpriteBatch> {
        use axiom_render::effects::{sprite as flags, EffectBlend, EffectVertex, SpriteBatch};
        if !sprite.image.is_empty() && texture.is_none() {
            return None;
        }
        // One image's world size: its pixels over pixels per unit.
        let native = self
            .image_sizes
            .get(&sprite.image)
            .map(|[w, h]| {
                [
                    *w as f32 / sprite.pixels_per_unit,
                    *h as f32 / sprite.pixels_per_unit,
                ]
            })
            .unwrap_or([1.0, 1.0]);
        let size = if sprite.size[0] > 0.0 && sprite.size[1] > 0.0 {
            sprite.size
        } else {
            native
        };
        let mut shape = match sprite.mask_interaction {
            MaskInteraction::None => flags::NO_MASK,
            MaskInteraction::VisibleInsideMask => flags::VISIBLE_INSIDE,
            MaskInteraction::VisibleOutsideMask => flags::VISIBLE_OUTSIDE,
        };
        let (mut u1, mut v1) = (1.0, 1.0);
        if sprite.draw_mode == SpriteDrawMode::Tiled {
            shape += flags::REPEAT;
            u1 = size[0] / native[0].max(1e-4);
            v1 = size[1] / native[1].max(1e-4);
        }
        let (mut u0, mut v0) = (0.0, 0.0);
        if sprite.flip[0] {
            std::mem::swap(&mut u0, &mut u1);
        }
        if sprite.flip[1] {
            std::mem::swap(&mut v0, &mut v1);
        }
        let left = -sprite.pivot[0] * size[0];
        let bottom = -sprite.pivot[1] * size[1];
        let corner = |x: f32, y: f32, uv: [f32; 2]| EffectVertex {
            position: matrix.transform_point3(Vec3::new(x, y, 0.0)).to_array(),
            shape,
            color: sprite.color,
            uv,
        };
        let (right, top) = (left + size[0], bottom + size[1]);
        let a = corner(left, bottom, [u0, v1]);
        let b = corner(right, bottom, [u1, v1]);
        let c = corner(right, top, [u1, v0]);
        let d = corner(left, top, [u0, v0]);
        Some(SpriteBatch {
            texture,
            blend: EffectBlend::Alpha,
            vertices: vec![a, b, c, a, c, d],
            ..Default::default()
        })
    }

    #[cfg(feature = "render")]
    /// Video Players drawn on the camera's far or near plane.
    /// `inverse_view_projection` maps clip space to the world; `texture`
    /// gives each player's current frame (and its pixel size).
    pub fn fill_video_planes(
        &self,
        frame: &mut axiom_render::effects::EffectFrame,
        inverse_view_projection: Mat4,
        aspect: f32,
        texture: impl Fn(u32) -> Option<(u32, [u32; 2])>,
    ) {
        use axiom_render::effects::{sprite, EffectBlend, EffectVertex, SpriteBatch};
        for (&id, video) in &self.components.video_players {
            // Behind or before everything that lets something through.
            let (depth, order) = match video.render_mode {
                VideoRenderMode::CameraFarPlane => (0.99995, i32::MIN),
                VideoRenderMode::CameraNearPlane => (0.0005, i32::MAX),
                _ => continue,
            };
            let Some((handle, [width, height])) = texture(id) else {
                continue;
            };
            let ratio = width.max(1) as f32 / height.max(1) as f32;
            let (sx, sy) = match video.aspect {
                VideoAspect::Stretch => (1.0, 1.0),
                VideoAspect::FitInside if ratio > aspect => (1.0, aspect / ratio),
                VideoAspect::FitInside => (ratio / aspect, 1.0),
                VideoAspect::FitOutside if ratio > aspect => (ratio / aspect, 1.0),
                VideoAspect::FitOutside => (1.0, aspect / ratio),
            };
            let corner = |x: f32, y: f32, uv: [f32; 2]| {
                let point =
                    inverse_view_projection.project_point3(Vec3::new(x * sx, y * sy, depth));
                EffectVertex {
                    position: point.to_array(),
                    shape: sprite::NO_MASK,
                    color: [1.0, 1.0, 1.0, video.alpha],
                    uv,
                }
            };
            let [a, b, c, d] = [
                corner(-1.0, -1.0, [0.0, 1.0]),
                corner(1.0, -1.0, [1.0, 1.0]),
                corner(1.0, 1.0, [1.0, 0.0]),
                corner(-1.0, 1.0, [0.0, 0.0]),
            ];
            frame.sprites.push(SpriteBatch {
                texture: Some(handle),
                order,
                blend: EffectBlend::Alpha,
                vertices: vec![a, b, c, a, c, d],
                ..Default::default()
            });
        }
    }
}

/// The four corners (grid space) of a tile's quad in its cell: bottom
/// left, bottom right, top right, top left.
pub fn tile_corners(grid: &GridSettings, anchor: [f32; 2], x: i32, y: i32) -> [Vec3; 4] {
    let center = grid.cell_center([x, y, 0]);
    let half_x = grid.swizzle(Vec3::X * grid.cell_size[0] * 0.5);
    let half_y = grid.swizzle(Vec3::Y * grid.cell_size[1] * 0.5);
    let shift = half_x * (anchor[0] - 0.5) * 2.0 + half_y * (anchor[1] - 0.5) * 2.0;
    let middle = center + shift;
    [
        middle - half_x - half_y,
        middle + half_x - half_y,
        middle + half_x + half_y,
        middle - half_x + half_y,
    ]
}

/// The fill and edge triangles of a Sprite Shape (three points each).
fn shape_triangles(shape: &SpriteShapeSettings) -> (Vec<glam::Vec2>, Vec<glam::Vec2>) {
    use glam::Vec2;
    let mut outline = shape.outline();
    // Drop repeated points.
    outline.dedup_by(|a, b| a.distance(*b) < 1e-5);
    if shape.closed && outline.len() > 1 && outline[0].distance(outline[outline.len() - 1]) < 1e-5 {
        outline.pop();
    }
    let mut fill = Vec::new();
    if shape.closed && outline.len() >= 3 {
        for [a, b, c] in ear_clip(&outline) {
            fill.extend([outline[a], outline[b], outline[c]]);
        }
    }
    let mut edge = Vec::new();
    let count = outline.len();
    if count >= 2 && shape.edge_width > 0.0 {
        let half = shape.edge_width * 0.5;
        let normal = |a: Vec2, b: Vec2| (b - a).perp().normalize_or_zero();
        // Mitred offsets at each point.
        let offsets: Vec<Vec2> = (0..count)
            .map(|index| {
                let previous = if index > 0 {
                    Some(index - 1)
                } else if shape.closed {
                    Some(count - 1)
                } else {
                    None
                };
                let next = if index + 1 < count {
                    Some(index + 1)
                } else if shape.closed {
                    Some(0)
                } else {
                    None
                };
                let n1 = previous.map(|p| normal(outline[p], outline[index]));
                let n2 = next.map(|n| normal(outline[index], outline[n]));
                let n = match (n1, n2) {
                    (Some(a), Some(b)) => (a + b).normalize_or(a),
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => Vec2::ZERO,
                };
                let along = n1.or(n2).unwrap_or(n);
                let cos = n.dot(along).max(0.3);
                n * half / cos
            })
            .collect();
        let segments = if shape.closed { count } else { count - 1 };
        for index in 0..segments {
            let next = (index + 1) % count;
            let (a, b) = (outline[index], outline[next]);
            let (oa, ob) = (offsets[index], offsets[next]);
            let quad = [a + oa, b + ob, b - ob, a - oa];
            edge.extend([quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
        }
    }
    (fill, edge)
}

/// Triangles of a simple polygon (ear clipping), as point indices.
fn ear_clip(points: &[glam::Vec2]) -> Vec<[usize; 3]> {
    let area: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum();
    let mut order: Vec<usize> = (0..points.len()).collect();
    if area < 0.0 {
        order.reverse();
    }
    let cross = |a: glam::Vec2, b: glam::Vec2, c: glam::Vec2| (b - a).perp_dot(c - a);
    let inside = |p: glam::Vec2, a: glam::Vec2, b: glam::Vec2, c: glam::Vec2| {
        cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0
    };
    let mut out = Vec::with_capacity(points.len());
    let mut guard = 0;
    while order.len() > 3 && guard < points.len() * points.len() + 8 {
        guard += 1;
        let n = order.len();
        let mut clipped = false;
        for i in 0..n {
            let (ia, ib, ic) = (order[(i + n - 1) % n], order[i], order[(i + 1) % n]);
            let (a, b, c) = (points[ia], points[ib], points[ic]);
            if cross(a, b, c) <= 1e-9 {
                continue;
            }
            let blocked = order.iter().any(|&other| {
                other != ia && other != ib && other != ic && inside(points[other], a, b, c)
            });
            if !blocked {
                out.push([ia, ib, ic]);
                order.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Not simple (self-crossing): fan out what is left.
            for i in 1..order.len() - 1 {
                out.push([order[0], order[i], order[i + 1]]);
            }
            return out;
        }
    }
    if order.len() == 3 {
        out.push([order[0], order[1], order[2]]);
    }
    out
}

#[cfg(feature = "render")]
/// The post-processing a camera at `eye` sees: the scene's `base` with
/// the Volumes (placed by `world`) blended over it by priority.
pub fn volume_post(
    base: axiom_render::postprocess::PostSettings,
    volumes: &BTreeMap<u32, VolumeSettings>,
    mut world: impl FnMut(u32) -> Option<Mat4>,
    eye: Vec3,
) -> axiom_render::postprocess::PostSettings {
    let mut ordered: Vec<(&u32, &VolumeSettings)> = volumes.iter().collect();
    ordered.sort_by(|a, b| a.1.priority.total_cmp(&b.1.priority));
    let mut out = base;
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    for (&id, volume) in ordered {
        let Some(matrix) = world(id) else { continue };
        let t = volume.influence(matrix, eye);
        if t <= 0.0 {
            continue;
        }
        out.enabled = true;
        if let Some(value) = volume.exposure_ev {
            out.exposure_ev = lerp(out.exposure_ev, value, t);
        }
        if let Some(value) = volume.bloom_threshold {
            out.threshold = lerp(out.threshold, value, t);
        }
        if let Some(value) = volume.bloom_strength {
            out.strength = lerp(out.strength, value, t);
            out.bloom = out.bloom || value > 0.0;
        }
        if let Some(value) = volume.saturation {
            out.saturation = lerp(out.saturation, value, t);
        }
        if let Some(value) = volume.contrast {
            out.contrast = lerp(out.contrast, value, t);
        }
        if let Some(value) = volume.color_filter {
            for (channel, target) in out.color_filter.iter_mut().zip(value) {
                *channel = lerp(*channel, target, t);
            }
        }
        if let Some(value) = volume.vignette {
            out.vignette = lerp(out.vignette, value, t);
        }
        if let Some(value) = volume.tone_mapping {
            out.blend_tone(value.into(), t);
        }
    }
    out
}

/// Projector images loaded into a renderer, by project path. Images are
/// decoded once when a path first appears, never per frame.
#[cfg(feature = "render")]
#[derive(Default)]
pub struct EffectTextures {
    loaded: BTreeMap<String, u32>,
    /// Pixel size of each loaded image.
    sizes: BTreeMap<String, [u32; 2]>,
    /// Images that did not load, with the file's modification time then
    /// (they are tried again when the file changes or appears).
    failed: BTreeMap<String, Option<std::time::SystemTime>>,
    /// Images left out as of the last message about them.
    left_out: usize,
    /// Small copies of the pictures of skies, for what reflects them.
    panoramas: BTreeMap<String, std::sync::Arc<axiom_render::environment::Panorama>>,
}

/// Modification time of a project file (None when it is missing).
#[cfg(feature = "render")]
pub fn file_stamp(root: &std::path::Path, path: &str) -> Option<std::time::SystemTime> {
    let file = root.join(path);
    std::fs::metadata(file).ok()?.modified().ok()
}

#[cfg(feature = "render")]
impl EffectTextures {
    /// Pixel sizes of the loaded images (Sprite Renderers size by them).
    pub fn sizes(&self) -> &BTreeMap<String, [u32; 2]> {
        &self.sizes
    }

    /// Load new images of `components` and `others` (the images of
    /// particles) from `root` and release unused ones.
    /// Returns a message for each image that could not be loaded (once).
    pub fn sync<'a>(
        &mut self,
        renderer: &mut dyn axiom_render::gpu3d::TextureTaker,
        root: &std::path::Path,
        components: &'a EffectComponents,
        others: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut wanted = components.images();
        wanted.extend(others);
        let stale: Vec<String> = self
            .loaded
            .keys()
            .filter(|path| !wanted.contains(path.as_str()))
            .cloned()
            .collect();
        for path in stale {
            if let Some(handle) = self.loaded.remove(&path) {
                let _ = renderer.unload_effect_texture(handle);
            }
            self.sizes.remove(&path);
        }
        self.failed.retain(|path, stamp| {
            wanted.contains(path.as_str()) && file_stamp(root, path) == *stamp
        });
        let mut errors = Vec::new();
        let mut left_out = 0;
        let skies: std::collections::BTreeSet<&str> = (components.skyboxes.values())
            .filter(|sky| sky.mode == SkyMode::Panorama)
            .map(|sky| sky.image.as_str())
            .collect();
        self.panoramas
            .retain(|path, _| skies.contains(path.as_str()));
        for path in wanted {
            // One that was loaded before a sky had it is loaded anew.
            if skies.contains(path) && !self.panoramas.contains_key(path) {
                if let Some(handle) = self.loaded.remove(path) {
                    let _ = renderer.unload_effect_texture(handle);
                    self.sizes.remove(path);
                }
            }
            if self.loaded.contains_key(path) || self.failed.contains_key(path) {
                continue;
            }
            if self.loaded.len() >= MAX_EFFECT_IMAGES {
                left_out += 1;
                continue;
            }
            let loaded = axiom_assets::surfaces::resource_path(root, path)
                .and_then(|file| {
                    let bytes = std::fs::read(&file).map_err(|error| Error(error.to_string()))?;
                    axiom_assets::decode_texture(&bytes)
                })
                .and_then(|texture| {
                    let size = [texture.width, texture.height];
                    if skies.contains(path) {
                        let small = axiom_render::environment::Panorama::new(&texture);
                        self.panoramas.insert(path.to_string(), small.into());
                    }
                    renderer
                        .upload_effect_texture(&texture)
                        .map(|handle| (handle, size))
                });
            match loaded {
                Ok((handle, size)) => {
                    self.loaded.insert(path.to_string(), handle);
                    self.sizes.insert(path.to_string(), size);
                }
                Err(error) => {
                    self.failed.insert(path.to_string(), file_stamp(root, path));
                    errors.push(format!("image {path}: {error}"));
                }
            }
        }
        if left_out > 0 && left_out != self.left_out {
            errors.push(format!(
                "{left_out} images are not shown: sprites and other effects of a scene use at most {MAX_EFFECT_IMAGES} different ones"
            ));
        }
        self.left_out = left_out;
        errors
    }

    pub fn get(&self, path: &str) -> Option<u32> {
        self.loaded.get(path).copied()
    }
}

/// What the camera of a game shows behind the scene: a colour, or its sky.
#[cfg(feature = "render")]
pub fn surroundings(
    effects: &SceneEffects,
    textures: &EffectTextures,
    camera: Option<u32>,
    background: Option<[f32; 3]>,
) -> axiom_render::environment::Surroundings {
    use axiom_render::environment::Surroundings;
    if let Some(color) = background {
        return Surroundings::Color(color);
    }
    let mut panorama = None;
    let sky = effects.sky(camera, |path| {
        panorama = textures.panoramas.get(path).cloned();
        textures.get(path)
    });
    Surroundings::Sky(sky, panorama)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame that took seconds is one step like others, in every host.
    #[test]
    fn a_long_frame_is_a_step_every_effect_takes() {
        for (elapsed, step) in [
            (0.016, 0.016),
            (1.5, LONGEST_STEP),
            (1e300, LONGEST_STEP),
            (f64::NAN, 0.0),
            (-1.0, 0.0),
        ] {
            assert_eq!(frame_step(elapsed), step);
        }
    }
    use serde_json::json;

    /// A camera on the Z axis that looks along it.
    #[cfg(feature = "render")]
    fn view(eye: f32, target: f32) -> axiom_render::scene3d::Camera3d {
        axiom_render::scene3d::Camera3d {
            eye: [0.0, 0.0, eye],
            target: [0.0, 0.0, target],
            ..Default::default()
        }
    }

    #[test]
    fn too_many_different_images_are_refused_by_checks() {
        let mut components = EffectComponents::default();
        for id in 0..MAX_EFFECT_IMAGES as u32 + 1 {
            let image = format!("Pictures/{id}.png");
            let sprite = Some(Some(json!({ "image": image })));
            components
                .set(id + 1, EffectKind::SpriteRenderer, sprite)
                .unwrap();
        }
        components.validate(|_| true).unwrap();
        let error = components.validate_images([]).unwrap_err().to_string();
        assert!(error.contains("257") && error.contains("256"), "{error}");
        // The same picture on many sprites counts once.
        components.sprite_renderers.get_mut(&1).unwrap().image = "Pictures/9.png".into();
        components.validate_images([]).unwrap();
    }

    #[test]
    fn components_are_set_validated_and_removed_by_kind() {
        let mut components = EffectComponents::default();
        assert!(components.is_empty());
        for kind in EffectKind::ALL {
            components.set(3, kind, Some(None)).unwrap();
            assert!(components.has(3, kind));
            assert_eq!(EffectKind::parse(kind.name()), Some(kind));
            assert!(components.get(3, kind).is_some());
        }
        assert_eq!(components.kinds(3).len(), EffectKind::ALL.len());
        components
            .set(3, EffectKind::Halo, Some(Some(json!({"size": 2.5}))))
            .unwrap();
        assert_eq!(components.halos[&3].size, 2.5);
        assert!(components
            .set(3, EffectKind::Halo, Some(Some(json!({"size": -1.0}))))
            .is_err());
        assert!(components
            .set(3, EffectKind::Halo, Some(Some(json!({"bogus": 1}))))
            .is_err());
        assert!(components
            .set(
                3,
                EffectKind::Line,
                Some(Some(json!({"points": [[0, 0, 0]]})))
            )
            .is_err());
        assert!(components
            .set(
                3,
                EffectKind::Projector,
                Some(Some(
                    json!({"shape": "texture", "texture": "../secret.png"})
                ))
            )
            .is_err());
        components.validate(|id| id == 3).unwrap();
        assert!(components.validate(|_| false).is_err());
        let moved = components.rekey(|id| (id == 3).then_some(9));
        assert_eq!(moved.objects().into_iter().collect::<Vec<_>>(), [9]);
        components.set(3, EffectKind::Trail, None).unwrap();
        assert!(components.set(3, EffectKind::Trail, None).is_err());
        components.remove_object(3);
        assert!(components.is_empty());
        // Saved JSON leaves out empty kinds.
        let mut one = EffectComponents::default();
        one.set(1, EffectKind::Halo, Some(None)).unwrap();
        let text = serde_json::to_string(&one).unwrap();
        assert!(text.contains("halos") && !text.contains("trails"));
    }

    #[test]
    fn trails_follow_motion_and_fade_and_effects_spawn_at_their_rate() {
        let mut components = EffectComponents::default();
        components.set(1, EffectKind::Trail, Some(None)).unwrap();
        components
            .set(
                2,
                EffectKind::VisualEffect,
                Some(Some(json!({"rate": 100.0, "burst": 50}))),
            )
            .unwrap();
        let mut effects = SceneEffects::default();
        effects.sync(&components).unwrap();
        let mut x = 0.0;
        for _ in 0..10 {
            x += 0.5;
            let at = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
            effects.update(0.05, |_| Some(at), |_| true);
        }
        assert_eq!(effects.trails[&1].points.len(), 10);
        // Standing still adds nothing; after `time` seconds all points fade.
        let at = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        for _ in 0..30 {
            effects.update(0.05, |_| Some(at), |_| true);
        }
        assert!(effects.trails[&1].points.len() <= 1);
        // 50 burst + 100/s for 2 s, not yet taken by a renderer step.
        assert_eq!(effects.pending_particles(), 250);
        effects.restart();
        assert_eq!(effects.pending_particles(), 50, "the burst again");
        effects.play(2, false);
        effects.update(1.0, |_| Some(at), |_| true);
        assert_eq!(effects.pending_particles(), 50, "stopped: no new spawns");
        // Changed settings start the effect over; removed ones go.
        components.trails.clear();
        effects.sync(&components).unwrap();
        assert!(effects.trails.is_empty());
    }

    #[cfg(feature = "render")]
    #[test]
    fn views_get_halos_lines_trails_projectors_and_flares() {
        let mut components = EffectComponents::default();
        for kind in EffectKind::ALL {
            components.set(1, kind, Some(None)).unwrap();
        }
        components
            .set(
                2,
                EffectKind::Projector,
                Some(Some(
                    json!({"shape": "texture", "texture": "Textures/a.png"}),
                )),
            )
            .unwrap();
        let mut effects = SceneEffects::default();
        effects.sync(&components).unwrap();
        let at = |x: f32| Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        effects.update(0.1, |_| Some(at(0.0)), |_| true);
        effects.update(0.1, |_| Some(at(1.0)), |_| true);
        let mut steps = Vec::new();
        effects.visual_effect_steps(|_| Some(at(1.0)), &mut steps);
        assert_eq!(steps.len(), 1);
        assert!(steps[0].restart && steps[0].spawn > 0);
        steps[0].validate().unwrap();
        let mut frame = axiom_render::effects::EffectFrame::default();
        effects.fill(
            &mut frame,
            &view(10.0, 0.0),
            |id| Some(at(id as f32)),
            |_| None,
        );
        frame.validate().unwrap();
        // Halo (6) and trail (2 segments) are additive or alpha by blend.
        assert_eq!(frame.additive.len(), 6, "the halo");
        assert_eq!(
            frame.alpha.len(),
            6 + 6,
            "a line segment and a trail segment"
        );
        assert_eq!(frame.flares.len(), 1);
        assert_eq!(
            frame.projectors.len(),
            2,
            "the plain decal; the textured projector waits for its image"
        );
        assert_eq!(frame.visual_effects, [1]);
    }

    #[cfg(feature = "render")]
    #[test]
    fn rendering_components_sort_sprites_pick_lods_skies_flares_and_decals() {
        let mut components = EffectComponents::default();
        // Sprites: 3 inside a group ordered -5 draws before 2 (order 0).
        let sprite = |order: i32, flip: bool| json!({"image": "Sprites/hero.png", "order_in_layer": order, "flip": [flip, false], "pivot": [0.0, 0.0]});
        components
            .set(2, EffectKind::SpriteRenderer, Some(Some(sprite(0, false))))
            .unwrap();
        components
            .set(3, EffectKind::SpriteRenderer, Some(Some(sprite(10, true))))
            .unwrap();
        components
            .set(
                4,
                EffectKind::SortingGroup,
                Some(Some(json!({"order_in_layer": -5}))),
            )
            .unwrap();
        components
            .set(
                5,
                EffectKind::LodGroup,
                Some(Some(json!({"size": 2.0, "levels": [
                    {"height": 0.5, "renderers": [6]},
                    {"height": 0.1, "renderers": [7]}
                ]}))),
            )
            .unwrap();
        assert!(
            components
                .set(
                    5,
                    EffectKind::LodGroup,
                    Some(Some(json!({"levels": [{"height": 0.1}, {"height": 0.5}]}))),
                )
                .is_err(),
            "heights must fall"
        );
        components
            .set(8, EffectKind::LensFlare, Some(None))
            .unwrap();
        components
            .set(9, EffectKind::FlareLayer, Some(None))
            .unwrap();
        components
            .set(
                9,
                EffectKind::Skybox,
                Some(Some(json!({"top": [1.0, 0.0, 0.0], "rotation": 90.0}))),
            )
            .unwrap();
        components
            .set(
                10,
                EffectKind::DecalProjector,
                Some(Some(
                    json!({"size": [2.0, 1.0, 4.0], "tiling": [2.0, 3.0], "opacity": 0.5}),
                )),
            )
            .unwrap();
        let mut effects = SceneEffects::default();
        effects.sync(&components).unwrap();
        effects.set_parents(BTreeMap::from([(3, 4)]));
        effects.set_image_sizes(&BTreeMap::from([(
            "Sprites/hero.png".to_owned(),
            [200, 100],
        )]));
        let at = |x: f32| Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        let mut frame = axiom_render::effects::EffectFrame::default();
        let fill = |effects: &SceneEffects, frame: &mut axiom_render::effects::EffectFrame| {
            frame.clear();
            effects.fill(
                frame,
                &view(10.0, 0.0),
                |id| Some(at(id as f32)),
                |_| Some(7),
            );
            frame.validate().unwrap();
        };
        fill(&effects, &mut frame);
        // Sorted: the grouped sprite (3) first, flipped; 2 m × 1 m from
        // its pixels.
        assert_eq!(frame.sprites.len(), 2);
        let first = &frame.sprites[0].vertices;
        assert_eq!(first[0].position, [3.0, 0.0, 0.0]);
        assert_eq!(first[1].position, [5.0, 0.0, 0.0]);
        assert_eq!(first[2].position, [5.0, 1.0, 0.0]);
        assert_eq!(first[0].uv, [1.0, 1.0], "flipped horizontally");
        assert_eq!(frame.sprites[1].vertices[0].position, [2.0, 0.0, 0.0]);
        // The decal: alpha, tiled, half opacity.
        assert_eq!(frame.projectors.len(), 1);
        assert_eq!(frame.projectors[0].uv, [2.0, 3.0, 0.0, 0.0]);
        assert_eq!(frame.projectors[0].color[3], 0.5);
        // Flares: the scene view shows them; a camera needs a Flare Layer.
        assert_eq!(frame.flares.len(), 1);
        effects.set_view_camera(Some(1));
        fill(&effects, &mut frame);
        assert!(frame.flares.is_empty());
        effects.set_view_camera(Some(9));
        fill(&effects, &mut frame);
        assert_eq!(frame.flares.len(), 1);
        // Skies: the camera's Skybox, else the default gradient.
        let sky = effects.sky(Some(9), |_| None);
        assert_eq!(sky.top, [1.0, 0.0, 0.0]);
        assert!((sky.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert_eq!(
            effects.sky(Some(1), |_| None).top,
            SkyboxSettings::default().top
        );
        // LOD: near shows level 0, farther level 1, far away nothing.
        let hidden = |distance: f32| {
            let camera = axiom_render::scene3d::Camera3d {
                eye: [5.0, 0.0, distance],
                fov_degrees: 60.0,
                ..Default::default()
            };
            effects.lod_hidden(&camera, |id| Some(at(id as f32)))
        };
        assert_eq!(hidden(1.0), [7].into());
        assert_eq!(hidden(5.0), [6].into());
        assert_eq!(hidden(100.0), [6, 7].into());
        // Light Anchor: 5 m away, 30° up, facing the target.
        let (position, rotation) = LightAnchorSettings::default().pose(Vec3::new(1.0, 0.0, 0.0));
        assert!(
            (position - Vec3::new(1.0, 2.5, 4.330)).length() < 1e-3,
            "{position}"
        );
        let facing = rotation * Vec3::NEG_Z;
        assert!((facing - (Vec3::new(1.0, 0.0, 0.0) - position).normalize()).length() < 1e-4);
        // Copies follow their references.
        let copy = components.rekey(|id| Some(id + 100));
        assert_eq!(copy.lod_groups[&105].levels[0].renderers, [106]);
    }

    #[test]
    fn sprite_shapes_are_filled_and_edged() {
        let square = SpriteShapeSettings::default();
        let (fill, edge) = shape_triangles(&square);
        assert_eq!(fill.len(), 6, "two triangles");
        assert_eq!(edge.len(), 24, "four edge quads");
        // A concave L shape still fills with its area.
        let l_shape = SpriteShapeSettings {
            points: vec![
                [0.0, 0.0],
                [2.0, 0.0],
                [2.0, 1.0],
                [1.0, 1.0],
                [1.0, 2.0],
                [0.0, 2.0],
            ],
            ..Default::default()
        };
        let (fill, _) = shape_triangles(&l_shape);
        let area: f32 = fill
            .chunks(3)
            .map(|t| ((t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5).abs())
            .sum();
        assert!((area - 3.0).abs() < 1e-4, "{area}");
        let smooth = SpriteShapeSettings {
            smooth: true,
            ..Default::default()
        };
        assert_eq!(smooth.outline().len(), 32);
        let open = SpriteShapeSettings {
            closed: false,
            ..Default::default()
        };
        assert!(
            shape_triangles(&open).0.is_empty(),
            "open shapes are not filled"
        );
    }

    #[test]
    fn force_fields_wind_volumes_terrains_and_grids() {
        let field = ForceFieldSettings::default();
        let pull = field.force(Vec3::new(2.0, 0.0, 0.0), Vec3::ZERO).unwrap();
        assert!(pull.x < 0.0, "towards the centre: {pull}");
        assert!(field.force(Vec3::new(9.0, 0.0, 0.0), Vec3::ZERO).is_none());
        let wind = WindZoneSettings {
            turbulence: 0.0,
            pulse_magnitude: 0.0,
            ..Default::default()
        };
        let blow = wind.force(Mat4::IDENTITY, Vec3::ZERO, 0.0).unwrap();
        assert!((blow - Vec3::Z).length() < 1e-5);
        let local = VolumeSettings {
            global: false,
            blend_distance: 2.0,
            ..Default::default()
        };
        assert_eq!(local.influence(Mat4::IDENTITY, Vec3::ZERO), 1.0);
        assert!((local.influence(Mat4::IDENTITY, Vec3::new(6.0, 0.0, 0.0)) - 0.5).abs() < 1e-4);
        assert_eq!(
            local.influence(Mat4::IDENTITY, Vec3::new(9.0, 0.0, 0.0)),
            0.0
        );
        #[cfg(feature = "render")]
        {
            let base = axiom_render::postprocess::PostSettings::default();
            let volumes = BTreeMap::from([(1, VolumeSettings::default())]);
            let post = volume_post(base, &volumes, |_| Some(Mat4::IDENTITY), Vec3::ZERO);
            assert!(post.enabled && (post.saturation - 1.2).abs() < 1e-5);
            assert_eq!(post.tones(), [0.0, 1.0, 0.0], "as before");
            let half = |tone_mapping| VolumeSettings {
                weight: 0.5,
                tone_mapping: Some(tone_mapping),
                ..Default::default()
            };
            let volumes = BTreeMap::from([(1, half(ToneMapping::None))]);
            let post = volume_post(base, &volumes, |_| Some(Mat4::IDENTITY), Vec3::ZERO);
            assert_eq!(post.tones(), [0.5, 0.5, 0.0]);
        }
        let terrain = TerrainSettings {
            resolution: 9,
            ..Default::default()
        };
        let heights = terrain.heights(None);
        assert_eq!(heights.len(), 81);
        assert!(
            heights.iter().any(|h| *h > 0.05) && heights.iter().all(|h| (0.0..=1.0).contains(h))
        );
        assert_eq!(
            heights,
            terrain.heights(None),
            "the same seed, the same hills"
        );
        let image = [0.0, 1.0, 0.0, 1.0];
        let mapped = TerrainSettings {
            resolution: 9,
            source: TerrainSource::Heightmap,
            ..Default::default()
        }
        .heights(Some((2, 2, &image)));
        assert_eq!((mapped[0], mapped[8]), (0.0, 1.0));
        let grid = GridSettings::default();
        assert_eq!(grid.cell_center([2, 3, 0]), Vec3::new(2.5, 3.5, 0.0));
        assert_eq!(grid.cell_of(Vec3::new(2.2, 3.9, 0.0)), [2, 3, 0]);
        let hexes = GridSettings {
            layout: CellLayout::Hexagon,
            ..Default::default()
        };
        let center = hexes.cell_center([1, 1, 0]);
        assert_eq!(hexes.cell_of(center), [1, 1, 0]);
    }

    #[cfg(feature = "render")]
    #[test]
    fn flat_things_are_drawn_by_group_order_and_distance_whatever_they_are() {
        let mut components = EffectComponents::default();
        // The red part of each one's colour tells which it is.
        let color = |id: u32| [id as f32 / 100.0, 1.0, 1.0, 1.0];
        let mut add = |id: u32, kind: EffectKind, mut settings: serde_json::Value| {
            let key = match kind {
                EffectKind::SpriteShape => "fill_color",
                _ => "color",
            };
            if !matches!(kind, EffectKind::TilemapRenderer | EffectKind::SortingGroup) {
                settings[key] = json!(color(id));
            }
            components.set(id, kind, Some(Some(settings))).unwrap();
        };
        let shape = json!({"edge_width": 0.0});
        add(1, EffectKind::SpriteRenderer, json!({}));
        add(2, EffectKind::Billboard, json!({}));
        add(3, EffectKind::SpriteShape, shape.clone());
        add(
            4,
            EffectKind::Tilemap,
            json!({"palette": [{"image": "", "color": [1.0, 1.0, 1.0, 1.0]}], "tiles": [[0, 0, 0]]}),
        );
        add(4, EffectKind::TilemapRenderer, json!({}));
        add(5, EffectKind::SpriteRenderer, json!({"order_in_layer": -1}));
        add(6, EffectKind::SortingGroup, json!({"order_in_layer": 0}));
        add(7, EffectKind::SpriteRenderer, json!({}));
        add(8, EffectKind::SpriteShape, shape);
        add(9, EffectKind::TextMesh, json!({}));
        let mut effects = SceneEffects::default();
        effects.sync(&components).unwrap();
        effects.set_parents(BTreeMap::from([(7, 6), (8, 6)]));
        // Where each is along the way the camera looks (−Z).
        let drawn = |effects: &SceneEffects, z: [f32; 9], eye: f32| {
            let mut frame = axiom_render::effects::EffectFrame::default();
            effects.fill_with_texts(
                &mut frame,
                &view(eye, eye - eye.signum()),
                |id| Some(Mat4::from_translation(Vec3::Z * *z.get(id as usize - 1)?)),
                |_| None,
                |id| {
                    let vertex = axiom_render::effects::EffectVertex {
                        position: [0.0; 3],
                        shape: 0.0,
                        color: color(id),
                        uv: [0.0; 2],
                    };
                    Some(axiom_render::effects::SpriteBatch {
                        texture: None,
                        blend: axiom_render::effects::EffectBlend::Alpha,
                        vertices: vec![vertex; 6],
                        ..Default::default()
                    })
                },
            );
            let ids = frame.sprites.iter();
            ids.map(|batch| (batch.vertices[0].color[0] * 100.0).round() as u32)
                .collect::<Vec<_>>()
        };
        let mut z = [0.0, 1.0, 2.0, 3.0, 9.0, 1.5, 8.0, -8.0, 2.5];
        // 5 has the lowest order; the group goes as one, by its own place.
        assert_eq!(drawn(&effects, z, 20.0), [5, 1, 2, 8, 7, 3, 9, 4]);
        // From behind the other way round.
        assert_eq!(drawn(&effects, z, -20.0), [5, 4, 9, 3, 7, 8, 2, 1]);
        z[0] = 5.0;
        assert_eq!(drawn(&effects, z, 20.0), [5, 2, 8, 7, 3, 9, 4, 1]);
        // Those that are not drawn now are left out, one of a group too.
        effects.set_hidden([1, 4, 8, 9].into());
        assert_eq!(drawn(&effects, z, 20.0), [5, 2, 7, 3]);
        effects.set_hidden(Default::default());
        // On one plane: always the same order, wherever the camera is.
        z = [0.0; 9];
        let flat = drawn(&effects, z, 20.0);
        assert_eq!(flat, drawn(&effects, z, 33.3));
        assert_eq!(flat, [5, 2, 3, 4, 1, 9, 8, 7]);
    }
}
