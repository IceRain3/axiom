//! Transparent effects drawn after the opaque scene: glows (Halo), ribbons
//! (Line and Trail Renderer), lens flares, projectors (decals) and GPU
//! particle effects (Visual Effect). This module is plain data and CPU
//! geometry helpers; `gpu3d` draws an [`EffectFrame`] that a host fills
//! once per view before rendering it. Nothing here allocates per vertex or
//! serializes anything per frame.
use axiom_core::{Error, Result};
use glam::{Mat4, Vec3};

/// Most vertices of one frame's effect triangles (each blend mode).
pub const MAX_EFFECT_VERTICES: usize = 131_072;
/// Most lens flares drawn in one frame.
pub const MAX_FLARES: usize = 16;
/// Most projectors drawn in one frame.
pub const MAX_PROJECTORS: usize = 32;
/// Most Visual Effects alive in one renderer.
pub const MAX_VISUAL_EFFECTS: usize = 16;
/// Most particles of one Visual Effect.
pub const MAX_VISUAL_EFFECT_CAPACITY: u32 = 131_072;
/// Most effect textures loaded in one renderer: the images of a scene's
/// effects and UI, video frames and font atlases. Each of them has a lower
/// limit of its own, so that many images never leave a text without its font.
pub const MAX_EFFECT_TEXTURES: usize = 640;

/// Fragment shape of an [`EffectVertex`] (its `shape` field).
pub mod shape {
    /// Flat colour.
    pub const SOLID: f32 = 0.0;
    /// A soft round glow: bright centre fading to the quad's edge.
    pub const GLOW: f32 = 1.0;
    /// A ribbon fading across its width (v from 0 to 1).
    pub const RIBBON: f32 = 2.0;
    /// A thin soft ring.
    pub const RING: f32 = 3.0;
    /// A disc with a soft rim (lens-flare ghosts).
    pub const DISC: f32 = 4.0;
}

/// One vertex of an effect triangle, in world space (in clip space for
/// lens flares). `uv` runs 0..1 across the quad or ribbon.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct EffectVertex {
    pub position: [f32; 3],
    pub shape: f32,
    /// Linear colour; values above 1 bloom with HDR post-processing.
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

/// A corner of a screen-space triangle (UI drawn over the finished
/// image, after post-processing).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct ScreenVertex {
    /// Pixels from the viewport's top-left corner.
    pub position: [f32; 2],
    pub uv: [f32; 2],
    /// Display (sRGB) colour and opacity, multiplied with the texture.
    pub color: [f32; 4],
    /// Where it is in the mask ([`ScreenBatch::mask`]).
    pub mask: [f32; 2],
}

/// Screen-space triangles sharing one effect texture (none: plain colour),
/// clipped to `clip` (x, y, width, height in viewport pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenBatch {
    pub texture: Option<u32>,
    /// A picture that is drawn only as far as this one is there; none: all.
    pub mask: Option<u32>,
    pub clip: Option<[u32; 4]>,
    pub vertices: Vec<ScreenVertex>,
}

/// Batches that stay as they are for many frames: the card keeps them, and
/// gets only what is different later.
#[derive(Debug, Clone)]
pub struct ScreenLayer {
    pub(crate) id: u64,
    pub(crate) base: std::sync::Arc<ScreenBase>,
    /// Vertices that are others now, by where they begin.
    pub(crate) patches: std::collections::BTreeMap<u32, (u64, Vec<ScreenVertex>)>,
}

/// Vertices of a layer that are drawn at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScreenRun {
    pub texture: Option<u32>,
    pub mask: Option<u32>,
    pub clip: Option<[u32; 4]>,
    pub count: u32,
}

impl From<&ScreenBatch> for ScreenRun {
    fn from(batch: &ScreenBatch) -> Self {
        Self {
            texture: batch.texture,
            mask: batch.mask,
            clip: batch.clip,
            count: batch.vertices.len() as u32,
        }
    }
}

#[derive(Debug)]
pub(crate) struct ScreenBase {
    #[cfg_attr(not(feature = "gpu"), expect(dead_code))]
    pub id: u64,
    /// The picture, the clip and how many vertices of each draw.
    pub runs: Vec<ScreenRun>,
    pub vertices: Vec<ScreenVertex>,
}

