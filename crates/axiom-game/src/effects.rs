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
pub const MAX_HALOS: usize = 64;
pub const MAX_LENS_FLARES: usize = 16;
pub const MAX_LINES: usize = 64;
pub const MAX_TRAILS: usize = 64;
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

/// A project-relative path without parent steps, drive letters or roots.
fn axiom_assets_path(path: &str) -> Result<()> {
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

/// The kinds of effect component, with their command names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EffectKind {
    Halo,
    LensFlare,
    Line,
    Trail,
    Projector,
    VisualEffect,
}

impl EffectKind {
    pub const ALL: [EffectKind; 6] = [
        EffectKind::Halo,
        EffectKind::LensFlare,
        EffectKind::Line,
        EffectKind::Trail,
        EffectKind::Projector,
        EffectKind::VisualEffect,
    ];

    pub fn name(self) -> &'static str {
        match self {
            EffectKind::Halo => "halo",
            EffectKind::LensFlare => "lens_flare",
            EffectKind::Line => "line_renderer",
            EffectKind::Trail => "trail_renderer",
            EffectKind::Projector => "projector",
            EffectKind::VisualEffect => "visual_effect",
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
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn limit(self) -> usize {
        match self {
            EffectKind::Halo => MAX_HALOS,
            EffectKind::LensFlare => MAX_LENS_FLARES,
            EffectKind::Line => MAX_LINES,
            EffectKind::Trail => MAX_TRAILS,
            EffectKind::Projector => MAX_PROJECTORS,
            EffectKind::VisualEffect => MAX_VISUAL_EFFECTS,
        }
    }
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

    fn count(&self, kind: EffectKind) -> usize {
        match kind {
            EffectKind::Halo => self.halos.len(),
            EffectKind::LensFlare => self.lens_flares.len(),
            EffectKind::Line => self.lines.len(),
            EffectKind::Trail => self.trails.len(),
            EffectKind::Projector => self.projectors.len(),
            EffectKind::VisualEffect => self.visual_effects.len(),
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
    }

    /// Keep only the objects `keep` accepts.
    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.halos.retain(|id, _| keep(*id));
        self.lens_flares.retain(|id, _| keep(*id));
        self.lines.retain(|id, _| keep(*id));
        self.trails.retain(|id, _| keep(*id));
        self.projectors.retain(|id, _| keep(*id));
        self.visual_effects.retain(|id, _| keep(*id));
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
        }
    }

    /// Limits and settings; `known` says whether an object id exists.
    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        for kind in EffectKind::ALL {
            if self.count(kind) > kind.limit() {
                return Err(Error(format!(
                    "a scene can have at most {} {} components",
                    kind.limit(),
                    kind.title()
                )));
            }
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
            .try_for_each(VisualEffectSettings::validate)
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
    /// Effects stepped last (drawn in views).
    running: Vec<u32>,
    time: f32,
    epoch: Option<u64>,
}

impl SceneEffects {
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
        self.components = components.clone();
        Ok(())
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
    pub fn follow_epoch(&mut self, epoch: u64) {
        if self.epoch.replace(epoch).is_some_and(|old| old != epoch) {
            self.restart();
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
            dt.clamp(0.0, 0.25)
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
        eye: Vec3,
        target: Vec3,
        mut world: impl FnMut(u32) -> Option<Mat4>,
        texture: impl Fn(&str) -> Option<u32>,
    ) {
        use axiom_render::effects::{
            camera_axes, projector_matrix, shape, EffectBlend, FlareDraw, ProjectorDraw,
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
        let axes = camera_axes(eye, target);
        for (&id, halo) in &self.components.halos {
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
        for (&id, flare) in &self.components.lens_flares {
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
            });
        }
        frame.visual_effects.extend(self.running.iter().copied());
    }
}

/// Projector images loaded into a renderer, by project path. Images are
/// decoded once when a path first appears, never per frame.
#[cfg(feature = "render")]
#[derive(Default)]
pub struct EffectTextures {
    loaded: BTreeMap<String, u32>,
    failed: BTreeMap<String, String>,
}

#[cfg(feature = "render")]
impl EffectTextures {
    /// Load new projector images from `root` and release unused ones.
    /// Returns a message for each image that could not be loaded (once).
    pub fn sync(
        &mut self,
        renderer: &mut axiom_render::gpu3d::Renderer3d,
        root: &std::path::Path,
        components: &EffectComponents,
    ) -> Vec<String> {
        let wanted: std::collections::BTreeSet<&str> = components
            .projectors
            .values()
            .filter(|projector| projector.shape == ProjectorShape::Texture)
            .map(|projector| projector.texture.as_str())
            .collect();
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
        }
        self.failed.retain(|path, _| wanted.contains(path.as_str()));
        let mut errors = Vec::new();
        for path in wanted {
            if self.loaded.contains_key(path) || self.failed.contains_key(path) {
                continue;
            }
            let loaded = axiom_assets::surfaces::resource_path(root, path)
                .and_then(|file| {
                    let bytes = std::fs::read(&file).map_err(|error| Error(error.to_string()))?;
                    axiom_assets::decode_texture(&bytes)
                })
                .and_then(|texture| renderer.upload_effect_texture(&texture));
            match loaded {
                Ok(handle) => {
                    self.loaded.insert(path.to_string(), handle);
                }
                Err(error) => {
                    let message = format!("projector image {path}: {error}");
                    self.failed.insert(path.to_string(), message.clone());
                    errors.push(message);
                }
            }
        }
        errors
    }

    pub fn get(&self, path: &str) -> Option<u32> {
        self.loaded.get(path).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert_eq!(components.kinds(3).len(), 6);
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
            Vec3::new(0.0, 0.0, 10.0),
            Vec3::ZERO,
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
            1,
            "the textured one waits for its image"
        );
        assert_eq!(frame.visual_effects, [1]);
    }
}
