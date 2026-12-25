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
}

/// Screen-space triangles sharing one effect texture (none: plain colour),
/// clipped to `clip` (x, y, width, height in viewport pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenBatch {
    pub texture: Option<u32>,
    pub clip: Option<[u32; 4]>,
    pub vertices: Vec<ScreenVertex>,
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
    pub flares: Vec<FlareDraw>,
    pub projectors: Vec<ProjectorDraw>,
    /// Ids of Visual Effects (stepped with `step_visual_effects`) to draw.
    pub visual_effects: Vec<u32>,
    /// Textured sprites, drawn after the alpha triangles.
    pub sprites: Vec<SpriteBatch>,
    /// Particles, far ones first, drawn over the sprites.
    pub particles: Vec<ParticleQuad>,
    /// Effect texture and number of the next particles that use it.
    pub particle_runs: Vec<(Option<u32>, u32)>,
    pub masks: Vec<SpriteMaskDraw>,
    /// Screen-space UI, drawn in order over the post-processed image.
    pub screen: Vec<ScreenBatch>,
    /// The sky, drawn behind everything.
    pub sky: Option<SkyDraw>,
    /// The editor's ground grid, over the sky and under the effects.
    pub grid: Option<GridDraw>,
}

impl EffectFrame {
    pub fn clear(&mut self) {
        self.alpha.clear();
        self.additive.clear();
        self.flares.clear();
        self.projectors.clear();
        self.visual_effects.clear();
        self.sprites.clear();
        self.particles.clear();
        self.particle_runs.clear();
        self.masks.clear();
        self.screen.clear();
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
        let screen: usize = self.screen.iter().map(|batch| batch.vertices.len()).sum();
        if screen > MAX_SCREEN_VERTICES
            || self.screen.iter().any(|batch| {
                !batch.vertices.len().is_multiple_of(3)
                    || !batch.vertices.iter().all(|vertex| {
                        vertex
                            .position
                            .iter()
                            .chain(&vertex.uv)
                            .chain(&vertex.color)
                            .all(|v| v.is_finite())
                    })
            })
        {
            return Err(Error("invalid screen-space UI".into()));
        }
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
        list.extend_from_slice(&[a, b, c, a, c, d]);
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
        let list = self.triangles(blend);
        let positions: Vec<Vec3> = points.clone().map(|(point, _, _)| point).collect();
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
}