fn layer_number() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl ScreenLayer {
    pub fn new(batches: &[ScreenBatch]) -> Result<Self> {
        check_screen(batches, 0)?;
        let runs = batches.iter().filter(|batch| !batch.vertices.is_empty());
        let runs = runs.map(ScreenRun::from);
        let count = batches.iter().map(|batch| batch.vertices.len()).sum();
        let mut vertices = Vec::with_capacity(count);
        for batch in batches {
            vertices.extend_from_slice(&batch.vertices);
        }
        Ok(Self {
            id: layer_number(),
            base: std::sync::Arc::new(ScreenBase {
                id: layer_number(),
                runs: runs.collect(),
                vertices,
            }),
            patches: Default::default(),
        })
    }

    pub fn draws(&self) -> usize {
        self.base.runs.len()
    }

    pub(crate) fn len(&self) -> usize {
        self.base.vertices.len()
    }

    /// The same with other vertices from some places on. None: there would
    /// be so many that it is better made anew.
    pub fn patched(&self, changes: Vec<(u32, Vec<ScreenVertex>)>) -> Option<Self> {
        let mut layer = self.clone();
        for (from, vertices) in changes {
            let end = from as usize + vertices.len();
            if end > self.len() || !vertices.iter().all(finite) {
                return None;
            }
            layer.patches.insert(from, (layer_number(), vertices));
        }
        let count: usize = layer.patches.values().map(|(_, own)| own.len()).sum();
        layer.id = layer_number();
        (count * 4 <= self.len().max(4096)).then_some(layer)
    }

    /// As it is drawn, for who wants to look at it.
    pub fn batches(&self) -> Vec<ScreenBatch> {
        let mut vertices = self.base.vertices.clone();
        for (from, (_, own)) in &self.patches {
            let from = *from as usize;
            vertices[from..from + own.len()].copy_from_slice(own);
        }
        let mut vertices = vertices.into_iter();
        let runs = self.base.runs.iter();
        runs.map(|run| ScreenBatch {
            texture: run.texture,
            mask: run.mask,
            clip: run.clip,
            vertices: vertices.by_ref().take(run.count as usize).collect(),
        })
        .collect()
    }
}

fn finite(vertex: &ScreenVertex) -> bool {
    let parts = vertex.position.iter().chain(&vertex.uv).chain(&vertex.mask);
    parts.chain(&vertex.color).all(|part| part.is_finite())
}

fn check_screen(batches: &[ScreenBatch], more: usize) -> Result<()> {
    let count: usize = batches.iter().map(|batch| batch.vertices.len()).sum();
    if count + more > MAX_SCREEN_VERTICES
        || batches.iter().any(|batch| {
            !batch.vertices.len().is_multiple_of(3) || !batch.vertices.iter().all(finite)
        })
    {
        return Err(Error("invalid screen-space UI".into()));
    }
    Ok(())
}

/// The sky behind the scene (where nothing was drawn): a gradient of top,
/// horizon and ground colours, or an equirectangular image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyDraw {
    pub top: [f32; 3],
    pub horizon: [f32; 3],
    pub bottom: [f32; 3],
    pub tint: [f32; 3],
    pub exposure: f32,
    /// Radians around the vertical axis.
    pub rotation: f32,
    /// An effect texture holding the panorama (None: the gradient).
    pub texture: Option<u32>,
}

/// An endless grid on the plane y = 0, for editor views: hairlines that
/// keep their width on screen and reach the horizon, cells growing tenfold
/// with distance, and coloured X and Z axes. Hidden behind (and on)
/// opaque surfaces; nothing is lit or shadowed by it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridDraw {
    /// The smallest cell, in metres.
    pub cell: f32,
    /// Lines between the main (every tenth) ones, and those.
    pub minor: [f32; 4],
    pub major: [f32; 4],
    pub x_axis: [f32; 4],
    pub z_axis: [f32; 4],
}

impl Default for GridDraw {
    fn default() -> Self {
        Self {
            cell: 1.0,
            minor: [0.8, 0.82, 0.85, 0.22],
            major: [0.85, 0.87, 0.9, 0.45],
            x_axis: [0.9, 0.1, 0.08, 0.95],
            z_axis: [0.08, 0.3, 0.95, 0.95],
        }
    }
}

/// Most screen-space vertices in a frame: a million triangles, 96 MiB of
/// which nobody could read a word.
pub const MAX_SCREEN_VERTICES: usize = 3_000_000;

/// How effect triangles are blended with what is behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EffectBlend {
    /// Ordinary transparency (colour over the scene by alpha).
    #[default]
    Alpha,
    /// Light added to the scene: glows, fire, magic.
    Additive,
}

/// A lens flare source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlareDraw {
    /// World position, or the direction light travels for `directional`.
    pub position: [f32; 3],
    /// A light infinitely far away (the sun): `position` is a direction.
    pub directional: bool,
    pub color: [f32; 3],
    pub brightness: f32,
}

/// How a projector combines with the surfaces it lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectorBlend {
    /// Darkens (blob shadows): surface × mix(1, colour, mask).
    #[default]
    Multiply,
    /// Adds light (spots, magic circles).
    Additive,
    /// Paints over the surface by alpha (decals).
    Alpha,
}

/// The image a projector casts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectorShape {
    /// A soft round spot.
    #[default]
    Disc,
    /// A soft-edged square.
    Square,
    /// An effect texture (see `Renderer3d::upload_effect_texture`).
    Texture(u32),
}

/// A projector: what lies inside its frustum gets `color` × its shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectorDraw {
    /// World → projector clip space (x, y in -1..1, z in 0..1 inside).
    pub view_projection: [[f32; 4]; 4],
    pub color: [f32; 4],
    pub blend: ProjectorBlend,
    pub shape: ProjectorShape,
    /// Fade towards the far plane (0 none, 1 fades over the whole depth).
    pub falloff: f32,
    /// Texture coordinates: tiling (x, y) then offset (x, y); the texture
    /// repeats.
    pub uv: [f32; 4],
}

impl ProjectorDraw {
    /// The texture once, unshifted.
    pub const PLAIN_UV: [f32; 4] = [1.0, 1.0, 0.0, 0.0];
}

/// The spawn volume of a Visual Effect, in its object's space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum VfxShape {
    #[default]
    Point,
    /// Inside a sphere; particles move outwards.
    Sphere { radius: f32 },
    /// From a disc of `radius`, moving along +Y within `angle` degrees.
    Cone { radius: f32, angle: f32 },
    /// Inside a box of `size`; particles move along +Y.
    Box { size: [f32; 3] },
}

/// One Visual Effect for a renderer step: GPU-simulated particles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualEffectDraw {
    /// Stable id (the scene object's).
    pub id: u32,
    pub capacity: u32,
    pub emitter: [[f32; 4]; 4],
    pub shape: VfxShape,
    /// Seconds, min and max.
    pub lifetime: [f32; 2],
    /// Start speed, min and max.
    pub speed: [f32; 2],
    pub gravity: [f32; 3],
    pub drag: f32,
    /// Noise force strength and its spatial frequency.
    pub turbulence: f32,
    pub frequency: f32,
    /// Swirl around the object's +Y axis (radians per second at radius 1).
    pub swirl: f32,
    /// Colour at birth and death (linear, HDR, alpha fades).
    pub color: [[f32; 4]; 2],
    /// Billboard size at birth and death.
    pub size: [f32; 2],
    /// Simulate in world space (trails stay behind) or follow the object.
    pub world_space: bool,
    pub blend: EffectBlend,
    /// Particles to spawn this step.
    pub spawn: u32,
    /// Kill every particle before this step (restart).
    pub restart: bool,
}

impl VisualEffectDraw {
    pub fn validate(&self) -> Result<()> {
        let finite = |values: &[f32]| values.iter().all(|value| value.is_finite());
        let shape_ok = match self.shape {
            VfxShape::Point => true,
            VfxShape::Sphere { radius } => (0.0..=1000.0).contains(&radius),
            VfxShape::Cone { radius, angle } => {
                (0.0..=1000.0).contains(&radius) && (0.0..=180.0).contains(&angle)
            }
            VfxShape::Box { size } => size.iter().all(|side| (0.0..=1000.0).contains(side)),
        };
        if !(1..=MAX_VISUAL_EFFECT_CAPACITY).contains(&self.capacity)
            || !shape_ok
            || !finite(&self.emitter.concat())
            || !finite(&self.lifetime)
            || !finite(&self.speed)
            || !finite(&self.gravity)
            || !finite(&self.color.concat())
            || !finite(&self.size)
            || !finite(&[self.drag, self.turbulence, self.frequency, self.swirl])
            || !(0.01..=60.0).contains(&self.lifetime[0])
            || self.lifetime[1] < self.lifetime[0]
            || self.lifetime[1] > 60.0
            || self.speed[1] < self.speed[0]
            || self.size.iter().any(|size| !(0.0..=1000.0).contains(size))
            || self.drag < 0.0
            || self.frequency < 0.0
            || self.spawn > self.capacity
        {
            return Err(Error("invalid visual effect".into()));
        }
        Ok(())
    }
}

/// Textured triangles of one image (Billboard and Sprite Shape
/// Renderers). Each vertex's `shape` is a [`sprite`] mask interaction,
/// plus [`sprite::REPEAT`] when its uv tiles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpriteBatch {
    /// An effect texture (None: plain colour).
    pub texture: Option<u32>,
    pub blend: EffectBlend,
    pub vertices: Vec<EffectVertex>,
    /// Before what has a higher one, whatever is nearer. Transparent meshes,
    /// lines and particles have 0.
    pub order: i32,
    /// Where it is, to be drawn after what is farther and before what is
    /// nearer; None: the middle of its triangles.
    pub place: Option<[f32; 3]>,
    /// Never before the batch ahead of it when both have one order: hosts
    /// know better what lies on what, as with pictures on one plane.
    pub after: bool,
}

/// Triangles of one thing in the lists of an [`EffectFrame`]: where they
/// begin and end, and the middle of the thing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EffectMark {
    pub blend: EffectBlend,
    pub from: usize,
    pub to: usize,
    pub place: [f32; 3],
}

/// Mask interactions of sprite vertices (their `shape`).
pub mod sprite {
    pub const NO_MASK: f32 = 0.0;
    pub const VISIBLE_INSIDE: f32 = 1.0;
    pub const VISIBLE_OUTSIDE: f32 = 2.0;
    /// Added when the uv repeats (fill textures).
    pub const REPEAT: f32 = 4.0;
}

/// A Sprite Mask: world → mask space, where the mask is the square
/// -0.5..0.5 (or the ellipse inside it) in x and y.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteMaskDraw {
    pub world_to_mask: [[f32; 4]; 4],
    pub ellipse: bool,
}

/// How a particle covers its quad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParticleCover {
    /// The whole quad (and the sides of cubes).
    #[default]
    Square,
    /// A round point fading to the quad's edge.
    Soft,
    /// The same, brighter in the middle: light.
    Glow,
    /// A disc with a clean edge.
    Disc,
}

/// One quad of a particle, with its texture's colour multiplied by `color`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct ParticleQuad {
    pub center: [f32; 3],
    cover: f32,
    /// From the centre to the middle of the right and of the upper side.
    pub right: [f32; 3],
    additive: f32,
    pub up: [f32; 3],
    pad: f32,
    /// Linear colour and opacity.
    pub color: [f32; 4],
}

impl ParticleQuad {
    pub fn new(
        center: Vec3,
        [right, up]: [Vec3; 2],
        color: [f32; 4],
        cover: ParticleCover,
        blend: EffectBlend,
    ) -> Self {
        Self {
            center: center.to_array(),
            cover: match cover {
                ParticleCover::Square => 0.0,
                ParticleCover::Soft => 1.0,
                ParticleCover::Glow => 2.0,
                ParticleCover::Disc => 3.0,
            },
            right: right.to_array(),
            additive: f32::from(u8::from(blend == EffectBlend::Additive)),
            up: up.to_array(),
            pad: 0.0,
            color,
        }
    }
}

/// Most particle quads drawn in one view.
pub const MAX_PARTICLE_QUADS: usize = 262_144;

/// Sprite Masks applied in one view.
pub const MAX_SPRITE_MASKS: usize = 8;

/// What a host asks a renderer to draw after the opaque scene, for the
/// next rendered view. Billboards and ribbons face that view's camera, so
/// a host refills it for every view it renders.
#[derive(Debug, Default, Clone)]
pub struct EffectFrame {
    /// Triangles blended by alpha (three vertices each).
    pub alpha: Vec<EffectVertex>,
    /// Triangles added to the scene.
    pub additive: Vec<EffectVertex>,
    /// The things those triangles are of, to draw them by distance; what no
    /// mark has is drawn last.
    pub marks: Vec<EffectMark>,
    pub flares: Vec<FlareDraw>,
    pub projectors: Vec<ProjectorDraw>,
    /// Ids of Visual Effects (stepped with `step_visual_effects`) to draw.
    pub visual_effects: Vec<u32>,
    /// Textured sprites in the order to draw them among themselves.
    pub sprites: Vec<SpriteBatch>,
    /// Particles, far ones first.
    pub particles: Vec<ParticleQuad>,
    /// Effect texture and number of the next particles that use it.
    pub particle_runs: Vec<(Option<u32>, u32)>,
    pub masks: Vec<SpriteMaskDraw>,
    /// Screen-space UI, drawn in order over the post-processed image.
    pub screen: Vec<ScreenBatch>,
    /// The same, under `screen`, that is kept from frame to frame.
    pub screen_layers: Vec<std::sync::Arc<ScreenLayer>>,
    /// The sky, drawn behind everything.
    pub sky: Option<SkyDraw>,
    /// The editor's ground grid, over the sky and under the effects.
    pub grid: Option<GridDraw>,
}

impl EffectFrame {
    pub fn clear(&mut self) {
        self.alpha.clear();
        self.additive.clear();
        self.marks.clear();
        self.flares.clear();
        self.projectors.clear();
        self.visual_effects.clear();
        self.sprites.clear();
        self.particles.clear();
        self.particle_runs.clear();
        self.masks.clear();
        self.screen.clear();
        self.screen_layers.clear();
        self.sky = None;
        self.grid = None;
    }

    pub fn is_empty(&self) -> bool {
        self.sky.is_none()
            && self.grid.is_none()
            && self.alpha.is_empty()
            && self.additive.is_empty()
            && self.flares.is_empty()
            && self.projectors.is_empty()
            && self.visual_effects.is_empty()
            && self.sprites.is_empty()
            && self.particles.is_empty()
    }

    /// The triangle list of `blend`.
    pub fn triangles(&mut self, blend: EffectBlend) -> &mut Vec<EffectVertex> {
        match blend {
            EffectBlend::Alpha => &mut self.alpha,
            EffectBlend::Additive => &mut self.additive,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(sky) = &self.sky {
            let values = sky
                .top
                .iter()
                .chain(&sky.horizon)
                .chain(&sky.bottom)
                .chain(&sky.tint)
                .chain([&sky.exposure, &sky.rotation]);
            if !values.into_iter().all(|v| v.is_finite() && v.abs() <= 1e4) {
                return Err(Error("invalid sky".into()));
            }
        }
        if let Some(grid) = &self.grid {
            let mut colors = [grid.minor, grid.major, grid.x_axis, grid.z_axis]
                .into_iter()
                .flatten();
            if !(0.001..=1000.0).contains(&grid.cell) || !colors.all(|v| (0.0..=100.0).contains(&v))
            {
                return Err(Error("invalid grid".into()));
            }
        }
        let layers = self.screen_layers.iter();
        check_screen(&self.screen, layers.map(|layer| layer.len()).sum())?;
        if self.alpha.len() > MAX_EFFECT_VERTICES
            || self.additive.len() > MAX_EFFECT_VERTICES
            || !self.alpha.len().is_multiple_of(3)
            || !self.additive.len().is_multiple_of(3)
        {
            return Err(Error("effect triangle limit exceeded".into()));
        }
        let sprite_vertices: usize = self.sprites.iter().map(|batch| batch.vertices.len()).sum();
        if sprite_vertices > MAX_EFFECT_VERTICES
            || self
                .sprites
                .iter()
                .any(|batch| !batch.vertices.len().is_multiple_of(3))
            || self.masks.len() > MAX_SPRITE_MASKS
            || !self.masks.iter().all(|mask| {
                mask.world_to_mask
                    .concat()
                    .iter()
                    .all(|value| value.is_finite())
            })
            || !self
                .sprites
                .iter()
                .flat_map(|batch| &batch.vertices)
                .all(|vertex| {
                    vertex
                        .position
                        .iter()
                        .chain(&vertex.color)
                        .chain(&vertex.uv)
                        .all(|v| v.is_finite())
                })
        {
            return Err(Error("invalid sprites or sprite masks".into()));
        }
        let runs: usize = self.particle_runs.iter().map(|run| run.1 as usize).sum();
        if self.particles.len() > MAX_PARTICLE_QUADS
            || runs != self.particles.len()
            || !self.particles.iter().all(|quad| {
                let place = quad.center.iter().chain(&quad.right).chain(&quad.up);
                place.chain(&quad.color).all(|v| v.is_finite())
            })
        {
            return Err(Error("invalid particles".into()));
        }
        if self.flares.len() > MAX_FLARES || self.projectors.len() > MAX_PROJECTORS {
            return Err(Error("too many lens flares or projectors".into()));
        }
        let finite = |values: &[f32]| values.iter().all(|value| value.is_finite());
        if !self
            .alpha
            .iter()
            .chain(&self.additive)
            .all(|vertex| finite(&vertex.position) && finite(&vertex.color) && finite(&vertex.uv))
            || !self.flares.iter().all(|flare| {
                finite(&flare.position) && finite(&flare.color) && flare.brightness.is_finite()
            })
            || !self.projectors.iter().all(|projector| {
                finite(&projector.view_projection.concat())
                    && finite(&projector.color)
                    && projector.falloff.is_finite()
            })
        {
            return Err(Error("invalid effect geometry".into()));
        }
        Ok(())
    }

    /// A camera-facing quad of `size` (full width) at `center`, with the
    /// camera's `right` and `up` axes. Returns false when the vertex limit
    /// is reached.
    pub fn billboard(
        &mut self,
        blend: EffectBlend,
        center: Vec3,
        [right, up]: [Vec3; 2],
        size: [f32; 2],
        color: [f32; 4],
        shape: f32,
    ) -> bool {
        let list = self.triangles(blend);
        if list.len() + 6 > MAX_EFFECT_VERTICES {
            return false;
        }
        let x = right * size[0] * 0.5;
        let y = up * size[1] * 0.5;
        let corner = |dx: f32, dy: f32, uv: [f32; 2]| EffectVertex {
            position: (center + x * dx + y * dy).to_array(),
            shape,
            color,
            uv,
        };
        let [a, b, c, d] = [
            corner(-1.0, -1.0, [0.0, 1.0]),
            corner(1.0, -1.0, [1.0, 1.0]),
            corner(1.0, 1.0, [1.0, 0.0]),
            corner(-1.0, 1.0, [0.0, 0.0]),
        ];
        let from = list.len();
        list.extend_from_slice(&[a, b, c, a, c, d]);
        self.marks.push(EffectMark {
            blend,
            from,
            to: from + 6,
            place: center.to_array(),
        });
        true
    }

    /// A camera-facing ribbon through `points` (world space): each point has
    /// a width and colour; `u` runs along the ribbon and v across it.
    /// Returns false when the vertex limit cut it short.
    pub fn ribbon(
        &mut self,
        blend: EffectBlend,
        eye: Vec3,
        points: impl ExactSizeIterator<Item = (Vec3, f32, [f32; 4])> + Clone,
        shape: f32,
    ) -> bool {
        let count = points.len();
        if count < 2 {
            return true;
        }
        let positions: Vec<Vec3> = points.clone().map(|(point, _, _)| point).collect();
        let place = positions.iter().sum::<Vec3>() / count as f32;
        let from = self.triangles(blend).len();
        let whole = self.ribbon_triangles(blend, eye, points, &positions, shape);
        let to = self.triangles(blend).len();
        if to > from {
            self.marks.push(EffectMark {
                blend,
                from,
                to,
                place: place.to_array(),
            });
        }
        whole
    }

    fn ribbon_triangles(
        &mut self,
        blend: EffectBlend,
        eye: Vec3,
        points: impl ExactSizeIterator<Item = (Vec3, f32, [f32; 4])>,
        positions: &[Vec3],
        shape: f32,
    ) -> bool {
        let count = positions.len();
        let list = self.triangles(blend);
        let mut previous: Option<(EffectVertex, EffectVertex)> = None;
        for (index, (point, width, color)) in points.enumerate() {
            let before = positions[index.saturating_sub(1)];
            let after = positions[(index + 1).min(count - 1)];
            let tangent = (after - before).normalize_or_zero();
            let view = (eye - point).normalize_or_zero();
            let mut side = tangent.cross(view).normalize_or_zero();
            if side == Vec3::ZERO {
                side = tangent.any_orthonormal_vector();
            }
            let u = index as f32 / (count - 1) as f32;
            let edge = |sign: f32, v: f32| EffectVertex {
                position: (point + side * (width * 0.5 * sign)).to_array(),
                shape,
                color,
                uv: [u, v],
            };
            let pair = (edge(1.0, 0.0), edge(-1.0, 1.0));
            if let Some((a, b)) = previous {
                if list.len() + 6 > MAX_EFFECT_VERTICES {
                    return false;
                }
                list.extend_from_slice(&[a, b, pair.1, a, pair.1, pair.0]);
            }
            previous = Some(pair);
        }
        true
    }
}

/// The right and up axes of a camera looking from `eye` at `target`.
pub fn camera_axes(eye: Vec3, target: Vec3) -> [Vec3; 2] {
    let forward = (target - eye).normalize_or_zero();
    let mut right = forward.cross(Vec3::Y).normalize_or_zero();
    if right == Vec3::ZERO {
        right = Vec3::X;
    }
    [right, right.cross(forward).normalize_or_zero()]
}

/// A projector's world → clip matrix: perspective with `fov` degrees, or
/// orthographic with `size` (half height) when `fov` is `None`. Like the
/// engine's cameras, a projector looks along its object's -Z axis; the
/// object's scale is ignored.
pub fn projector_matrix(
    world: Mat4,
    fov: Option<f32>,
    size: f32,
    aspect: f32,
    near: f32,
    far: f32,
) -> Mat4 {
    let (_, rotation, translation) = world.to_scale_rotation_translation();
    let view = Mat4::from_rotation_translation(rotation, translation).inverse();
    let projection = match fov {
        Some(fov) => Mat4::perspective_rh(fov.to_radians(), aspect, near, far),
        None => Mat4::orthographic_rh(-size * aspect, size * aspect, -size, size, near, far),
    };
    projection * view
}

/// One thing of a frame that lets through what is behind it.
#[cfg(any(feature = "gpu", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Layer {
    /// Transparent meshes, by their numbers.
    Glass(usize, usize),
    /// Vertices of the lists of triangles.
    Triangles(EffectBlend, usize, usize),
    /// Sprite batches.
    Sprites(usize, usize),
    Particles(usize, usize),
    VisualEffect(u32),
}

#[cfg(any(feature = "gpu", test))]
impl Layer {
    /// Itself and what comes right after it as one; None: they are apart.
    fn join(self, next: Self) -> Option<Self> {
        Some(match (self, next) {
            (Self::Glass(from, a), Self::Glass(b, to)) if a == b => Self::Glass(from, to),
            (Self::Sprites(from, a), Self::Sprites(b, to)) if a == b => Self::Sprites(from, to),
            (Self::Triangles(blend, from, a), Self::Triangles(other, b, to))
                if blend == other && a == b =>
            {
                Self::Triangles(blend, from, to)
            }
            _ => return None,
        })
    }
}

/// Everything transparent of a frame in the order to draw it: by `order`,
/// then far things first. `far`: how far a place is, squared;
/// `glass`: the same of the transparent meshes
/// are, far ones first; `effects`: where the Visual Effects are.
#[cfg(any(feature = "gpu", test))]
pub(crate) fn layers(
    frame: &EffectFrame,
    far: impl Fn(Vec3) -> f32,
    glass: impl Iterator<Item = f32>,
    effects: impl Iterator<Item = (u32, Vec3)>,
) -> Vec<Layer> {
    let middle = |vertices: &[EffectVertex]| {
        let sum: Vec3 = vertices.iter().map(|own| Vec3::from(own.position)).sum();
        sum / vertices.len().max(1) as f32
    };
    // (order, how far, what)
    let mut all: Vec<(i32, f32, Layer)> = Vec::new();
    let (mut alpha, mut additive) = (0, 0);
    for mark in &frame.marks {
        let done = match mark.blend {
            EffectBlend::Alpha => &mut alpha,
            EffectBlend::Additive => &mut additive,
        };
        *done = mark.to.max(*done);
        let layer = Layer::Triangles(mark.blend, mark.from, mark.to);
        all.push((0, far(mark.place.into()), layer));
    }
    all.extend(
        glass
            .enumerate()
            .map(|(at, far)| (0, far, Layer::Glass(at, at + 1))),
    );
    let mut last = (i32::MIN, f32::INFINITY);
    for (at, batch) in frame.sprites.iter().enumerate() {
        let place = batch
            .place
            .map_or_else(|| middle(&batch.vertices), Vec3::from);
        let mut away = far(place);
        if batch.after && batch.order == last.0 {
            away = away.min(last.1);
        }
        last = (batch.order, away);
        all.push((batch.order, away, Layer::Sprites(at, at + 1)));
    }
    all.extend(effects.map(|(id, place)| (0, far(place), Layer::VisualEffect(id))));
    // Those that are alike stay in this order.
    all.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
    for (blend, done, list) in [
        (EffectBlend::Alpha, alpha, &frame.alpha),
        (EffectBlend::Additive, additive, &frame.additive),
    ] {
        if done < list.len() {
            all.push((i32::MAX, 0.0, Layer::Triangles(blend, done, list.len())));
        }
    }
    // Particles are in order already: they are put between the others.
    let mut steps: Vec<Layer> = Vec::with_capacity(all.len() + 1);
    let mut particles = 0;
    let count = frame.particles.len();
    for (order, away, layer) in all {
        let from = particles;
        while particles < count
            && (order > 0 || order == 0 && far(frame.particles[particles].center.into()) > away)
        {
            particles += 1;
        }
        if particles > from {
            steps.push(Layer::Particles(from, particles));
        }
        match steps.last().and_then(|last| last.join(layer)) {
            Some(both) => *steps.last_mut().expect("there is one") = both,
            None => steps.push(layer),
        }
    }
    if particles < count {
        steps.push(Layer::Particles(particles, count));
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ribbons_and_billboards_build_triangles_within_limits() {
        let mut frame = EffectFrame::default();
        let axes = camera_axes(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO);
        assert!(frame.billboard(
            EffectBlend::Additive,
            Vec3::ZERO,
            axes,
            [2.0, 2.0],
            [1.0; 4],
            shape::GLOW,
        ));
        assert_eq!(frame.additive.len(), 6);
        // The quad faces the camera: all corners at z = 0.
        assert!(frame
            .additive
            .iter()
            .all(|vertex| vertex.position[2] == 0.0));
        let points = [Vec3::ZERO, Vec3::X, Vec3::new(2.0, 1.0, 0.0)];
        assert!(frame.ribbon(
            EffectBlend::Alpha,
            Vec3::new(0.0, 0.0, 5.0),
            points.iter().map(|&point| (point, 0.5, [1.0; 4])),
            shape::RIBBON,
        ));
        assert_eq!(frame.alpha.len(), 12, "two segments of two triangles");
        // Half the width either side of the first point, across the view.
        let first = frame.alpha[0].position;
        assert!((first[1].abs() - 0.25).abs() < 1e-5);
        frame.validate().unwrap();
        frame.alpha.push(EffectVertex::default());
        assert!(frame.validate().is_err(), "not whole triangles");
        frame.clear();
        assert!(frame.is_empty());
        // The vertex limit stops a ribbon instead of growing without bound.
        frame
            .additive
            .resize(MAX_EFFECT_VERTICES - 3, EffectVertex::default());
        assert!(!frame.billboard(
            EffectBlend::Additive,
            Vec3::ZERO,
            axes,
            [1.0, 1.0],
            [1.0; 4],
            shape::SOLID
        ));
    }

    #[test]
    fn visual_effects_are_validated() {
        let mut effect = VisualEffectDraw {
            id: 1,
            capacity: 1000,
            emitter: Mat4::IDENTITY.to_cols_array_2d(),
            shape: VfxShape::Sphere { radius: 1.0 },
            lifetime: [1.0, 2.0],
            speed: [0.0, 1.0],
            gravity: [0.0, -1.0, 0.0],
            drag: 0.1,
            turbulence: 1.0,
            frequency: 1.0,
            swirl: 0.0,
            color: [[1.0; 4], [1.0, 1.0, 1.0, 0.0]],
            size: [0.1, 0.0],
            world_space: true,
            blend: EffectBlend::Additive,
            spawn: 10,
            restart: false,
        };
        effect.validate().unwrap();
        effect.capacity = MAX_VISUAL_EFFECT_CAPACITY + 1;
        assert!(effect.validate().is_err());
        effect.capacity = 5;
        assert!(effect.validate().is_err(), "spawn more than capacity");
        effect.capacity = 1000;
        effect.lifetime = [2.0, 1.0];
        assert!(effect.validate().is_err());
    }

    #[test]
    fn projector_matrices_map_their_frustum() {
        // A projector 4 m above the origin looking down.
        let world = Mat4::from_rotation_translation(
            glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, 4.0, 0.0),
        );
        let matrix = projector_matrix(world, Some(60.0), 1.0, 1.0, 0.1, 10.0);
        let centre = matrix.project_point3(Vec3::ZERO);
        assert!(centre.x.abs() < 1e-4 && centre.y.abs() < 1e-4);
        assert!((0.0..1.0).contains(&centre.z));
        let ortho = projector_matrix(world, None, 2.0, 1.0, 0.1, 10.0);
        let edge = ortho.project_point3(Vec3::new(2.0, 0.0, 0.0));
        assert!((edge.x - 1.0).abs() < 1e-4);
    }

    #[test]
    fn transparent_things_are_drawn_from_far_to_near() {
        let sprite = |far: f32, order: i32| SpriteBatch {
            order,
            place: Some([0.0, 0.0, -far]),
            ..Default::default()
        };
        let quad = |far: f32| {
            let half = [Vec3::X, Vec3::Y];
            let at = Vec3::new(0.0, 0.0, -far);
            ParticleQuad::new(at, half, [1.0; 4], ParticleCover::Soft, EffectBlend::Alpha)
        };
        let mut frame = EffectFrame {
            sprites: vec![
                sprite(1.0, -1),
                sprite(8.0, 0),
                sprite(2.0, 0),
                sprite(50.0, 3),
            ],
            particles: [9.0, 6.0, 4.0, 1.0].map(quad).to_vec(),
            ..Default::default()
        };
        let line = [3.0, 7.0].map(|z| (Vec3::new(0.0, 0.0, -z), 1.0, [1.0; 4]));
        frame.ribbon(
            EffectBlend::Additive,
            Vec3::ZERO,
            line.into_iter(),
            shape::SOLID,
        );
        frame.alpha.push(EffectVertex::default());
        let glass = [100.0, 81.0, 9.0];
        let effects = [(7, Vec3::new(0.0, 0.0, -20.0))];
        let steps = layers(
            &frame,
            |at| at.length_squared(),
            glass.into_iter(),
            effects.into_iter(),
        );
        use EffectBlend::{Additive, Alpha};
        assert_eq!(
            steps,
            [
                // Its order comes first, however near it is.
                Layer::Sprites(0, 1),
                Layer::VisualEffect(7),
                // At ten and nine metres; what is as far as it comes after.
                Layer::Glass(0, 2),
                Layer::Particles(0, 1),
                Layer::Sprites(1, 2),
                Layer::Particles(1, 2),
                Layer::Triangles(Additive, 0, 6),
                Layer::Particles(2, 3),
                Layer::Glass(2, 3),
                Layer::Sprites(2, 3),
                Layer::Particles(3, 4),
                Layer::Sprites(3, 4),
                Layer::Triangles(Alpha, 0, 1),
            ]
        );
    }
}
