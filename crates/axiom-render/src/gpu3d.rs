//! Instanced indexed mesh rendering with depth testing and directional lighting.
pub(crate) use self::building::uncaptured;
use self::building::{BufferLayout, Building, Module, Recipe};
use crate::gpu::surface::GpuSurface;
pub use crate::gpu::GpuContext;
/// For hosts that make their own targets in the format of theirs.
pub use wgpu;
mod building;
mod dynamic;
mod effects;
mod environment;
mod hidden;
mod history;
mod lamps;
mod mips;
mod order;
mod post;
mod samples;
mod screen;
mod shadow;
mod skin;
mod timing;

use self::environment::EnvironmentMaps;
use self::hidden::{Depths, Farthest};
use self::history::{Eye, History, Source, Taker};
pub use self::mips::TEXTURE_QUALITY;
use self::post::{PostProcess, HDR_FORMAT};
pub use self::samples::SAMPLES;
use self::samples::{Samples, Targets, SURFACE_FORMAT};
use self::shadow::{LampShadows, ShadowMap};
pub use self::skin::{HeldSkin, SharedBones, SkinBinding};
use self::timing::GpuTimer;
use crate::effects::{EffectFrame, VisualEffectDraw};
use crate::environment::{
    EnvironmentSettings, EnvironmentSource, Reflections, Surroundings, RADIANCE_SCALE,
    SPECULAR_LEVELS,
};
use crate::graph::{ExtensionSpec, ExtensionStage, FrameConfig, FramePass, FramePlan};
use crate::lamp_shadows::LampMaps;
use crate::lighting::{
    validate_local_lights, validate_suns, LightRig, Lighting, LocalLight, MAX_SUNS, UNIFORM_LIGHTS,
};
use crate::postprocess::PostSettings;
use crate::scene3d::{in_front, Camera3d, Frame3d, Instance3d};
use crate::shader::{CustomShader, BUILTIN};
use crate::shadows::{ShadowSettings, SHADOW_CASCADES};
use crate::visibility::{Bounds, Frustum};
use axiom_assets::packed::{Meaning, Packed};
use axiom_assets::{Asset, Blend, MaterialSettings, Picture, Sides, Texture};
use axiom_core::fog::Fog;
use axiom_core::{Error, Result};
use axiom_runtime::MAX_ENTITIES;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Instant;
use wgpu::util::DeviceExt;
use winit::window::Window;

/// The effect shaders as compiled (validation tests).
#[cfg(test)]
pub(crate) fn effect_shader_sources() -> [String; 5] {
    effects::shader_sources()
}

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Multiplies the material's colour (its alpha does nothing).
    pub color: [u8; 4],
}

impl From<&axiom_assets::Vertex> for Vertex {
    fn from(vertex: &axiom_assets::Vertex) -> Self {
        Self {
            position: vertex.position,
            normal: vertex.normal,
            uv: vertex.uv,
            color: [255; 4],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    view_projection: [[f32; 4]; 4],
    eye: [f32; 4],
    light_direction_intensity: [f32; 4],
    light_color: [f32; 4],
    shadow_projections: [[[f32; 4]; 4]; SHADOW_CASCADES],
    /// Bias of a slice for a surface facing the sun, in its depth.
    shadow_biases: [f32; 4],
    /// Enabled, distance.
    shadow_params: [f32; 4],
    local_count: [u32; 4],
    local_lights: [LightUniform; UNIFORM_LIGHTS],
    environment: [f32; 4],
    environment_params: [f32; 4],
    lamp_grid: [u32; 4],
    lamp_layers: [f32; 4],
    game_values: [f32; 16],
    front_projection: [[f32; 4]; 4],
    /// See [`Fog::uniform`].
    fog: [[f32; 4]; 2],
    /// Suns after the first: the way to each with its intensity, its colour.
    suns: [[[f32; 4]; 2]; MAX_SUNS - 1],
    /// Where the camera looks; 1 when it is orthographic.
    ahead: [f32; 4],
    /// Where the camera was in the last picture.
    former: [[f32; 4]; 4],
    /// 1 when there is a last picture, 1 when the camera is orthographic, and
    /// where the view begins.
    former_shape: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LightUniform {
    position_range: [f32; 4],
    color_intensity: [f32; 4],
    direction_inner: [f32; 4],
    cone: [f32; 4],
}

impl From<LocalLight> for LightUniform {
    fn from(light: LocalLight) -> Self {
        let [x, y, z] = light.position;
        let [r, g, b] = light.color;
        let mut value = Self {
            position_range: [x, y, z, light.range],
            color_intensity: [r, g, b, light.intensity],
            direction_inner: [0.0; 4],
            cone: [0.0; 4],
        };
        if let Some(cone) = light.cone {
            let [x, y, z] = Vec3::from_array(cone.direction).normalize().to_array();
            value.direction_inner = [x, y, z, cone.inner_degrees.to_radians().cos()];
            value.cone = [1.0, cone.outer_degrees.to_radians().cos(), 0.0, 0.0];
        }
        value
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    parameters: [f32; 4],
    emissive: [f32; 4],
    /// 1 when both sides show, 1 when it is transparent, the tint's alpha,
    /// the alpha below which a cutout has a hole.
    sides: [f32; 4],
    values: [f32; 4],
    /// Tiling, then offset.
    uv: [f32; 4],
    /// 1 when one picture has how metallic and how rough it is; 1 for each
    /// picture there is: of these two, of its own light, of the corners.
    maps: [f32; 4],
    /// How matte it is made.
    surface: [f32; 4],
}

impl MaterialUniform {
    fn of(settings: MaterialSettings, maps: [f32; 4]) -> Self {
        Self {
            maps,
            ..Self::from(settings)
        }
    }
}

impl From<MaterialSettings> for MaterialUniform {
    fn from(settings: MaterialSettings) -> Self {
        let mut uniform = Self {
            parameters: [0.0, 0.0, 0.0, settings.normal_strength],
            emissive: [
                0.0,
                0.0,
                0.0,
                if settings.normal_flip_y { -1.0 } else { 1.0 },
            ],
            sides: [
                f32::from(u8::from(settings.sides == Sides::Both)),
                f32::from(u8::from(settings.blend == Blend::Alpha)),
                settings.tint[3],
                match settings.blend {
                    // Never 0: that is no cutout.
                    Blend::Cutout => settings.cutoff.max(1e-4),
                    _ => 0.0,
                },
            ],
            values: settings.values,
            uv: [
                settings.tiling[0],
                settings.tiling[1],
                settings.offset[0],
                settings.offset[1],
            ],
            maps: [0.0; 4],
            surface: [settings.matte, 0.0, 0.0, 0.0],
        };
        if let Some(pbr) = settings.pbr {
            uniform.parameters[..3].copy_from_slice(&[1.0, pbr.metallic, pbr.roughness]);
            uniform.emissive[..3].copy_from_slice(&pbr.emissive);
        }
        uniform
    }
}

fn cube() -> (Vec<Vertex>, Vec<u16>) {
    let faces = [
        (
            [1.0, 0.0, 0.0],
            [
                [0.5, -0.5, 0.5],
                [0.5, -0.5, -0.5],
                [0.5, 0.5, -0.5],
                [0.5, 0.5, 0.5],
            ],
        ),
        (
            [-1.0, 0.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [-0.5, -0.5, 0.5],
                [-0.5, 0.5, 0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [
                [-0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        (
            [0.0, -1.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [0.5, -0.5, -0.5],
                [0.5, -0.5, 0.5],
                [-0.5, -0.5, 0.5],
            ],
        ),
        (
            [0.0, 0.0, 1.0],
            [
                [-0.5, -0.5, 0.5],
                [0.5, -0.5, 0.5],
                [0.5, 0.5, 0.5],
                [-0.5, 0.5, 0.5],
            ],
        ),
        (
            [0.0, 0.0, -1.0],
            [
                [0.5, -0.5, -0.5],
                [-0.5, -0.5, -0.5],
                [-0.5, 0.5, -0.5],
                [0.5, 0.5, -0.5],
            ],
        ),
    ];
    let mut vertices = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (normal, positions) in faces {
        let start = vertices.len() as u16;
        let uv = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        vertices.extend(positions.into_iter().zip(uv).map(|(position, uv)| Vertex {
            position,
            normal,
            uv,
            color: [255; 4],
        }));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| start + i));
    }
    (vertices, indices)
}

fn depth(gpu: &GpuSurface) -> wgpu::TextureView {
    depth_texture(&gpu.device, [gpu.config.width, gpu.config.height])
}

fn depth_texture(device: &wgpu::Device, [width, height]: [u32; 2]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Axiom depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            // Effects read the opaque depth (projectors, lens flares).
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// A picture on the graphics card: one for all meshes that show the file.
struct GpuPicture {
    texture: wgpu::Texture,
    /// Of the picture; the card may have it smaller.
    size: [u32; 2],
    /// Whoever reads the file again gets this one, not a new one.
    file: Option<Arc<Picture>>,
    /// More than one mesh asked for it.
    shared: std::sync::atomic::AtomicBool,
}

/// Keeps a picture on the card for meshes that come later
/// ([`Renderer3d::hold_picture`]).
pub struct HeldPicture {
    key: (u64, Meaning),
    _picture: Arc<GpuPicture>,
}

/// The pictures meshes have, by picture and by whether they are colours.
#[derive(Default)]
struct GpuPictures {
    known: HashMap<(u64, Meaning), Weak<GpuPicture>>,
    way: PictureWay,
    /// How materials look at them.
    sampler: Option<wgpu::Sampler>,
    quality: u32,
    /// Triangles that are here before their meshes, by the place of the asset.
    coming: Vec<(usize, Weak<Mutex<Option<GpuTriangles>>>)>,
}

/// The way of pictures to the card.
#[derive(Default)]
struct PictureWay {
    /// Bytes written and not yet handed to the card.
    waiting: usize,
    halver: mips::Halver,
}

impl PictureWay {
    /// Memory the way to the card may take.
    const MOST_WAITING: usize = 64 << 20;

    fn picture(
        &mut self,
        context: &GpuContext,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        picture: &Arc<Picture>,
        meaning: Meaning,
    ) -> Result<Arc<GpuPicture>> {
        if context.takes_packed() {
            // A broken one is as good as none: the picture itself is there.
            if let Some(Ok(packed)) = picture.packed(meaning) {
                let texture = self.packed(context, device, queue, &packed);
                picture.release();
                return Ok(Arc::new(GpuPicture {
                    texture,
                    size: [packed.width, packed.height],
                    file: Some(picture.clone()),
                    shared: false.into(),
                }));
            }
        }
        let colors = meaning == Meaning::Colors;
        let pixels = picture.pixels()?;
        pixels.validate()?;
        let fitted = &*context.fit(&pixels);
        let size = wgpu::Extent3d {
            width: fitted.width,
            height: fitted.height,
            depth_or_array_layers: 1,
        };
        let levels = if picture.is_file() {
            mips::levels(fitted.width, fitted.height)
        } else {
            1
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Axiom material picture"),
            size,
            // Those that films are written into have one size.
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if colors {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &fitted.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(fitted.width * 4),
                rows_per_image: Some(fitted.height),
            },
            size,
        );
        // Each picture waits in a copy of its own until the next work.
        let smaller = (levels > 1).then(|| self.halver.fill(device, &texture));
        self.wait(device, queue, fitted.rgba.len(), smaller);
        picture.release();
        let known = Arc::new(GpuPicture {
            texture,
            size: [pixels.width, pixels.height],
            file: picture.is_file().then(|| picture.clone()),
            shared: false.into(),
        });
        Ok(known)
    }

    /// So many bytes wait in a copy for the card. When they are too many it
    /// takes them now: else the copies of all pictures would be there at once,
    /// and the driver keeps the room they had.
    fn wait(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: usize,
        work: Option<wgpu::CommandBuffer>,
    ) {
        self.waiting += bytes;
        if self.waiting > Self::MOST_WAITING {
            self.waiting = 0;
            let given = queue.submit(work);
            device.poll(wgpu::Maintain::WaitForSubmissionIndex(given));
        } else if work.is_some() {
            queue.submit(work);
            device.poll(wgpu::Maintain::Poll);
        }
    }

    /// Give the card a picture in blocks with its smaller copies.
    fn packed(
        &mut self,
        context: &GpuContext,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        packed: &Packed,
    ) -> wgpu::Texture {
        use axiom_assets::packed::{blocks, halved, levels};
        let all = levels(packed.width, packed.height);
        // The card may take no picture as large as this. Those made of whole
        // blocks are, until a side is below four.
        let fits = |level: &u32| {
            let side = halved(packed.width.max(packed.height), *level);
            side <= context.side()
        };
        let first = (0..all).find(fits).unwrap_or(0);
        let size = |level: u32| {
            let side = |side| halved(side, first + level);
            [side(packed.width), side(packed.height)]
        };
        let [width, height] = size(0).map(|side| side.next_multiple_of(4));
        if first > 0 {
            context.note_smaller([packed.width, packed.height], [width, height]);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Axiom packed picture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: (all - first).min(mips::levels(width, height)),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: match packed.meaning {
                Meaning::Colors => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
                Meaning::Numbers => wgpu::TextureFormat::Bc7RgbaUnorm,
                Meaning::Normals => wgpu::TextureFormat::Bc5RgUnorm,
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for level in 0..texture.mip_level_count() {
            let [across, down] = size(level).map(blocks);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                packed.level(first + level),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(across * 16),
                    rows_per_image: Some(down),
                },
                wgpu::Extent3d {
                    width: across * 4,
                    height: down * 4,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.wait(device, queue, packed.blocks.len(), None);
        texture
    }
}

/// Gives pictures and meshes to the card from another thread, for a renderer
/// that has them later ([`Renderer3d::adopt_picture`]).
pub struct Uploader {
    context: GpuContext,
    way: PictureWay,
    made: HashMap<(u64, Meaning), Arc<GpuPicture>>,
    skins: skin::SkinPipeline,
    effects: effects::EffectUploader,
    held: BTreeMap<u32, effects::EffectTexture>,
}

/// Textures of effects and the interface a thread gave the card
/// ([`Uploader::take_effects`]).
pub struct HeldEffects(BTreeMap<u32, effects::EffectTexture>);

/// Compile the engine's shaders and these of a game, and keep them in a
/// folder ([`crate::gpu::keep_shaders`]). Returns how many were compiled: none
/// where the graphics API keeps its own.
pub async fn prepare_shaders(folder: &std::path::Path, shaders: &[CustomShader]) -> Result<usize> {
    let context = GpuContext::headless().await?;
    if context.backend() != wgpu::Backends::DX12 {
        return Ok(0);
    }
    crate::gpu::keep_shaders(Vec::new(), Some(folder.to_owned()));
    let before = crate::gpu::shader_counts().1;
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let mut renderer = Renderer3d::offscreen(&context, format).await?;
    renderer.prepare(shaders);
    Ok(crate::gpu::shader_counts().1 - before)
}

/// Takes pictures for effects and the interface: the renderer, or a thread
/// for a scene that is on its way.
pub trait TextureTaker {
    fn upload_effect_texture(&mut self, texture: &Texture) -> Result<u32>;
    fn replace_effect_texture(&mut self, handle: u32, texture: &Texture) -> Result<()>;
    /// Rows of a picture whose size stays and that was changed in them.
    fn update_effect_texture(
        &mut self,
        handle: u32,
        texture: &Texture,
        rows: std::ops::Range<u32>,
    ) -> Result<()>;
    fn unload_effect_texture(&mut self, handle: u32) -> Result<()>;
}

impl TextureTaker for Renderer3d {
    fn upload_effect_texture(&mut self, texture: &Texture) -> Result<u32> {
        Renderer3d::upload_effect_texture(self, texture)
    }

    fn replace_effect_texture(&mut self, handle: u32, texture: &Texture) -> Result<()> {
        Renderer3d::replace_effect_texture(self, handle, texture)
    }

    fn update_effect_texture(
        &mut self,
        handle: u32,
        texture: &Texture,
        rows: std::ops::Range<u32>,
    ) -> Result<()> {
        if self
            .effect_gpu
            .write_rows(&self.gpu.queue, handle, texture, rows)?
        {
            return Ok(());
        }
        Renderer3d::replace_effect_texture(self, handle, texture)
    }

    fn unload_effect_texture(&mut self, handle: u32) -> Result<()> {
        Renderer3d::unload_effect_texture(self, handle)
    }
}

impl TextureTaker for Uploader {
    fn upload_effect_texture(&mut self, texture: &Texture) -> Result<u32> {
        texture.validate()?;
        if self.held.len() >= crate::effects::MAX_EFFECT_TEXTURES {
            return Err(Error("effect texture limit exceeded".into()));
        }
        let texture = &*self.context.fit(texture);
        let (device, queue) = (&self.context.device, &self.context.queue);
        let (handle, made) = self.effects.give(device, queue, texture);
        self.held.insert(handle, made);
        Ok(handle)
    }

    fn replace_effect_texture(&mut self, handle: u32, texture: &Texture) -> Result<()> {
        texture.validate()?;
        let texture = &*self.context.fit(texture);
        let (device, queue) = (&self.context.device, &self.context.queue);
        let slot = self.held.get_mut(&handle);
        let slot = slot.ok_or_else(|| Error("unknown effect texture".into()))?;
        *slot = self.effects.make(device, queue, texture);
        Ok(())
    }

    fn update_effect_texture(
        &mut self,
        handle: u32,
        texture: &Texture,
        rows: std::ops::Range<u32>,
    ) -> Result<()> {
        let slot = self.held.get(&handle);
        let slot = slot.ok_or_else(|| Error("unknown effect texture".into()))?;
        if slot.write_rows(&self.context.queue, texture, rows)? {
            return Ok(());
        }
        self.replace_effect_texture(handle, texture)
    }

    fn unload_effect_texture(&mut self, handle: u32) -> Result<()> {
        let gone = self.held.remove(&handle);
        gone.map(|_| ())
            .ok_or_else(|| Error("unknown effect texture".into()))
    }
}

impl Uploader {
    /// What was given through [`TextureTaker`], for
    /// [`Renderer3d::adopt_effects`]; the numbers stay.
    pub fn take_effects(&mut self) -> HeldEffects {
        HeldEffects(std::mem::take(&mut self.held))
    }

    /// See [`Renderer3d::hold_picture`].
    pub fn picture(
        &mut self,
        picture: &Arc<Picture>,
        meaning: impl Into<Meaning>,
    ) -> Result<HeldPicture> {
        let meaning = meaning.into();
        let key = (picture.id(), meaning);
        let made = match self.made.get(&key) {
            Some(made) => {
                made.shared.store(true, Relaxed);
                made.clone()
            }
            None => {
                let context = &self.context;
                let (device, queue) = (&context.device, &context.queue);
                let made = self.way.picture(context, device, queue, picture, meaning)?;
                self.made.insert(key, made.clone());
                made
            }
        };
        Ok(HeldPicture {
            key,
            _picture: made,
        })
    }

    /// Each time is for one mesh: meshes change their vertices on their own.
    pub fn mesh(&self, asset: &Arc<Asset>) -> Result<HeldMesh> {
        let triangles = GpuTriangles::new(&self.context.device, Some(asset))?;
        Ok(HeldMesh {
            _triangles: Arc::new(Mutex::new(Some(triangles))),
            _asset: asset.clone(),
        })
    }
}

impl GpuPictures {
    fn take_triangles(&mut self, asset: &Asset) -> Option<GpuTriangles> {
        let place = std::ptr::from_ref(asset) as usize;
        let mut held = self.coming.iter().filter(|(own, _)| *own == place);
        held.find_map(|(_, held)| {
            let held = held.upgrade()?;
            let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
            held.take()
        })
    }

    fn sampler(&mut self, gpu: &GpuSurface) -> &wgpu::Sampler {
        let quality = self.quality;
        let able = gpu.context.has_anisotropy();
        self.sampler
            .get_or_insert_with(|| mips::sampler(&gpu.device, quality, able))
    }

    fn get(
        &mut self,
        gpu: &GpuSurface,
        picture: &Arc<Picture>,
        meaning: Meaning,
    ) -> Result<Arc<GpuPicture>> {
        let key = (picture.id(), meaning);
        if let Some(known) = self.known.get(&key).and_then(Weak::upgrade) {
            known.shared.store(true, Relaxed);
            return Ok(known);
        }
        let known = self
            .way
            .picture(&gpu.context, &gpu.device, &gpu.queue, picture, meaning)?;
        self.known.retain(|_, known| known.strong_count() > 0);
        self.known.insert(key, Arc::downgrade(&known));
        Ok(known)
    }
}

/// Straight up: a surface without a normal map.
static NEUTRAL: std::sync::LazyLock<Arc<Picture>> = std::sync::LazyLock::new(|| {
    let rgba = vec![128, 128, 255, 255];
    Arc::new(Picture::from(Texture {
        width: 1,
        height: 1,
        rgba,
    }))
});

/// The vertices and triangles of a mesh on the card.
struct GpuTriangles {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    vertex_count: usize,
    bounds: Bounds,
}

impl GpuTriangles {
    fn new(device: &wgpu::Device, asset: Option<&Asset>) -> Result<Self> {
        // Public native assets can bypass file importers. Validate before
        // allocating or submitting any GPU resources.
        if let Some(asset) = asset {
            asset.validate()?;
        }
        let (vertices, indices) = if let Some(asset) = asset {
            let vertices: Vec<_> = asset.mesh.vertices.iter().map(Vertex::from).collect();
            (vertices, asset.mesh.indices.clone())
        } else {
            let (vertices, indices) = cube();
            (vertices, indices.into_iter().map(u32::from).collect())
        };
        if vertices.is_empty()
            || indices.is_empty()
            || vertices.len() > axiom_assets::MAX_VERTICES
            || indices.len() > axiom_assets::MAX_INDICES
            || indices.iter().any(|&i| i as usize >= vertices.len())
        {
            return Err(Error("invalid GPU mesh".into()));
        }
        let bounds = Bounds::from_positions(vertices.iter().map(|vertex| vertex.position))
            .ok_or_else(|| Error("invalid mesh bounds".into()))?;
        // What one sees through is seen in the order of its triangles.
        let solid = asset.is_some_and(|asset| {
            MaterialSettings::from_manifest(&asset.material).blend != Blend::Alpha
        });
        let better = solid.then(|| order::better(&indices, vertices.len()));
        let indices = better.flatten().unwrap_or(indices);
        Ok(Self {
            index_count: indices.len() as u32,
            vertex_count: vertices.len(),
            bounds,
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Axiom mesh vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Axiom mesh indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
        })
    }
}

/// Keeps the triangles of an asset on the card for one mesh that comes later
/// ([`Renderer3d::hold_mesh`]).
pub struct HeldMesh {
    _triangles: Arc<Mutex<Option<GpuTriangles>>>,
    // Its place in memory is the name of the triangles.
    _asset: Arc<Asset>,
}

struct GpuMesh {
    /// The base color texture (rewritten in place by video frames).
    base: Arc<GpuPicture>,
    /// The others it shows; kept for meshes with the same.
    maps: [Arc<GpuPicture>; 5],
    /// Which pictures it has ([`MaterialUniform::maps`]).
    map_flags: [f32; 4],
    vertices: wgpu::Buffer,
    /// Where its own begin among those: copies of a posed mesh share them.
    first_byte: u64,
    indices: wgpu::Buffer,
    material_group: wgpu::BindGroup,
    material_buffer: wgpu::Buffer,
    settings: MaterialSettings,
    has_normal: bool,
    first_index: u32,
    index_count: u32,
    vertex_count: usize,
    /// A part of a runtime mesh: whose material and shader it has.
    like: Option<u32>,
    /// Whose vertices it shows, wherever those are: another material on the
    /// same mesh. None once it has bones of its own.
    shows: Option<u32>,
    skin: Option<skin::GpuSkin>,
    payload_bytes: usize,
    bounds: Bounds,
}

impl GpuMesh {
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, instances: std::ops::Range<u32>) {
        pass.set_bind_group(1, &self.material_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(self.first_byte..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(self.range(), 0, instances);
    }

    fn range(&self) -> std::ops::Range<u32> {
        self.first_index..self.first_index + self.index_count
    }

    /// What the shader reads of a material.
    fn group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        base: &GpuPicture,
        maps: &[Arc<GpuPicture>; 5],
        material: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        let view = |picture: &GpuPicture| picture.texture.create_view(&Default::default());
        let texture_view = view(base);
        let [normal_view, metallic_view, roughness_view, emissive_view, occlusion_view] =
            std::array::from_fn(|at| view(&maps[at]));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom material group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: material.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&metallic_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&roughness_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&emissive_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&occlusion_view),
                },
            ],
        })
    }

    fn new(
        gpu: &GpuSurface,
        pictures: &mut GpuPictures,
        material_layout: &wgpu::BindGroupLayout,
        asset: Option<&Asset>,
    ) -> Result<Self> {
        let device = &gpu.device;
        let GpuTriangles {
            vertices,
            indices,
            index_count,
            vertex_count,
            bounds,
        } = match asset.and_then(|asset| pictures.take_triangles(asset)) {
            Some(triangles) => triangles,
            None => GpuTriangles::new(device, asset)?,
        };
        let payload_bytes = vertex_count * std::mem::size_of::<Vertex>()
            + index_count as usize * std::mem::size_of::<u32>()
            + asset.map_or(4, |asset| asset.texture.payload_bytes())
            + asset
                .and_then(|asset| asset.normal_texture.as_ref())
                .map_or(4, |texture| texture.payload_bytes())
            + asset.map_or(0, |asset| {
                let maps = asset.maps.iter();
                maps.map(|(map, _)| map.payload_bytes()).sum::<usize>()
            })
            + std::mem::size_of::<MaterialUniform>();
        let white = Picture::white();
        let normal = asset.and_then(|asset| asset.normal_texture.as_ref());
        let texture = asset.map_or(&white, |asset| &asset.texture);
        let base = pictures.get(gpu, texture, Meaning::Colors)?;
        let own = asset.map(|asset| asset.maps.clone()).unwrap_or_default();
        let maps = [
            pictures.get(gpu, normal.unwrap_or(&NEUTRAL), Meaning::Normals)?,
            pictures.get(
                gpu,
                own.metallic.as_ref().unwrap_or(&white),
                Meaning::Numbers,
            )?,
            pictures.get(
                gpu,
                own.roughness.as_ref().unwrap_or(&white),
                Meaning::Numbers,
            )?,
            pictures.get(
                gpu,
                own.emissive.as_ref().unwrap_or(&white),
                Meaning::Colors,
            )?,
            pictures.get(
                gpu,
                own.occlusion.as_ref().unwrap_or(&white),
                Meaning::Numbers,
            )?,
        ];
        if let Some(normal) = asset.and_then(|asset| asset.material.normal_map.as_ref()) {
            normal.validate()?;
            if asset.is_some_and(|asset| asset.normal_texture.is_none()) {
                return Err(Error("missing normal texture".into()));
            }
        }
        let settings = asset.map_or_else(MaterialSettings::default, |asset| {
            MaterialSettings::from_manifest(&asset.material)
        });
        let has_normal = normal.is_some();
        settings.validate(has_normal)?;
        let there = [
            own.packed(),
            own.metallic.is_some() || own.roughness.is_some(),
            own.emissive.is_some(),
            own.occlusion.is_some(),
        ];
        let map_flags = there.map(|there| f32::from(u8::from(there)));
        let material = MaterialUniform::of(settings, map_flags);
        let material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Axiom material uniform"),
            contents: bytemuck::bytes_of(&material),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let sampler = pictures.sampler(gpu);
        let material_group = Self::group(
            device,
            material_layout,
            &base,
            &maps,
            &material_buffer,
            sampler,
        );
        Ok(Self {
            base,
            maps,
            vertices,
            first_byte: 0,
            indices,
            material_group,
            material_buffer,
            settings,
            has_normal,
            map_flags,
            first_index: 0,
            index_count,
            like: None,
            shows: None,
            skin: None,
            vertex_count,
            payload_bytes,
            bounds,
        })
    }
}

/// CPU wall times and submission counts for the last presented frame.
/// gpu_pass_ms is a delayed sample of the opaque 3D GPU pass, not whole-frame GPU time.
#[derive(Debug, Default, Clone, Copy)]
pub struct RenderStats {
    pub submitted: usize,
    pub visible: usize,
    pub draw_calls: usize,
    pub uploaded_bytes: usize,
    /// Writes to the card the instances took.
    pub instance_writes: usize,
    pub shadow_draw_calls: usize,
    pub shadow_uploaded_bytes: usize,
    pub post_draw_calls: usize,
    /// Of the interface.
    pub screen_uploaded_bytes: usize,
    pub extension_passes: usize,
    /// Draws of the effect passes (projectors, transparent, lens flares).
    pub effect_draw_calls: usize,
    pub acquire_ms: f64,
    pub cull_ms: f64,
    pub encode_submit_ms: f64,
    pub gpu_pass_ms: Option<f64>,
}

fn vertex_update_bounds(vertices: &[axiom_assets::Vertex]) -> Result<Bounds> {
    for vertex in vertices {
        vertex.validate()?;
    }
    Bounds::from_positions(vertices.iter().map(|vertex| vertex.position))
        .ok_or_else(|| Error("invalid dynamic mesh bounds".into()))
}

fn mesh_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    const VERTEX: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32x3, 7 => Float32x2, 8 => Unorm8x4
    ];
    const INSTANCE: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
        9 => Float32x4, 10 => Float32x4
    ];
    [
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &VERTEX,
        },
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance3d>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE,
        },
    ]
}

fn mesh_buffers() -> Vec<BufferLayout> {
    mesh_layouts()
        .iter()
        .map(|layout| {
            (
                layout.array_stride,
                layout.step_mode,
                layout.attributes.to_vec(),
            )
        })
        .collect()
}

/// The kinds of mesh pipelines: what is culled, and whether it blends.
/// Negative scale flips the triangle winding, so mirrored instances cull the
/// other face.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Mirrored,
    /// Without culling, for materials that show both sides.
    Both,
    /// Front faces of what lets through what is behind it.
    ThroughFront,
    ThroughBack,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Plain,
        Self::Mirrored,
        Self::Both,
        Self::ThroughFront,
        Self::ThroughBack,
    ];

    fn opaque(mirrored: bool, sides: Sides) -> Self {
        match (sides, mirrored) {
            (Sides::Both, _) => Self::Both,
            (_, false) => Self::Plain,
            (_, true) => Self::Mirrored,
        }
    }

    fn through(back: bool) -> Self {
        if back {
            Self::ThroughBack
        } else {
            Self::ThroughFront
        }
    }

    fn cull(self) -> Option<wgpu::Face> {
        match self {
            Self::Plain | Self::ThroughFront => Some(wgpu::Face::Back),
            Self::Mirrored | Self::ThroughBack => Some(wgpu::Face::Front),
            Self::Both => None,
        }
    }
}

/// The mesh pipelines of one shader, each kind for direct and for HDR
/// output, for each number of samples. Built when somebody wants them.
struct MeshPipelines {
    /// The last: with the surface beside the colour ([`SURFACE_FORMAT`]).
    all: [[[[Building; 4]; 2]; 2]; 5],
    samples: Samples,
}

impl MeshPipelines {
    fn new(
        module: Module,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        entries: [[&'static str; 2]; 2],
        samples: &Samples,
    ) -> Self {
        let all = Kind::ALL.map(|kind| {
            [(format, entries[0]), (HDR_FORMAT, entries[1])].map(|(format, [alone, beside])| {
                let through = matches!(kind, Kind::ThroughFront | Kind::ThroughBack);
                let recipe = Recipe {
                    targets: 1,
                    beside: None,
                    label: "Axiom 3D pipeline",
                    module: module.clone(),
                    layout: layout.clone(),
                    vertex: "vs_main",
                    buffers: mesh_buffers(),
                    cull: kind.cull(),
                    depth: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        // Transparent ones hide nothing.
                        depth_write_enabled: !through,
                        // The nearer the greater (`Camera3d::drawn`).
                        depth_compare: wgpu::CompareFunction::Greater,
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    fragment: Some((
                        alone,
                        Some(wgpu::ColorTargetState {
                            format,
                            blend: through.then_some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                    )),
                    samples: 1,
                };
                [(alone, None), (beside, Some(SURFACE_FORMAT))].map(|(entry, surface)| {
                    SAMPLES.map(|samples| {
                        let mut recipe = Recipe {
                            samples,
                            beside: surface,
                            ..recipe.clone()
                        };
                        if let Some(fragment) = &mut recipe.fragment {
                            fragment.0 = entry;
                        }
                        Building::new(recipe)
                    })
                })
            })
        });
        Self {
            all,
            samples: samples.clone(),
        }
    }

    fn of(&self, kind: Kind, hdr: bool) -> &Building {
        let through = matches!(kind, Kind::ThroughFront | Kind::ThroughBack);
        let surface = self.samples.surface() && !through;
        &self.all[kind as usize][usize::from(hdr)][usize::from(surface)][self.samples.index()]
    }

    /// Those for the number of samples there is now.
    fn now(&self) -> impl Iterator<Item = &Building> {
        Kind::ALL
            .into_iter()
            .flat_map(|kind| [false, true].map(|hdr| self.of(kind, hdr)))
    }

    fn all(&self) -> impl Iterator<Item = &Building> {
        self.all.iter().flatten().flatten().flatten()
    }

    /// The first error of a pipeline that has been built.
    fn error(&self) -> Option<&str> {
        self.all()
            .find_map(|built| built.done()?.as_ref().err().map(String::as_str))
    }
}

/// A custom shader, shared by all that wear it.
struct Worn {
    pipelines: Arc<MeshPipelines>,
    /// Its file.
    name: Option<String>,
    /// Its error has been told.
    told: bool,
}

/// Compiled shaders kept for when they are needed again.
const KEPT_SHADERS: usize = 64;

/// What meshes are drawn with in a frame.
struct Wardrobe<'a> {
    builtin: &'a MeshPipelines,
    custom: Option<&'a Arc<MeshPipelines>>,
    surfaces: &'a BTreeMap<u32, Arc<MeshPipelines>>,
    patient: bool,
}

impl Wardrobe<'_> {
    /// The mesh's own shader, or the engine's while that is not there.
    fn pipeline(&self, id: u32, mesh: &GpuMesh, kind: Kind, hdr: bool) -> &wgpu::RenderPipeline {
        let own = self
            .surfaces
            .get(&mesh.like.unwrap_or(id))
            .or(self.custom)
            .map(|pipelines| pipelines.of(kind, hdr));
        let own = own.and_then(|own| {
            if self.patient {
                return own.wait().as_ref().ok();
            }
            own.begin();
            own.done()?.as_ref().ok()
        });
        match own {
            Some(own) => own,
            None => self.builtin.of(kind, hdr),
        }
    }
}

/// Show one colour in a window.
fn fill(gpu: &mut GpuSurface, [r, g, b]: [f64; 3]) -> Result<bool> {
    let Some(output) = gpu.acquire()? else {
        return Ok(false);
    };
    let view = output.texture.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Axiom opening"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    gpu.queue.submit([encoder.finish()]);
    gpu.present(output)?;
    Ok(true)
}

/// Wait for a pipeline of a custom shader.
fn compiled(pipeline: &Building, shader: &CustomShader) -> Result<()> {
    match pipeline.wait() {
        Ok(_) => Ok(()),
        Err(error) => Err(Error(format!(
            "the shader {} does not compile on this graphics card: {error}",
            shader.name().unwrap_or("of a material")
        ))),
    }
}

/// Objects in a picture from which on those behind others are looked for.
const WORTH_HIDING: usize = 128;

/// Whether an instance is drawn over what is behind it.
fn is_blended(instance: &Instance3d, material: &MaterialSettings) -> bool {
    let alpha = instance.color[3];
    material.blend == Blend::Alpha || alpha.round() - alpha > 1e-3
}

/// Whether an instance's model matrix mirrors (negative determinant).
fn mirrored(instance: &Instance3d) -> bool {
    let [a, b, c, _] = instance.model;
    let x = Vec3::new(a[0], a[1], a[2]);
    let y = Vec3::new(b[0], b[1], b[2]);
    let z = Vec3::new(c[0], c[1], c[2]);
    x.cross(y).dot(z) < 0.0
}

const OUT_OF_SIGHT: u8 = 0;
const PLAIN: u8 = 1;
const MIRRORED: u8 = 2;
const BLENDED: u8 = 3;

/// Find out something of every instance of the batches, in their order: on
/// all cores when there are many.
fn sort_instances<T: Copy + Default + Send>(
    kinds: &mut Vec<T>,
    meshes: &MeshPool<GpuMesh>,
    batches: &[(u32, &[Instance3d])],
    kind: impl Fn(&GpuMesh, &Instance3d) -> T + Sync,
) {
    const PIECE: usize = 1024;
    let total: usize = batches.iter().map(|(_, instances)| instances.len()).sum();
    kinds.clear();
    kinds.resize(total, T::default());
    let work = |id: u32, instances: &[Instance3d], kinds: &mut [T]| {
        let mesh = meshes.get(id).expect("validated mesh handle");
        for (to, instance) in kinds.iter_mut().zip(instances) {
            *to = kind(mesh, instance);
        }
    };
    if total <= PIECE {
        let mut left = kinds.as_mut_slice();
        for &(id, instances) in batches.iter().filter(|(_, own)| !own.is_empty()) {
            let (own, others) = left.split_at_mut(instances.len());
            left = others;
            work(id, instances, own);
        }
        return;
    }
    let mut pieces = Vec::new();
    let mut left = kinds.as_mut_slice();
    for &(id, instances) in batches {
        for instances in instances.chunks(PIECE) {
            let (own, others) = left.split_at_mut(instances.len());
            left = others;
            pieces.push((id, instances, own));
        }
    }
    // Many small batches are given out some at a time.
    let least = (pieces.len() * PIECE / total / 2).max(1);
    pieces
        .par_iter_mut()
        .with_min_len(least)
        .for_each(|(id, instances, own)| work(*id, instances, own));
}

// A map avoids tombstones growing with repeated unloads. Handles
// are monotonic within a renderer and zero remains the default mesh.
struct MeshPool<T> {
    entries: BTreeMap<u32, T>,
    next_id: u32,
    /// How many of them are parts of runtime meshes.
    parts: usize,
    /// Those that show the vertices of another ([`GpuMesh::shows`]).
    wearers: BTreeMap<u32, Vec<u32>>,
}

impl<T> MeshPool<T> {
    fn new(default: T) -> Self {
        Self {
            entries: BTreeMap::from([(0, default)]),
            next_id: 0,
            parts: 0,
            wearers: BTreeMap::new(),
        }
    }

    fn get(&self, id: u32) -> Option<&T> {
        self.entries.get(&id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut T> {
        self.entries.get_mut(&id)
    }

    fn insert_with(&mut self, create: impl FnOnce() -> Result<T>) -> Result<u32> {
        let id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error("GPU mesh handles exhausted".into()))?;
        let mesh = create()?;
        self.entries.insert(id, mesh);
        self.next_id = id;
        Ok(id)
    }

    fn remove(&mut self, id: u32) -> Result<()> {
        if id == 0 {
            return Err(Error("cannot unload the default GPU mesh".into()));
        }
        self.wearers.remove(&id);
        self.entries
            .remove(&id)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        Ok(())
    }
}

impl MeshPool<GpuMesh> {
    /// The vertices of a mesh are elsewhere, or reach farther: those that show
    /// them follow.
    fn follow(&mut self, mesh: u32) {
        let Some(wearers) = self.wearers.get_mut(&mesh) else {
            return;
        };
        let Some(from) = self.entries.get(&mesh) else {
            return;
        };
        let (vertices, first_byte, bounds) = (from.vertices.clone(), from.first_byte, from.bounds);
        let entries = &mut self.entries;
        wearers.retain(|wearer| {
            let own = entries.get_mut(wearer);
            let Some(own) = own.filter(|own| own.shows == Some(mesh)) else {
                return false;
            };
            if own.first_byte != first_byte || own.vertices != vertices {
                (own.vertices, own.first_byte) = (vertices.clone(), first_byte);
            }
            own.bounds = bounds;
            true
        });
    }
}

/// Trusted access to the current color attachment during a registered pass.
pub struct RenderExtensionContext<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub target: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub size: [u32; 2],
    pub viewport: [u32; 4],
    pub camera: &'a Camera3d,
}

type ExtensionEncoder = dyn for<'a> FnMut(RenderExtensionContext<'a>) -> Result<()>;

pub use crate::scene3d::DEFAULT_BACKGROUND;

pub struct Renderer3d {
    gpu: GpuSurface,
    depth: wgpu::TextureView,
    pipelines: MeshPipelines,
    samples: Samples,
    /// Those the card has.
    able: Vec<u32>,
    targets: Targets,
    pipeline_layout: wgpu::PipelineLayout,
    material_layout: wgpu::BindGroupLayout,
    camera_layout: wgpu::BindGroupLayout,
    custom_pipelines: Option<Arc<MeshPipelines>>,
    surface_pipelines: BTreeMap<u32, Arc<MeshPipelines>>,
    /// Every custom shader by its text: compiled once.
    shaders: BTreeMap<Arc<str>, Worn>,
    /// Wait for a shader that is needed rather than draw without it.
    patient: bool,
    geometries: dynamic::Geometries,
    post: Option<PostProcess>,
    post_settings: PostSettings,
    meshes: MeshPool<GpuMesh>,
    vertex_upload: Vec<Vertex>,
    instances: wgpu::Buffer,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    visible: Vec<Instance3d>,
    /// How each instance of the frame is drawn ([`sort_instances`]).
    kinds: Vec<u8>,
    /// Instances that let something through: how far, mesh, instance.
    see_through: Vec<(f32, u32, Instance3d)>,
    time: f32,
    front_view: Option<f32>,
    game_values: [f32; 16],
    /// (mesh, first instance, end, mirrored)
    draws: Vec<(u32, u32, u32, bool)>,
    culling: bool,
    lighting: Lighting,
    environment: EnvironmentSettings,
    /// What the player chose instead of the scene's.
    reflections: Option<Reflections>,
    /// What the camera shows behind the scene, for reflections.
    around: Surroundings,
    fog: Fog,
    normal_mapping: bool,
    local_lights: Vec<LocalLight>,
    suns: Vec<Lighting>,
    lamps: lamps::LampBuffers,
    pictures: GpuPictures,
    skinner: skin::Skinner,
    shadows: ShadowSettings,
    shadow_map: ShadowMap,
    taker: Taker,
    /// Of the window.
    history: Option<History>,
    depths: Depths,
    /// The one `camera_group` has; 0: none.
    seen_history: u64,
    farthest: Farthest,
    lamp_shadows: LampShadows,
    lamp_maps: LampMaps,
    environment_maps: EnvironmentMaps,
    timer: Option<GpuTimer>,
    stats: RenderStats,
    frame_plan: FramePlan,
    extension_specs: Vec<ExtensionSpec>,
    extensions: Vec<Box<ExtensionEncoder>>,
    effect_gpu: effects::EffectRenderer,
    screen: screen::ScreenRenderer,
    /// Linear colour the opaque pass clears to (a camera's background).
    background: [f32; 3],
    effect_frame: EffectFrame,
}

/// An offscreen view (e.g. an editor Scene or Game tab): color texture
/// that windows can sample, with its own depth and post-processing buffers.
pub struct RenderTarget {
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    depth: wgpu::TextureView,
    post: Option<PostProcess>,
    history: Option<History>,
    depths: Depths,
}

impl RenderTarget {
    /// Color result in the renderer's format, usable as a texture binding.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

/// Where a frame is encoded.
struct FrameTarget<'a> {
    view: &'a wgpu::TextureView,
    depth: &'a wgpu::TextureView,
    /// What `view` is of.
    texture: &'a wgpu::Texture,
    history: &'a mut Option<History>,
    depths: &'a mut Depths,
    post: Option<&'a mut PostProcess>,
    size: [u32; 2],
    viewport: [u32; 4],
}

/// What every mesh pass reads: the camera, the sun's shadow maps and the
/// light of the sky.
fn camera_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    camera: &wgpu::Buffer,
    shadow_map: &ShadowMap,
    environment_maps: &EnvironmentMaps,
    (lamps, lamp_shadows): (&lamps::LampBuffers, &LampShadows),
    [near_light, near_place]: &[wgpu::TextureView; 2],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Axiom camera bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&shadow_map.view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&shadow_map.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&environment_maps.specular),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&environment_maps.diffuse),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(&environment_maps.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: lamps.lamps.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: lamps.cells.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&lamp_shadows.view),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: lamp_shadows.matrices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&environment_maps.table),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(near_light),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(near_place),
            },
        ],
    })
}

/// Room for the objects of a frame; larger once there are more.
fn instance_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Axiom mesh instances"),
        size: (count * std::mem::size_of::<Instance3d>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl Renderer3d {
    pub async fn new(window: Arc<Window>) -> Result<Self> {
        Self::new_inner(GpuSurface::new(window).await?, None).await
    }

    /// [`Self::new`] whose window shows a colour as soon as there is a
    /// graphics card, before anything else. `there` is called then.
    pub async fn opening(
        window: Arc<Window>,
        color: [f64; 3],
        there: impl FnOnce(),
    ) -> Result<Self> {
        let mut gpu = GpuSurface::new(window).await?;
        fill(&mut gpu, color)?;
        there();
        Self::new_inner(gpu, None).await
    }

    /// [`Self::new`] through another graphics API than those in `without`.
    pub async fn new_without(window: Arc<Window>, without: wgpu::Backends) -> Result<Self> {
        Self::new_inner(GpuSurface::new_without(window, without).await?, None).await
    }

    /// Wait for the screen on a thread of its own: after this a frame is
    /// asked for with [`Self::ask_frame`], `wake` is called from that thread
    /// when it is there, and rendering without one draws nothing.
    pub fn wait_apart(&mut self, wake: crate::gpu::Wake) -> Result<()> {
        self.gpu.wait_apart(wake)
    }

    /// Ask for the next frame, not before `from`.
    pub fn ask_frame(&mut self, from: Instant) -> Result<()> {
        self.gpu.ask_frame(from)
    }

    pub fn frame_ready(&mut self) -> Result<bool> {
        self.gpu.frame_ready()
    }

    /// Let go of a frame that will not be drawn into.
    pub fn drop_frame(&mut self) {
        self.gpu.drop_frame();
    }

    /// How long the frame that was asked for has been waited for.
    pub fn frame_waits(&self, now: Instant) -> Option<std::time::Duration> {
        self.gpu.frame_waits(now)
    }

    pub fn screen_times(&self) -> crate::gpu::ScreenTimes {
        self.gpu.screen_times()
    }

    /// Begin again with the window, whose screen takes no more frames.
    /// False while the old try still waits: call again later.
    pub fn reopen_screen(&mut self, window: &Arc<Window>) -> Result<bool> {
        self.gpu.reopen(window)
    }

    pub async fn new_with_asset(window: Arc<Window>, asset: &Asset) -> Result<Self> {
        Self::new_inner(GpuSurface::new(window).await?, Some(asset)).await
    }

    /// A renderer without a window that draws only into [`RenderTarget`]s
    /// of `format`, on a device shared with the host's windows.
    pub async fn offscreen(context: &GpuContext, format: wgpu::TextureFormat) -> Result<Self> {
        Self::new_inner(GpuSurface::headless(context, format), None).await
    }

    pub fn context(&self) -> &GpuContext {
        &self.gpu.context
    }

    async fn new_inner(gpu: GpuSurface, asset: Option<&Asset>) -> Result<Self> {
        let device = &gpu.device;
        // Explicit shared layouts keep mesh bind groups compatible with both paths.
        let uniform = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(ty),
            count: None,
        };
        let cube = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let lamps = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let depths = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom shared camera layout"),
            entries: &[
                uniform(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                depths(1),
                sampler(2, wgpu::SamplerBindingType::Comparison),
                cube(3),
                cube(4),
                sampler(5, wgpu::SamplerBindingType::Filtering),
                lamps(6),
                lamps(7),
                depths(8),
                lamps(9),
                texture(10, wgpu::TextureSampleType::Float { filterable: true }),
                texture(11, wgpu::TextureSampleType::Float { filterable: true }),
                texture(12, wgpu::TextureSampleType::Float { filterable: true }),
            ],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Axiom shared material layout"),
            entries: &[
                texture(0, wgpu::TextureSampleType::Float { filterable: true }),
                sampler(1, wgpu::SamplerBindingType::Filtering),
                uniform(2, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture(3, wgpu::TextureSampleType::Float { filterable: true }),
                texture(4, wgpu::TextureSampleType::Float { filterable: true }),
                texture(5, wgpu::TextureSampleType::Float { filterable: true }),
                texture(6, wgpu::TextureSampleType::Float { filterable: true }),
                texture(7, wgpu::TextureSampleType::Float { filterable: true }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Axiom shared mesh layout"),
            bind_group_layouts: &[&camera_layout, &material_layout],
            push_constant_ranges: &[],
        });
        let samples = Samples::default();
        let pipelines = MeshPipelines::new(
            Module::new(device, "Axiom 3D shader", BUILTIN),
            &pipeline_layout,
            gpu.config.format,
            [["fs_main", "fs_main_surface"], ["fs_hdr", "fs_hdr_surface"]],
            &samples,
        );
        let formats = [gpu.config.format, HDR_FORMAT];
        let able = samples::able(&gpu.context.adapter, device, &formats);
        // What nearly every scene needs first.
        pipelines.of(Kind::Plain, false).begin();
        let instances = instance_buffer(device, 1024);
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom camera uniform"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_map = ShadowMap::new(device, mesh_buffers(), &material_layout);
        let taker = Taker::new(device);
        let lamp_shadows = LampShadows::new(device);
        let environment_maps = EnvironmentMaps::new(device, &gpu.queue);
        let lamps = lamps::LampBuffers::new(device);
        let camera_group = camera_group(
            device,
            &camera_layout,
            &camera,
            &shadow_map,
            &environment_maps,
            (&lamps, &lamp_shadows),
            &taker.empty,
        );
        let mut pictures = GpuPictures {
            quality: TEXTURE_QUALITY,
            ..Default::default()
        };
        let mesh = GpuMesh::new(&gpu, &mut pictures, &material_layout, asset)?;
        let depth = depth(&gpu);
        let timer = GpuTimer::new(&gpu.device, &gpu.queue);
        let farthest = Farthest::new(&gpu.device);
        let mut effect_gpu = effects::EffectRenderer::new(&gpu.device, &gpu.queue);
        let screen = screen::ScreenRenderer::new(&gpu.device);
        // A game says what its first picture needs (`warm`), and the rest
        // comes after that one.
        if gpu.surface.is_some() {
            effect_gpu.wait_with_rest();
        } else {
            pipelines.all().for_each(Building::begin);
        }
        Ok(Self {
            gpu,
            depth,
            pipelines,
            pipeline_layout,
            material_layout,
            camera_layout,
            custom_pipelines: None,
            surface_pipelines: BTreeMap::new(),
            shaders: BTreeMap::new(),
            patient: true,
            geometries: Default::default(),
            post: None,
            post_settings: PostSettings::default(),
            meshes: MeshPool::new(mesh),
            vertex_upload: Vec::new(),
            instances,
            camera,
            camera_group,
            samples,
            able,
            targets: Default::default(),
            visible: Vec::new(),
            kinds: Vec::new(),
            see_through: Vec::new(),
            time: 0.0,
            game_values: [0.0; 16],
            front_view: None,
            draws: Vec::new(),
            culling: true,
            lighting: Lighting::default(),
            environment: EnvironmentSettings::default(),
            reflections: None,
            around: Surroundings::Color(DEFAULT_BACKGROUND),
            fog: Fog::default(),
            normal_mapping: true,
            local_lights: Vec::new(),
            suns: Vec::new(),
            lamps,
            pictures,
            skinner: Default::default(),
            shadows: ShadowSettings::default(),
            shadow_map,
            taker,
            history: None,
            depths: Depths::default(),
            farthest,
            seen_history: 0,
            lamp_shadows,
            lamp_maps: Default::default(),
            environment_maps,
            timer,
            stats: RenderStats::default(),
            frame_plan: FramePlan::new(FrameConfig::new(false, PostSettings::default()))?,
            extension_specs: Vec::new(),
            extensions: Vec::new(),
            effect_gpu,
            screen,
            background: DEFAULT_BACKGROUND,
            effect_frame: EffectFrame::default(),
        })
    }

    /// The effects drawn after the opaque scene in the next rendered view
    /// (and every later one until changed). Billboards face the camera
    /// they were built for, so hosts refill this for each view.
    pub fn effects_mut(&mut self) -> &mut EffectFrame {
        &mut self.effect_frame
    }

    /// Upload an image for projectors ([`crate::effects::ProjectorShape::Texture`]).
    pub fn upload_effect_texture(&mut self, texture: &Texture) -> Result<u32> {
        texture.validate()?;
        let texture = &*self.gpu.context.fit(texture);
        self.effect_gpu
            .upload_texture(&self.gpu.device, &self.gpu.queue, texture)
    }

    /// Replace an effect texture's image (each video frame).
    pub fn replace_effect_texture(&mut self, handle: u32, texture: &Texture) -> Result<()> {
        texture.validate()?;
        let texture = &*self.gpu.context.fit(texture);
        self.effect_gpu
            .replace_texture(&self.gpu.device, &self.gpu.queue, handle, texture)
    }

    pub fn unload_effect_texture(&mut self, handle: u32) -> Result<()> {
        self.effect_gpu.unload_texture(handle)
    }

    /// Advance GPU-simulated Visual Effects by `dt` seconds (once per game
    /// frame, not per view). Effects not listed are released.
    pub fn step_visual_effects(&mut self, dt: f32, effects: &[VisualEffectDraw]) -> Result<()> {
        self.effect_gpu
            .step(&self.gpu.device, &self.gpu.queue, dt, effects)
    }

    /// Live Visual Effects and their total particle capacity.
    pub fn visual_effect_usage(&self) -> (usize, u64) {
        (
            self.effect_gpu.visual_effect_count(),
            self.effect_gpu.particle_capacity(),
        )
    }

    /// Every mesh without a shader of its own gets this one. Compiled
    /// before it is published: failures leave the previous custom or
    /// built-in shader active. Call from an explicit host-controlled
    /// compilation boundary, not the frame loop.
    pub async fn set_custom_shader(&mut self, shader: &CustomShader) -> Result<()> {
        let pipelines = self.shared_shader(shader);
        for hdr in [false, true] {
            compiled(pipelines.of(Kind::Plain, hdr), shader)?;
        }
        self.custom_pipelines = Some(pipelines);
        Ok(())
    }

    /// The pipelines of a shader; the same text has the same ones.
    fn shared_shader(&mut self, shader: &CustomShader) -> Arc<MeshPipelines> {
        if let Some(known) = self.shaders.get(shader.source()) {
            return known.pipelines.clone();
        }
        if self.shaders.len() >= KEPT_SHADERS {
            self.shaders
                .retain(|_, worn| Arc::strong_count(&worn.pipelines) > 1);
        }
        let source: Arc<str> = shader.source().into();
        let module = Module::new(
            &self.gpu.device,
            "Axiom custom mesh shader",
            shader.source().to_owned(),
        );
        let pipelines = Arc::new(MeshPipelines::new(
            module,
            &self.pipeline_layout,
            self.gpu.config.format,
            [
                ["fs_custom_main", "fs_custom_main_surface"],
                ["fs_custom_hdr", "fs_custom_hdr_surface"],
            ],
            &self.samples,
        ));
        let worn = Worn {
            pipelines: pipelines.clone(),
            name: shader.name().map(str::to_owned),
            told: false,
        };
        self.shaders.insert(source, worn);
        pipelines
    }

    /// The pipelines a mesh with this material is likely to be drawn with.
    fn likely(&self, settings: &MaterialSettings) -> Vec<(Kind, bool)> {
        let kinds: &[Kind] = match (settings.blend, settings.sides) {
            (Blend::Alpha, Sides::Both) => &[Kind::ThroughFront, Kind::ThroughBack],
            (Blend::Alpha, _) => &[Kind::ThroughFront],
            (_, Sides::Both) => &[Kind::Both],
            _ => &[Kind::Plain],
        };
        let hdr = self.post_settings.enabled;
        kinds.iter().map(|kind| (*kind, hdr)).collect()
    }

    /// Assign a validated shader only to this mesh/material batch. Set the
    /// material first: its blending says what is compiled.
    pub async fn set_surface_shader(&mut self, handle: u32, shader: &CustomShader) -> Result<()> {
        let Some(settings) = self.meshes.get(handle).map(|mesh| mesh.settings) else {
            return Err(Error("unknown surface shader batch".into()));
        };
        if handle == 0 {
            return Err(Error("unknown surface shader batch".into()));
        }
        let pipelines = self.shared_shader(shader);
        for (kind, hdr) in self.likely(&settings) {
            let pipeline = pipelines.of(kind, hdr);
            if self.patient {
                compiled(pipeline, shader)?;
            } else {
                pipeline.begin();
            }
        }
        self.surface_pipelines.insert(handle, pipelines);
        Ok(())
    }

    /// Frames do not wait for shaders that are not compiled yet: meshes are
    /// drawn with the engine's own meanwhile. Without this, which suits
    /// tests and single pictures, what is drawn is complete.
    pub fn compile_apart(&mut self) {
        self.patient = false;
    }

    /// Whether a mesh can be drawn with its shader as its material stands.
    /// Also true when the shader has an error: it will not get better.
    pub fn shader_ready(&self, handle: u32) -> bool {
        let Some(mesh) = self.meshes.get(handle) else {
            return true;
        };
        self.surface_pipelines.get(&handle).is_none_or(|pipelines| {
            let likely = self.likely(&mesh.settings);
            let mut needed = likely.iter().map(|(kind, hdr)| pipelines.of(*kind, *hdr));
            needed.all(|pipeline| pipeline.done().is_some())
        })
    }

    /// Give the card a picture before the meshes that show it: they find it
    /// there, also after [`Self::start_over`], as long as it is held.
    /// Whether they are colours tells as much as is needed of all but normals.
    pub fn hold_picture(
        &mut self,
        picture: &Arc<Picture>,
        meaning: impl Into<Meaning>,
    ) -> Result<HeldPicture> {
        let meaning = meaning.into();
        let key = (picture.id(), meaning);
        let picture = self.pictures.get(&self.gpu, picture, meaning)?;
        Ok(HeldPicture {
            key,
            _picture: picture,
        })
    }

    /// Give the card the triangles of an asset before the mesh that shows
    /// them, as [`Self::hold_picture`]. Each time is for one mesh: meshes
    /// change their vertices on their own.
    pub fn hold_mesh(&mut self, asset: &Arc<Asset>) -> Result<HeldMesh> {
        let triangles = GpuTriangles::new(&self.gpu.device, Some(asset))?;
        let triangles = Arc::new(Mutex::new(Some(triangles)));
        let coming = &mut self.pictures.coming;
        coming.retain(|(_, held)| held.strong_count() > 0);
        coming.push((Arc::as_ptr(asset) as usize, Arc::downgrade(&triangles)));
        Ok(HeldMesh {
            _triangles: triangles,
            _asset: asset.clone(),
        })
    }

    /// For another thread, to give the card what comes later.
    pub fn uploader(&self) -> Uploader {
        let known = self.pictures.known.iter();
        Uploader {
            context: self.gpu.context.clone(),
            way: PictureWay::default(),
            // What is there need not be given again.
            made: known
                .filter_map(|(key, known)| Some((*key, known.upgrade()?)))
                .collect(),
            skins: self.skinner.pipeline(),
            effects: self.effect_gpu.texture_uploader(),
            held: BTreeMap::new(),
        }
    }

    /// Take in textures of an [`Uploader`], after [`Self::start_over`].
    pub fn adopt_effects(&mut self, held: HeldEffects) {
        self.effect_gpu.adopt(held.0);
    }

    /// Meshes find a picture of an [`Uploader`] as long as it is held.
    pub fn adopt_picture(&mut self, held: &HeldPicture) {
        let known = &mut self.pictures.known;
        if known
            .get(&held.key)
            .is_none_or(|own| own.strong_count() == 0)
        {
            known.insert(held.key, Arc::downgrade(&held._picture));
        }
    }

    /// The same for the triangles of a mesh.
    pub fn adopt_mesh(&mut self, held: &HeldMesh) {
        let coming = &mut self.pictures.coming;
        coming.retain(|(_, held)| held.strong_count() > 0);
        let place = Arc::as_ptr(&held._asset) as usize;
        coming.push((place, Arc::downgrade(&held._triangles)));
    }

    /// Forget the scene, for another one in the same window: its meshes,
    /// textures and settings. Compiled shaders stay.
    pub fn start_over(&mut self) -> Result<()> {
        let mesh = GpuMesh::new(&self.gpu, &mut self.pictures, &self.material_layout, None)?;
        let meshes = std::mem::replace(&mut self.meshes, MeshPool::new(mesh));
        self.surface_pipelines.clear();
        self.custom_pipelines = None;
        self.geometries = Default::default();
        let textures = self.effect_gpu.forget_scene();
        // To let go of thousands of buffers takes a while.
        let gone = (meshes, textures);
        let thread = std::thread::Builder::new().name("axiom-farewell".into());
        let _ = thread.spawn(move || drop(gone));
        self.effect_frame = EffectFrame::default();
        self.post_settings = PostSettings::default();
        self.lighting = Lighting::default();
        self.environment = EnvironmentSettings::default();
        self.fog = Fog::default();
        self.suns.clear();
        self.local_lights.clear();
        self.background = DEFAULT_BACKGROUND;
        self.normal_mapping = true;
        self.culling = true;
        self.time = 0.0;
        self.game_values = [0.0; 16];
        self.extension_specs.clear();
        self.extensions.clear();
        self.set_shadows(ShadowSettings::default())
    }

    /// Shadow maps of the size that is set, before a frame draws into them.
    /// Settings may change several times until then.
    fn fit_shadows(&mut self) {
        let resolution = self.shadows.resolution;
        if self.shadows.enabled && self.shadow_map.resize(&self.gpu.device, resolution) {
            self.camera_group = camera_group(
                &self.gpu.device,
                &self.camera_layout,
                &self.camera,
                &self.shadow_map,
                &self.environment_maps,
                (&self.lamps, &self.lamp_shadows),
                &self.taker.empty,
            );
            self.seen_history = 0;
            self.depths = Depths::default();
        }
    }

    /// Fill the window with one colour, while there is nothing else to show.
    pub fn show_color(&mut self, color: [f64; 3]) -> Result<bool> {
        fill(&mut self.gpu, color)
    }

    /// Whether reflections look for what stands in their way.
    fn looks_around(&self) -> bool {
        self.environment.enabled
            && self.environment.occlusion > 0.0
            && self.reflections() != Reflections::Off
    }

    /// The scene is there: compile first what its first picture needs.
    pub fn warm(&mut self) {
        let hdr = self.post_settings.enabled;
        self.pipelines.of(Kind::Plain, hdr).hurry();
        self.shadow_map.pipeline.hurry();
        let cutout = |mesh: &GpuMesh| mesh.settings.blend == Blend::Cutout;
        if self.meshes.entries.values().any(cutout) {
            self.shadow_map.cutout.hurry();
        }
        let format = if hdr {
            if self.post.is_none() {
                let format = self.gpu.config.format;
                self.post = Some(PostProcess::new(&self.gpu.device, format));
            }
            HDR_FORMAT
        } else {
            self.gpu.config.format
        };
        let samples = self.samples.get();
        self.effect_gpu.pipelines(&self.gpu.device, format, samples);
        for pipelines in self.surface_pipelines.values() {
            let begun = pipelines.all().filter(|pipeline| pipeline.pending());
            begun.for_each(Building::hurry);
        }
        // What is hidden and what surfaces reflect comes when it is there: the
        // first picture does not wait for it.
        self.farthest.pipeline().begin();
        if self.looks_around() {
            self.taker.take.begin();
            self.taker.shrink.begin();
            self.taker.reflect.begin();
        }
    }

    /// The first picture has been drawn: compile what others may need.
    pub fn compile_rest(&mut self) {
        self.pipelines.now().for_each(Building::begin_later);
        self.shadow_map.cutout.begin_later();
        self.farthest.pipeline().begin_later();
        self.taker.take.begin_later();
        self.taker.shrink.begin_later();
        self.taker.reflect.begin_later();
        self.effect_gpu.begin_rest();
        if self.can_skin() {
            self.skinner.pipeline().begin(&self.gpu.device);
        }
        let textures = self.effect_gpu.texture_layout();
        self.screen
            .pipeline(&self.gpu.device, self.gpu.config.format, textures);
    }

    /// Compile all there may ever be a need for, and wait for it: so that the
    /// compiled shaders are kept ([`crate::gpu::keep_shaders`]).
    pub fn prepare(&mut self, shaders: &[CustomShader]) {
        let device = self.gpu.device.clone();
        for surface in [true, false] {
            self.samples.set_surface(surface);
            let own = shaders.iter().map(|shader| self.shared_shader(shader));
            let own: Vec<Arc<MeshPipelines>> = own.collect();
            let own = own.iter().map(|own| &**own);
            let all = own.chain([&self.pipelines]).flat_map(MeshPipelines::now);
            let all: Vec<Building> = all.cloned().collect();
            all.iter().for_each(Building::begin);
            // Whose shader has an error is told when it is worn.
            all.iter().for_each(|pipeline| _ = pipeline.wait());
        }
        let taker = [&self.taker.take, &self.taker.shrink, &self.taker.reflect];
        let shadows = [&self.shadow_map.pipeline, &self.shadow_map.cutout];
        let others = taker.into_iter().chain(shadows);
        let others = others.chain([self.farthest.pipeline()]);
        others.clone().for_each(Building::begin);
        others.for_each(|pipeline| _ = pipeline.wait());
        let format = self.gpu.config.format;
        PostProcess::new(&device, format).wait();
        for format in [HDR_FORMAT, format] {
            self.effect_gpu.prepare(&device, format);
        }
        if self.can_skin() {
            self.skinner.pipeline().wait(&device);
        }
        let textures = self.effect_gpu.texture_layout();
        _ = self.screen.pipeline(&device, format, textures).wait();
    }

    /// Whether something the first picture needs is still being compiled.
    pub fn compiling(&self) -> bool {
        let hdr = self.post_settings.enabled;
        self.pipelines.of(Kind::Plain, hdr).pending()
            || self.shadow_map.pipeline.pending()
            || self.effect_gpu.compiling_sky()
            || self.post.as_ref().is_some_and(PostProcess::pending)
            || self
                .surface_pipelines
                .values()
                .any(|pipelines| pipelines.all().any(Building::pending))
    }

    /// Errors of custom shaders found while they were compiled apart, and
    /// pictures and models that had to be put right.
    pub fn take_shader_errors(&mut self) -> Vec<String> {
        let mut errors = self.gpu.context.take_notes();
        errors.extend(axiom_assets::take_notes());
        for worn in self.shaders.values_mut().filter(|worn| !worn.told) {
            if let Some(error) = worn.pipelines.error() {
                let name = worn.name.as_deref().unwrap_or("of a material");
                errors.push(format!(
                    "the shader {name} does not compile on this graphics card, its materials are drawn without it: {error}"
                ));
                worn.told = true;
            }
        }
        errors
    }

    pub fn has_custom_shader(&self) -> bool {
        self.custom_pipelines.is_some()
    }

    /// Built-in pipelines remain resident, so reset does not compile shaders.
    pub fn reset_custom_shader(&mut self) {
        self.custom_pipelines = None;
    }

    /// Numbers of the game, for all custom shaders (`game_value(0..15)`).
    pub fn set_game_values(&mut self, values: [f32; 16]) {
        self.game_values = values.map(|value| if value.is_finite() { value } else { 0.0 });
    }

    /// Seconds of the game, for custom shaders (`game_time()`).
    pub fn set_time(&mut self, seconds: f32) {
        self.time = if seconds.is_finite() { seconds } else { 0.0 };
    }

    pub fn set_normal_mapping(&mut self, enabled: bool) {
        self.normal_mapping = enabled;
    }

    pub fn normal_mapping(&self) -> bool {
        self.normal_mapping
    }

    /// What is behind the scene, for the light from all around and for
    /// reflections (`EnvironmentSource::Sky`).
    pub fn set_surroundings(&mut self, around: Surroundings) {
        self.around = around;
    }

    pub fn environment(&self) -> EnvironmentSettings {
        self.environment
    }

    /// The colour behind the scene (linear, 0..16 per channel).
    pub fn set_background(&mut self, color: [f32; 3]) -> Result<()> {
        if !color.iter().all(|v| (0.0..=16.0).contains(v)) {
            return Err(Error("invalid background colour".into()));
        }
        self.background = color;
        Ok(())
    }

    pub fn background(&self) -> [f32; 3] {
        self.background
    }

    pub fn set_environment(&mut self, settings: EnvironmentSettings) -> Result<()> {
        settings.validate()?;
        self.environment = settings;
        self.samples.set_surface(self.looks_around());
        Ok(())
    }

    /// How finely reflections are looked for now.
    pub fn reflections(&self) -> Reflections {
        self.reflections.unwrap_or(self.environment.reflections)
    }

    /// What the player chose; None: as the scene has it.
    pub fn set_reflections(&mut self, chosen: Option<Reflections>) {
        self.reflections = chosen;
        self.samples.set_surface(self.looks_around());
    }

    pub fn fog(&self) -> Fog {
        self.fog
    }

    /// The fog over meshes and particles; the sky and sprites have none.
    pub fn set_fog(&mut self, fog: Fog) -> Result<()> {
        fog.validate()?;
        self.fog = fog;
        Ok(())
    }

    pub fn post_settings(&self) -> PostSettings {
        self.post_settings
    }

    pub fn set_post_settings(&mut self, settings: PostSettings) -> Result<()> {
        settings.validate()?;
        self.post_settings = settings;
        Ok(())
    }

    pub fn shadows(&self) -> ShadowSettings {
        self.shadows
    }

    pub fn set_shadows(&mut self, settings: ShadowSettings) -> Result<()> {
        settings.validate()?;
        let most = self.gpu.device.limits().max_texture_dimension_2d;
        let resolution = settings.resolution.min(most);
        self.shadows = ShadowSettings {
            resolution,
            ..settings
        };
        Ok(())
    }

    pub fn lighting(&self) -> Lighting {
        self.lighting
    }

    pub fn set_lighting(&mut self, lighting: Lighting) -> Result<()> {
        lighting.validate()?;
        self.lighting = lighting;
        Ok(())
    }

    /// Suns besides that of [`Self::set_lighting`]; they throw no shadows.
    pub fn set_suns(&mut self, suns: &[Lighting]) -> Result<()> {
        validate_suns(suns)?;
        self.suns.clear();
        self.suns.extend_from_slice(suns);
        Ok(())
    }

    fn sun_uniform(&self) -> [[[f32; 4]; 2]; MAX_SUNS - 1] {
        let mut uniform = [[[0.0; 4]; 2]; MAX_SUNS - 1];
        for (target, sun) in uniform.iter_mut().zip(&self.suns) {
            let way = Vec3::from_array(sun.direction).normalize();
            let color = Vec3::from_array(sun.color);
            *target = [
                way.extend(sun.intensity).to_array(),
                color.extend(0.0).to_array(),
            ];
        }
        uniform
    }

    /// Lamps of the last frame that want shadows and had none, as there were
    /// too many ([`crate::lamp_shadows::MAX_LAMP_MAPS`]).
    pub fn lamps_without_shadows(&self) -> usize {
        self.lamp_maps.left_out
    }

    pub fn local_lights(&self) -> &[LocalLight] {
        &self.local_lights
    }

    /// Reject the whole candidate before replacing the live light list.
    pub fn set_local_lights(&mut self, lights: &[LocalLight]) -> Result<()> {
        validate_local_lights(lights)?;
        self.local_lights.clear();
        self.local_lights.extend_from_slice(lights);
        Ok(())
    }

    pub fn set_light_rig(&mut self, rig: &LightRig) -> Result<()> {
        rig.validate()?;
        self.lighting = rig.directional;
        self.local_lights.clear();
        self.local_lights.extend_from_slice(&rig.local);
        self.suns.clone_from(&rig.more);
        Ok(())
    }

    /// Most recently compiled executable frame plan.
    /// Register a named native color pass. Compile before publishing so
    /// invalid or duplicate registrations leave the active plan unchanged.
    pub fn register_extension(
        &mut self,
        spec: ExtensionSpec,
        encode: impl for<'a> FnMut(RenderExtensionContext<'a>) -> Result<()> + 'static,
    ) -> Result<()> {
        let mut specs = self.extension_specs.clone();
        specs.push(spec);
        let config = FrameConfig::new(self.shadows.enabled, self.post_settings);
        let plan = FramePlan::with_extensions(config, &specs)?;
        self.extensions.push(Box::new(encode));
        self.extension_specs = specs;
        self.frame_plan = plan;
        Ok(())
    }

    pub fn remove_extension(&mut self, name: &str) -> Result<()> {
        let index = self
            .extension_specs
            .iter()
            .position(|spec| spec.name == name)
            .ok_or_else(|| Error("unknown render extension".into()))?;
        let mut specs = self.extension_specs.clone();
        specs.remove(index);
        let config = FrameConfig::new(self.shadows.enabled, self.post_settings);
        let plan = FramePlan::with_extensions(config, &specs)?;
        drop(self.extensions.remove(index));
        self.extension_specs = specs;
        self.frame_plan = plan;
        Ok(())
    }

    pub fn extension_specs(&self) -> &[ExtensionSpec] {
        &self.extension_specs
    }

    pub fn frame_plan(&self) -> &FramePlan {
        &self.frame_plan
    }

    pub fn stats(&self) -> RenderStats {
        self.stats
    }

    pub fn set_culling(&mut self, enabled: bool) {
        self.culling = enabled;
    }

    /// Change presentation preference. If no non-FIFO mode is supported,
    /// keep the original FIFO-compatible mode. Compositors may still limit FPS.
    pub fn set_vsync(&mut self, enabled: bool) {
        self.gpu.set_vsync(enabled);
    }

    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.gpu.config.present_mode
    }

    pub fn timestamp_supported(&self) -> bool {
        self.timer.is_some()
    }

    pub fn adapter_name(&self) -> &str {
        &self.gpu.adapter_name
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.gpu.resize(width, height);
        if !self.gpu.suspended {
            self.depth = depth(&self.gpu);
        }
    }

    /// Upload an immutable mesh/material once. Handles are local to this renderer.
    /// Update the shared material uniform without replacing geometry or textures.
    /// Tint remains a per-instance multiplier owned by the caller.
    pub fn set_material(&mut self, handle: u32, settings: MaterialSettings) -> Result<()> {
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        settings.validate(mesh.has_normal)?;
        if mesh.settings != settings {
            let uniform = MaterialUniform::of(settings, mesh.map_flags);
            self.gpu
                .queue
                .write_buffer(&mesh.material_buffer, 0, bytemuck::bytes_of(&uniform));
            mesh.settings = settings;
        }
        Ok(())
    }

    pub fn material(&self, handle: u32) -> Result<MaterialSettings> {
        self.meshes
            .get(handle)
            .map(|mesh| mesh.settings)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))
    }

    pub fn upload_asset(&mut self, asset: &Asset) -> Result<u32> {
        let gpu = &self.gpu;
        let layout = &self.material_layout;
        let pictures = &mut self.pictures;
        self.meshes
            .insert_with(|| GpuMesh::new(gpu, pictures, layout, Some(asset)))
    }

    pub fn upload_surface(
        &mut self,
        surface: &axiom_assets::surfaces::ResolvedSurface,
    ) -> Result<u32> {
        self.upload_asset(&surface.asset)
    }

    /// Drop renderer ownership of a nondefault mesh. Previously submitted
    /// GPU work retains its resources through wgpu. Stale handles are rejected.
    pub fn unload_asset(&mut self, handle: u32) -> Result<()> {
        self.meshes.remove(handle)?;
        self.surface_pipelines.remove(&handle);
        Ok(())
    }

    /// Prepare a replacement before publishing it under the same handle.
    /// This restores manifest material defaults; hosts may reapply overrides.
    pub fn replace_asset(&mut self, handle: u32, asset: &Asset) -> Result<()> {
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        let replacement = GpuMesh::new(
            &self.gpu,
            &mut self.pictures,
            &self.material_layout,
            Some(asset),
        )?;
        *mesh = replacement;
        self.surface_pipelines.remove(&handle);
        Ok(())
    }

    /// The field of view in degrees of what is drawn over the world
    /// ([`crate::scene3d::IN_FRONT`]); `None` draws it like all the rest.
    pub fn set_front_view(&mut self, fov_degrees: Option<f32>) {
        self.front_view = fov_degrees.map(|fov| fov.clamp(1.0, 179.0));
    }

    /// Smooth edges: how many samples each pixel has, 1, 2, 4 or 8. The most
    /// the graphics card can of those up to `count`; what it is now.
    pub fn set_samples(&mut self, count: u32) -> u32 {
        let fits = self.able.iter().filter(|own| **own <= count.max(1));
        let count = fits.max().copied().unwrap_or(1);
        if self.samples.get() != count {
            self.samples.set(count);
            self.targets.clear();
        }
        count
    }

    pub fn samples(&self) -> u32 {
        self.samples.get()
    }

    /// How finely the pictures of materials are sampled: 0 as they are, 1
    /// with their smaller copies, 2 and 3 also at flat angles.
    pub fn set_texture_quality(&mut self, quality: u32) {
        let quality = quality.min(3);
        if self.pictures.quality == quality {
            return;
        }
        self.pictures.quality = quality;
        self.pictures.sampler = None;
        let sampler = self.pictures.sampler(&self.gpu);
        for mesh in self.meshes.entries.values_mut() {
            mesh.material_group = GpuMesh::group(
                &self.gpu.device,
                &self.material_layout,
                &mesh.base,
                &mesh.maps,
                &mesh.material_buffer,
                sampler,
            );
        }
    }

    /// Write a new base color image into a mesh's texture when it has the
    /// same size (video frames). Returns false (nothing written) when the
    /// size differs or other meshes may show the picture: replace the asset
    /// instead.
    pub fn update_base_texture(&mut self, handle: u32, texture: &Texture) -> Result<bool> {
        texture.validate()?;
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        // Others may show the same file: it stays as it is.
        let own = mesh.base.file.is_none() && !mesh.base.shared.load(Relaxed);
        if !own || mesh.base.size != [texture.width, texture.height] {
            return Ok(false);
        }
        // Nor is it the picture it was for those who come later.
        let base = Arc::as_ptr(&mesh.base);
        self.pictures
            .known
            .retain(|_, known| known.as_ptr() != base);
        let texture = &*self.gpu.context.fit(texture);
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &mesh.base.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &texture.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(texture.width * 4),
                rows_per_image: Some(texture.height),
            },
            wgpu::Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
        );
        Ok(true)
    }

    /// Replace vertex contents without replacing indices, material or handle.
    /// All instances of this handle share the same deformation. Recompute
    /// culling bounds before publishing the upload.
    pub fn update_mesh_vertices(
        &mut self,
        handle: u32,
        vertices: &[axiom_assets::Vertex],
    ) -> Result<()> {
        let mesh = self
            .meshes
            .get_mut(handle)
            .ok_or_else(|| Error("unknown GPU mesh handle".into()))?;
        if vertices.len() != mesh.vertex_count {
            return Err(Error("mesh vertex count changed".into()));
        }
        let bounds = vertex_update_bounds(vertices)?;
        self.vertex_upload.clear();
        self.vertex_upload.extend(vertices.iter().map(Vertex::from));
        self.gpu.queue.write_buffer(
            &mesh.vertices,
            mesh.first_byte,
            bytemuck::cast_slice(&self.vertex_upload),
        );
        mesh.bounds = bounds;
        self.meshes.follow(handle);
        Ok(())
    }

    /// Logical live mesh buffer, texture and material uniform payload.
    /// Excludes render targets, instance buffers, driver padding and old
    /// resources still referenced by submitted GPU work.
    pub fn mesh_payload_bytes(&self) -> usize {
        self.meshes.entries.values().fold(0usize, |total, mesh| {
            total.saturating_add(mesh.payload_bytes)
        })
    }

    pub fn loaded_mesh_count(&self) -> usize {
        self.meshes.entries.len()
    }

    pub fn render(&mut self, frame: &Frame3d, camera: &Camera3d) -> Result<bool> {
        self.render_batches(&[(0, &frame.instances)], camera)
    }

    /// One draw per nonempty batch; all batches share one depth pass and instance buffer.
    pub fn render_batches(
        &mut self,
        batches: &[(u32, &[Instance3d])],
        camera: &Camera3d,
    ) -> Result<bool> {
        let size = self.size();
        self.render_with_overlay(batches, camera, [0, 0, size[0], size[1]], |_, _, _, _| {})
    }

    pub fn size(&self) -> [u32; 2] {
        [self.gpu.config.width, self.gpu.config.height]
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.gpu.config.format
    }

    /// Render a viewport, then let a trusted host encode an overlay into the same surface.
    /// The overlay must load the existing color attachment and must not present the surface.
    pub fn render_with_overlay(
        &mut self,
        batches: &[(u32, &[Instance3d])],
        camera: &Camera3d,
        viewport: [u32; 4],
        overlay: impl FnOnce(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::TextureView),
    ) -> Result<bool> {
        let size = [self.gpu.config.width, self.gpu.config.height];
        let [x, y, width, height] = viewport;
        if width == 0
            || height == 0
            || x.saturating_add(width) > size[0]
            || y.saturating_add(height) > size[1]
        {
            return Err(Error("invalid render viewport".into()));
        }
        self.validate_batches(batches)?;
        let start = Instant::now();
        let Some(output) = self.gpu.acquire()? else {
            return Ok(false);
        };
        let acquire_ms = start.elapsed().as_secs_f64() * 1000.0;
        let view = output.texture.create_view(&Default::default());
        let depth = self.depth.clone();
        let mut history = self.history.take();
        let mut depths = std::mem::take(&mut self.depths);
        let mut post = self.post.take();
        if self.post_settings.enabled && post.is_none() {
            post = Some(PostProcess::new(&self.gpu.device, self.gpu.config.format));
        }
        let result = self.encode_frame(
            FrameTarget {
                view: &view,
                depth: &depth,
                texture: &output.texture,
                history: &mut history,
                depths: &mut depths,
                post: post.as_mut(),
                size,
                viewport,
            },
            batches,
            camera,
            acquire_ms,
            Some(overlay),
        );
        self.post = post;
        self.history = history;
        self.depths = depths;
        if let Err(error) = result {
            drop(view);
            self.gpu.give_back(output);
            return Err(error);
        }
        self.gpu.present(output)?;
        Ok(true)
    }

    /// Render into an offscreen target of `size` pixels, (re)creating it
    /// when the size changes. The result stays in `target.view()`.
    pub fn render_to(
        &mut self,
        target: &mut Option<RenderTarget>,
        size: [u32; 2],
        batches: &[(u32, &[Instance3d])],
        camera: &Camera3d,
    ) -> Result<()> {
        let size = [size[0].clamp(1, 8192), size[1].clamp(1, 8192)];
        self.validate_batches(batches)?;
        if target.as_ref().is_none_or(|target| target.size != size) {
            let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Axiom view target"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.gpu.config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            *target = Some(RenderTarget {
                size,
                view: texture.create_view(&Default::default()),
                texture,
                depth: depth_texture(&self.gpu.device, size),
                post: target.take().and_then(|target| target.post),
                history: None,
                depths: Depths::default(),
            });
        }
        let target = target.as_mut().expect("render target");
        if self.post_settings.enabled && target.post.is_none() {
            target.post = Some(PostProcess::new(&self.gpu.device, self.gpu.config.format));
        }
        self.encode_frame(
            FrameTarget {
                view: &target.view,
                depth: &target.depth,
                texture: &target.texture,
                history: &mut target.history,
                depths: &mut target.depths,
                post: target.post.as_mut(),
                size,
                viewport: [0, 0, size[0], size[1]],
            },
            batches,
            camera,
            0.0,
            None::<fn(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::TextureView)>,
        )
    }

    fn validate_batches(&self, batches: &[(u32, &[Instance3d])]) -> Result<()> {
        let mut total = 0usize;
        for &(id, instances) in batches {
            if self.meshes.get(id).is_none() {
                return Err(Error("unknown GPU mesh handle".into()));
            }
            total = total.saturating_add(instances.len());
        }
        if total > MAX_ENTITIES {
            return Err(Error(format!(
                "a frame has at most {MAX_ENTITIES} objects, this one {total}: show fewer or join their meshes"
            )));
        }
        self.effect_gpu.validate(&self.effect_frame)
    }

    fn encode_frame(
        &mut self,
        target: FrameTarget<'_>,
        batches: &[(u32, &[Instance3d])],
        camera: &Camera3d,
        acquire_ms: f64,
        overlay: Option<
            impl FnOnce(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::TextureView),
        >,
    ) -> Result<()> {
        self.fit_shadows();
        let skins = self.encode_skins();
        let wardrobe = Wardrobe {
            builtin: &self.pipelines,
            custom: self.custom_pipelines.as_ref(),
            surfaces: &self.surface_pipelines,
            patient: self.patient,
        };
        let FrameTarget {
            view,
            depth,
            texture,
            history,
            depths,
            post: mut post_target,
            size,
            viewport,
        } = target;
        let config = FrameConfig::new(self.shadows.enabled, self.post_settings);
        if self.frame_plan.config() != config {
            self.frame_plan = FramePlan::with_extensions(config, &self.extension_specs)?;
        }
        let [x, y, width, height] = viewport;
        let total: usize = batches.iter().map(|(_, instances)| instances.len()).sum();
        let aspect = width as f32 / height as f32;
        let view_projection = camera.view_projection(aspect)?;
        if let Some(timer) = &mut self.timer {
            timer.poll(&self.gpu.device);
        }
        let start = Instant::now();
        // What is drawn over the world has the nearest hundredth of the
        // depth for itself: walls the camera touches are behind it.
        let deep = camera.drawn(aspect)?;
        let (front_projection, front_drawn) = match self.front_view {
            Some(fov_degrees) => {
                let front = Camera3d {
                    fov_degrees,
                    ..*camera
                };
                let mut nearer = Mat4::from_scale(Vec3::new(1.0, 1.0, 0.01));
                nearer.w_axis.z = 0.99;
                let own = front.view_projection(aspect)?;
                (own, nearer * front.drawn(aspect)?)
            }
            None => (view_projection, deep),
        };
        // A single picture is complete: it has none before it to go by. And
        // few objects are drawn sooner than found to be hidden.
        let hiding =
            self.culling && !self.patient && camera.orthographic.is_none() && total >= WORTH_HIDING;
        if hiding {
            self.gpu.device.poll(wgpu::Maintain::Poll);
            depths.look();
        } else {
            *depths = Depths::default();
        }
        let behind = depths.behind(camera.eye.into()).filter(|_| hiding);
        let frustums = [view_projection, front_projection].map(Frustum::new);
        let seen = |instance: &Instance3d, bounds| {
            let (_, front) = in_front(instance.color[3]);
            let model = Mat4::from_cols_array_2d(&instance.model);
            frustums[usize::from(front)].visible(model, bounds)
                && !(behind.as_ref().filter(|_| !front))
                    .is_some_and(|own| own.hides(&model, bounds))
        };
        self.visible.clear();
        self.draws.clear();
        let mut visible_count = 0usize;
        self.see_through.clear();
        // Mirrored instances are drawn separately, culling the other face.
        let culling = self.culling;
        sort_instances(&mut self.kinds, &self.meshes, batches, |mesh, instance| {
            if culling && !seen(instance, mesh.bounds) {
                OUT_OF_SIGHT
            } else if is_blended(instance, &mesh.settings) {
                BLENDED
            } else if mirrored(instance) {
                MIRRORED
            } else {
                PLAIN
            }
        });
        // One batch that is seen whole is uploaded as it is. Several are put
        // together: a write for each costs more than copying all of them.
        let filled = batches.iter().filter(|(_, own)| !own.is_empty()).count();
        let pack = filled > 1 || self.kinds.iter().any(|kind| *kind != PLAIN);
        let mut begin = 0;
        for &(id, instances) in batches {
            let kinds = &self.kinds[begin..begin + instances.len()];
            begin += instances.len();
            if !pack {
                let first = visible_count as u32;
                visible_count += instances.len();
                if !instances.is_empty() {
                    self.draws.push((id, first, visible_count as u32, false));
                }
                continue;
            }
            for (kind, mirror) in [(PLAIN, false), (MIRRORED, true)] {
                let first = self.visible.len() as u32;
                let alike = instances.iter().zip(kinds).filter(|(_, own)| **own == kind);
                self.visible.extend(alike.map(|(instance, _)| *instance));
                visible_count = self.visible.len();
                if visible_count as u32 != first {
                    self.draws.push((id, first, visible_count as u32, mirror));
                }
            }
            if !kinds.contains(&BLENDED) {
                continue;
            }
            let mesh = self.meshes.get(id).expect("validated mesh handle");
            let middle = mesh.bounds.center;
            for (instance, _) in instances
                .iter()
                .zip(kinds)
                .filter(|(_, own)| **own == BLENDED)
            {
                let model = Mat4::from_cols_array_2d(&instance.model);
                // By the way there, not along the view: a layer over
                // another stays before it wherever the camera turns.
                let mut far = camera.away(model.transform_point3(middle));
                if self.front_view.is_some() && in_front(instance.color[3]).1 {
                    // After everything of the world.
                    far = far.min(1e12) - 1e13;
                }
                self.see_through.push((far, id, *instance));
            }
        }
        // Far ones first; those as far as each other in the order given.
        self.see_through.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Behind the others in the buffer of the instances, in their order.
        let glass_from = visible_count as u32;
        let glass: Vec<(u32, bool)> = (self.see_through.iter())
            .map(|(_, id, instance)| (*id, mirrored(instance)))
            .collect();
        let through = self.see_through.iter();
        self.visible
            .extend(through.map(|(_, _, instance)| *instance));
        visible_count += glass.len();
        let cull_ms = start.elapsed().as_secs_f64() * 1000.0;
        let encode_start = Instant::now();
        let [eye_x, eye_y, eye_z] = camera.eye;
        let [lx, ly, lz] = self.lighting.direction;
        let [r, g, b] = self.lighting.color;
        let cascades = if self.shadows.enabled {
            Some(self.shadows.cascades(self.lighting, camera, aspect)?)
        } else {
            None
        };
        let slice = |index: usize| cascades.as_ref().map(|cascades| cascades[index]);
        let ahead = camera.forward();
        let cells = self
            .lamps
            .cells(&self.local_lights, view_projection, camera);
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        self.lamp_maps = LampMaps::of(&self.local_lights, camera, view_projection);
        let maps = &self.lamp_maps;
        let more = self
            .lamp_shadows
            .fit(device, &self.shadow_map, maps.views.len());
        let relit = self
            .environment_maps
            .follow(device, queue, self.environment, &self.around);
        let looks = self.looks_around();
        if !looks {
            *history = None;
        }
        // Nothing is shiny where nothing is drawn.
        let looks = looks && visible_count > 0;
        if let Some(history) = history.as_mut().filter(|_| !looks) {
            history.camera = None;
        }
        let last = looks.then(|| {
            let sizes = [[width, height], size];
            History::of(history, device, sizes, self.reflections())
        });
        let last = last.as_deref();
        let (found, seen) = last.map_or((&self.taker.empty, 0), History::found);
        let moved = std::mem::replace(&mut self.seen_history, seen) != seen;
        let first = &maps.first;
        if self
            .lamps
            .write(device, queue, &self.local_lights, first, &cells)
            || more
            || relit
            || moved
        {
            self.camera_group = camera_group(
                device,
                &self.camera_layout,
                &self.camera,
                &self.shadow_map,
                &self.environment_maps,
                (&self.lamps, &self.lamp_shadows),
                found,
            );
        }
        let turn = match self.environment.source {
            EnvironmentSource::Sky => 0.0,
            EnvironmentSource::Studio => self.environment.rotation_degrees,
        };
        let (sin, cos) = turn.to_radians().sin_cos();
        let uniform = CameraUniform {
            view_projection: deep.to_cols_array_2d(),
            eye: [eye_x, eye_y, eye_z, 1.0],
            light_direction_intensity: [lx, ly, lz, self.lighting.intensity],
            light_color: [
                r,
                g,
                b,
                if looks {
                    self.environment.occlusion
                } else {
                    0.0
                },
            ],
            shadow_projections: std::array::from_fn(|index| {
                slice(index)
                    .map_or(Mat4::IDENTITY, |slice| slice.view_projection)
                    .to_cols_array_2d()
            }),
            shadow_biases: std::array::from_fn(|index| {
                slice(index).map_or(0.0, |slice| slice.texel / slice.depth)
            }),
            shadow_params: [
                if self.shadows.enabled { 1.0 } else { 0.0 },
                self.shadows.distance,
                1.0 / width as f32,
                1.0 / height as f32,
            ],
            local_count: [
                self.local_lights.len().min(UNIFORM_LIGHTS) as u32,
                self.suns.len() as u32,
                0,
                0,
            ],
            local_lights: lamps::first(&self.local_lights),
            environment: [
                if self.environment.enabled { 1.0 } else { 0.0 },
                self.environment.intensity,
                sin,
                cos,
            ],
            environment_params: [
                RADIANCE_SCALE,
                (SPECULAR_LEVELS - 1) as f32,
                if self.normal_mapping { 1.0 } else { 0.0 },
                self.time,
            ],
            lamp_grid: cells.grid,
            lamp_layers: cells.layers,
            game_values: self.game_values,
            front_projection: front_drawn.to_cols_array_2d(),
            fog: self.fog.uniform(),
            suns: self.sun_uniform(),
            ahead: {
                let flat = f32::from(u8::from(camera.orthographic.is_some()));
                ahead.extend(flat).to_array()
            },
            former: (last.and_then(|last| last.camera))
                .unwrap_or(Mat4::IDENTITY)
                .to_cols_array_2d(),
            former_shape: {
                let flag = |own: bool| f32::from(u8::from(own));
                let there = last.is_some_and(|last| last.camera.is_some());
                let flat = camera.orthographic.is_some();
                [flag(there), flag(flat), x as f32, y as f32]
            },
        };
        self.gpu
            .queue
            .write_buffer(&self.camera, 0, bytemuck::bytes_of(&uniform));
        let count = if pack {
            self.visible.len()
        } else {
            batches.iter().map(|(_, instances)| instances.len()).sum()
        };
        let bytes = (count * std::mem::size_of::<Instance3d>()) as u64;
        if bytes > self.instances.size() {
            self.instances = instance_buffer(&self.gpu.device, count.next_power_of_two());
        }
        let instances: &[Instance3d] = match pack {
            true => &self.visible,
            false => (batches.iter().map(|(_, own)| *own))
                .find(|own| !own.is_empty())
                .unwrap_or_default(),
        };
        let mut instance_writes = 0;
        if !instances.is_empty() {
            let bytes = bytemuck::cast_slice(instances);
            self.gpu.queue.write_buffer(&self.instances, 0, bytes);
            instance_writes += 1;
        }
        let measure = self.timer.as_ref().is_some_and(GpuTimer::ready);
        if self.post_settings.enabled {
            if let Some(post) = post_target.as_deref_mut() {
                post.prepare(&self.gpu.device, &self.gpu.queue, size, self.post_settings);
            }
        }
        let post = post_target
            .as_deref()
            .filter(|_| self.post_settings.enabled);
        let color_view = post.map_or(view, PostProcess::scene_view);
        let scene_format = post.map_or(self.gpu.config.format, |_| HDR_FORMAT);
        // The scene is drawn there, and is then one colour for each pixel.
        let samples = self.samples.get();
        let mut targets = std::mem::take(&mut self.targets);
        let (drawn, tested, surfaces) = match samples > 1 {
            true => {
                let target = targets.of(&self.gpu.device, samples, size, scene_format, looks);
                let own = (target.color.clone(), target.depth.clone());
                (own.0, own.1, target.surface.clone())
            }
            false => (color_view.clone(), depth.clone(), None),
        };
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Axiom 3D frame"),
            });
        let mut shadow_draw_calls = 0;
        let mut shadow_uploaded_bytes = 0;
        let mut post_draw_calls = 0;
        let mut extension_passes = 0;
        let mut screen_uploaded_bytes = 0;
        let mut effect_draw_calls = 0;
        let keep_depth =
            self.effect_gpu.active(&self.effect_frame) || !glass.is_empty() || looks || hiding;
        let mut overlay = overlay;
        if !self.lamp_maps.views.is_empty() {
            let maps = &self.lamp_maps;
            let (device, queue) = (&self.gpu.device, &self.gpu.queue);
            let lamps = &mut self.lamp_shadows;
            shadow_uploaded_bytes += lamps.prepare(device, queue, maps, &self.meshes, batches);
            let count = maps.views.len();
            shadow_draw_calls += lamps.encode(&mut encoder, &self.shadow_map, &self.meshes, count);
        }
        for &kind in self.frame_plan.passes() {
            match kind {
                FramePass::Shadow => {
                    shadow_uploaded_bytes += self.shadow_map.prepare(
                        &self.gpu.device,
                        &self.gpu.queue,
                        cascades.as_ref().expect("enabled shadows"),
                        &self.meshes,
                        batches,
                    );
                    shadow_draw_calls += self.shadow_map.encode(&mut encoder, &self.meshes);
                }
                FramePass::Opaque => {
                    {
                        // What the surfaces are like, for reflections.
                        let surface = history.as_ref().filter(|_| looks).map(|history| {
                            let many = surfaces.as_ref();
                            wgpu::RenderPassColorAttachment {
                                view: many.unwrap_or(&history.surface),
                                resolve_target: many.map(|_| &history.surface),
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color {
                                        r: 0.5,
                                        g: 0.5,
                                        b: 1.0,
                                        a: 0.0,
                                    }),
                                    store: match many {
                                        Some(_) => wgpu::StoreOp::Discard,
                                        None => wgpu::StoreOp::Store,
                                    },
                                },
                            }
                        });
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Axiom opaque pass"),
                            color_attachments: &[
                                Some(wgpu::RenderPassColorAttachment {
                                    view: &drawn,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(wgpu::Color {
                                            r: f64::from(self.background[0]),
                                            g: f64::from(self.background[1]),
                                            b: f64::from(self.background[2]),
                                            a: 1.0,
                                        }),
                                        store: wgpu::StoreOp::Store,
                                    },
                                }),
                                surface,
                            ][..1 + usize::from(looks)],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: &tested,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(0.0),
                                        // Effects test against it later.
                                        store: if keep_depth {
                                            wgpu::StoreOp::Store
                                        } else {
                                            wgpu::StoreOp::Discard
                                        },
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            timestamp_writes: self
                                .timer
                                .as_ref()
                                .filter(|_| measure)
                                .map(GpuTimer::writes),
                            occlusion_query_set: None,
                        });
                        pass.set_viewport(
                            x as f32,
                            y as f32,
                            width as f32,
                            height as f32,
                            0.0,
                            1.0,
                        );
                        pass.set_scissor_rect(x, y, width, height);
                        pass.set_bind_group(0, &self.camera_group, &[]);
                        pass.set_vertex_buffer(1, self.instances.slice(..));
                        for &(id, first, end, mirror) in &self.draws {
                            let mesh = self.meshes.get(id).expect("validated mesh handle");
                            let kind = Kind::opaque(mirror, mesh.settings.sides);
                            pass.set_pipeline(wardrobe.pipeline(id, mesh, kind, post.is_some()));
                            mesh.draw(&mut pass, first..end);
                        }
                    }
                    if let Some(timer) = self.timer.as_ref().filter(|_| measure) {
                        timer.resolve(&mut encoder);
                    }
                    if samples > 1 && (looks || self.effect_gpu.reads_depth(&self.effect_frame)) {
                        targets.take_depth(&self.gpu.device, &mut encoder, depth);
                    }
                    effect_draw_calls = self.effect_gpu.encode(
                        &self.gpu.device,
                        &self.gpu.queue,
                        &mut encoder,
                        effects::EffectTarget {
                            color: &drawn,
                            format: scene_format,
                            tested: &tested,
                            depth,
                            samples,
                        },
                        viewport,
                        camera,
                        deep,
                        self.fog.uniform(),
                        &self.effect_frame,
                        effects::Glass {
                            far: self.see_through.iter().map(|own| own.0).collect(),
                            draw: &|pass, some| {
                                pass.set_bind_group(0, &self.camera_group, &[]);
                                pass.set_vertex_buffer(1, self.instances.slice(..));
                                let hdr = post.is_some();
                                let mut first = glass_from + some.start as u32;
                                let mut count = 0;
                                // Neighbours that are alike are one draw, unless
                                // each has a back to draw before its front.
                                let alike = |a: &(u32, bool), b: &(u32, bool)| {
                                    let sides = self.meshes.get(a.0).map(|m| m.settings.sides);
                                    a == b && sides != Some(Sides::Both)
                                };
                                for group in glass[some].chunk_by(alike) {
                                    let (id, mirror) = group[0];
                                    let own = first..first + group.len() as u32;
                                    first = own.end;
                                    let mesh = self.meshes.get(id).expect("validated mesh handle");
                                    if mesh.settings.sides == Sides::Both {
                                        // What is behind the front is seen through it.
                                        let kind = Kind::through(!mirror);
                                        pass.set_pipeline(wardrobe.pipeline(id, mesh, kind, hdr));
                                        mesh.draw(pass, own.clone());
                                        count += 1;
                                    }
                                    let kind = Kind::through(mirror);
                                    pass.set_pipeline(wardrobe.pipeline(id, mesh, kind, hdr));
                                    mesh.draw(pass, own);
                                    count += 1;
                                }
                                count
                            },
                        },
                    )?;
                    if samples > 1 {
                        targets.finish(&mut encoder, color_view);
                    }
                    if hiding {
                        self.farthest.take(
                            (&self.gpu.device, &self.gpu.queue),
                            &mut encoder,
                            depths,
                            (depth, viewport),
                            (deep, camera.eye.into()),
                        );
                    }
                    let looks = looks && (self.patient || self.taker.ready());
                    if let Some(history) = history.as_mut().filter(|_| looks) {
                        let source = Source {
                            view: color_view,
                            shown: post.is_none().then_some(texture),
                            from: [x, y],
                            depth,
                            eye: Eye {
                                world: deep,
                                front: front_drawn,
                                place: camera.eye.into(),
                                ahead,
                                orthographic: camera.orthographic.is_some(),
                            },
                        };
                        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
                        let camera = view_projection;
                        self.taker
                            .take(device, queue, &mut encoder, history, source, camera);
                    }
                }
                FramePass::BloomExtract
                | FramePass::BloomHorizontal
                | FramePass::BloomVertical
                | FramePass::Composite => {
                    post.expect("compiled HDR pass").encode_pass(
                        &mut encoder,
                        view,
                        kind,
                        config.bloom,
                    );
                    post_draw_calls += 1;
                }
                FramePass::Extension(index) => {
                    let scene = self.extension_specs[index].stage == ExtensionStage::SceneColor;
                    let (target, format) = if scene && post.is_some() {
                        (color_view, HDR_FORMAT)
                    } else {
                        (view, self.gpu.config.format)
                    };
                    (self.extensions[index])(RenderExtensionContext {
                        device: &self.gpu.device,
                        queue: &self.gpu.queue,
                        encoder: &mut encoder,
                        target,
                        format,
                        size,
                        viewport,
                        camera,
                    })?;
                    extension_passes += 1;
                }
                FramePass::Overlay => {
                    let screen = self.screen.encode(
                        &self.gpu.device,
                        &self.gpu.queue,
                        &mut encoder,
                        view,
                        self.gpu.config.format,
                        viewport,
                        (&self.effect_frame.screen_layers, &self.effect_frame.screen),
                        &self.effect_gpu,
                    );
                    effect_draw_calls += screen.draws;
                    screen_uploaded_bytes = screen.bytes;
                    if let Some(overlay) = overlay.take() {
                        overlay(&self.gpu.device, &self.gpu.queue, &mut encoder, view);
                    }
                }
            }
        }
        self.targets = targets;
        self.gpu
            .queue
            .submit(skins.into_iter().chain([encoder.finish()]));
        depths.ask();
        if let Some(timer) = self.timer.as_mut().filter(|_| measure) {
            timer.map();
        }
        self.stats = RenderStats {
            submitted: total,
            visible: visible_count,
            draw_calls: self.draws.len(),
            uploaded_bytes: visible_count * std::mem::size_of::<Instance3d>(),
            instance_writes,
            shadow_draw_calls,
            shadow_uploaded_bytes,
            post_draw_calls,
            screen_uploaded_bytes,
            extension_passes,
            effect_draw_calls,
            acquire_ms,
            cull_ms,
            encode_submit_ms: encode_start.elapsed().as_secs_f64() * 1000.0,
            gpu_pass_ms: self.timer.as_ref().and_then(GpuTimer::latest),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn read_pixel(context: &GpuContext, target: &RenderTarget, [x, y]: [u32; 2]) -> [u8; 4] {
        read(context, target, [x, y], [1, 1])[0]
    }

    fn read_pixels(context: &GpuContext, target: &RenderTarget) -> Vec<[u8; 4]> {
        let size = target.texture().size();
        read(context, target, [0, 0], [size.width, size.height])
    }

    fn read(
        context: &GpuContext,
        target: &RenderTarget,
        [x, y]: [u32; 2],
        [width, height]: [u32; 2],
    ) -> Vec<[u8; 4]> {
        let row = (width * 4).next_multiple_of(256);
        let device = context.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        context.queue().submit(Some(encoder.finish()));
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::Maintain::Wait);
        let bytes = buffer.slice(..).get_mapped_range();
        let rows = bytes.chunks(row as usize);
        rows.flat_map(|row| row[..width as usize * 4].as_chunks::<4>().0.to_vec())
            .collect()
    }

    #[test]
    fn the_ground_grid_reaches_the_horizon_behind_objects() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        // Looking along the Z axis, level: the horizon is row 100.
        let camera = Camera3d {
            eye: [0.0, 2.0, 0.0],
            target: [0.0, 2.0, -1.0],
            fov_degrees: 60.0,
            ..Default::default()
        };
        let cube = [Instance3d {
            model: Mat4::from_translation(Vec3::new(0.0, 0.5, -10.0)).to_cols_array_2d(),
            color: [1.0, 0.0, 0.0, 1.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, cubes: &[Instance3d]| {
            renderer
                .render_to(&mut target, [201, 200], &[(0, cubes)], &camera)
                .unwrap();
            let target = target.as_ref().unwrap();
            let pixel = |x, y| read_pixel(&context, target, [x, y]);
            (0..200)
                .map(|y| (pixel(100, y), pixel(30, y)))
                .collect::<Vec<_>>()
        };
        let plain = draw(&mut renderer, &cube);
        renderer.effects_mut().grid = Some(crate::effects::GridDraw::default());
        let grid = draw(&mut renderer, &cube);
        // The blue Z axis runs from the bottom to 80 m away, two pixels
        // under the horizon (nearer than the old grid's edge of 20 m is
        // row 117), and nothing is drawn above it.
        for row in [103, 105, 110, 190] {
            let [r, _, b, _] = grid[row].0;
            assert!(b > 60 && b > 2 * r, "row {row}: {:?}", grid[row].0);
        }
        assert_eq!(plain[..99], grid[..99]);
        // The cube covers it.
        let covered = (0..200).find(|&y| plain[y].0[0] > 60).expect("the cube");
        assert_eq!(plain[covered + 2].0, grid[covered + 2].0);
        // Beside the axis there are lines and gaps, not a solid colour.
        let side: Vec<u8> = (120..200).map(|y| grid[y].1[1]).collect();
        assert!(side.iter().any(|&v| v > 40) && side.iter().any(|&v| v < 5));
        renderer.effects_mut().grid = Some(crate::effects::GridDraw {
            cell: 0.0,
            ..Default::default()
        });
        assert!(renderer.render_to(&mut None, [8, 8], &[], &camera).is_err());
    }

    /// Triangles given to the card beforehand are taken by one mesh each,
    /// also after the scene was forgotten; one that is let go is made anew.
    #[test]
    fn held_triangles_are_for_one_mesh_each() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let asset = Arc::new(cube);
        let waiting = |renderer: &Renderer3d| {
            let held = renderer.pictures.coming.iter();
            held.filter_map(|(_, held)| held.upgrade())
                .filter(|held| held.lock().unwrap().is_some())
                .count()
        };
        let held = [0; 2].map(|_| renderer.hold_mesh(&asset).unwrap());
        assert_eq!(waiting(&renderer), 2);
        renderer.start_over().unwrap();
        let first = renderer.upload_asset(&asset).unwrap();
        assert_eq!(waiting(&renderer), 1);
        let second = renderer.upload_asset(&asset).unwrap();
        assert_eq!(waiting(&renderer), 0);
        let mesh = |id: u32| renderer.meshes.get(id).unwrap();
        assert_ne!(mesh(first).vertices, mesh(second).vertices);
        assert_eq!(mesh(first).index_count as usize, asset.mesh.indices.len());
        drop(held);
        // More meshes than were held.
        renderer.upload_asset(&asset).unwrap();
        drop(renderer.hold_mesh(&asset).unwrap());
        assert_eq!(waiting(&renderer), 0);
        let mut broken = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        broken.mesh.indices[0] = 1_000_000;
        assert!(renderer.hold_mesh(&Arc::new(broken)).is_err());
    }

    /// Red and blue panes before a green wall: they mix by their alpha, the
    /// far one first in whatever order they are given, and behind an opaque
    /// thing they are not seen.
    #[test]
    fn transparent_things_mix_by_their_distance() {
        use crate::scene3d::faded;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let glass = renderer.upload_asset(&asset).unwrap();
        let settings = |blend, sides, alpha| MaterialSettings {
            tint: [1.0, 1.0, 1.0, alpha],
            blend,
            sides,
            ..Default::default()
        };
        let flat = |z: f32, color: [f32; 3], alpha: f32| Instance3d {
            model: (Mat4::from_translation(Vec3::Z * z)
                * Mat4::from_scale(Vec3::new(4.0, 4.0, 0.1)))
            .to_cols_array_2d(),
            color: [color[0], color[1], color[2], alpha],
            values: [0.25, 0.0, 0.0, 0.0],
            glow: [0.0; 4],
        };
        let unlit = crate::scene3d::UNLIT;
        let (red, green, blue) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        let camera = Camera3d {
            eye: [0.0, 0.0, 6.0],
            target: [0.0; 3],
            fov_degrees: 40.0,
            ..Default::default()
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, panes: &[Instance3d], z: f32| {
            let wall = [flat(z, green, unlit)];
            renderer
                .render_to(
                    &mut target,
                    [32, 32],
                    &[(glass, panes), (0, &wall)],
                    &camera,
                )
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [16, 16])
        };
        let near = |got: [u8; 4], want: [f32; 3]| {
            for (got, want) in got.iter().zip(want) {
                assert!(
                    (f32::from(*got) / 255.0 - want).abs() < 0.02,
                    "{got} {want}"
                );
            }
        };
        let both = [flat(0.0, red, unlit), flat(2.0, blue, unlit)];
        let turned = [both[1], both[0]];
        for post in [false, true] {
            renderer
                .set_post_settings(PostSettings {
                    enabled: post,
                    ..Default::default()
                })
                .unwrap();
            if post {
                // The picture is graded there: only the order has to hold.
                renderer
                    .set_material(glass, settings(Blend::Alpha, Sides::Front, 0.5))
                    .unwrap();
                let first = draw(&mut renderer, &both, -2.0);
                assert_eq!(first, draw(&mut renderer, &turned, -2.0));
                assert!(
                    first[2] > first[0] && first[0] > 20 && first[1] > 20,
                    "{first:?}"
                );
                continue;
            }
            // Opaque: what is nearest, whatever its alpha says.
            renderer
                .set_material(glass, settings(Blend::Opaque, Sides::Front, 0.5))
                .unwrap();
            near(draw(&mut renderer, &both, -2.0), blue);
            // An object that fades is seen through all the same.
            let ghost = [flat(0.0, red, faded(unlit, 0.25))];
            near(draw(&mut renderer, &ghost, -2.0), [0.25, 0.75, 0.0]);
            for sides in [Sides::Front, Sides::Both] {
                renderer
                    .set_material(glass, settings(Blend::Alpha, sides, 0.5))
                    .unwrap();
                let mixed = draw(&mut renderer, &both, -2.0);
                assert_eq!(mixed, draw(&mut renderer, &turned, -2.0));
                // The backs of the panes count too when both sides show.
                near(
                    mixed,
                    match sides {
                        Sides::Front => [0.25, 0.25, 0.5],
                        Sides::Both => [0.1875, 0.0625, 0.75],
                    },
                );
                // The wall is before them.
                near(draw(&mut renderer, &both, 4.0), green);
                // Before nothing but the sky they are seen as well.
                renderer.effects_mut().sky = Some(crate::effects::SkyDraw {
                    top: green,
                    horizon: green,
                    bottom: green,
                    tint: [1.0; 3],
                    exposure: 1.0,
                    rotation: 0.0,
                    texture: None,
                });
                assert!(draw(&mut renderer, &both, -5000.0)[2] > 60);
                renderer.effects_mut().sky = None;
            }
        }
    }

    /// A picture whose right half has no alpha: there the wall behind and the
    /// light on the floor are seen, and the cutoff decides how much is a hole.
    #[test]
    fn cutouts_have_holes_that_let_light_through() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        // Faces show the picture by their place from left to right.
        for vertex in &mut asset.mesh.vertices {
            vertex.uv = [vertex.position[0] + 0.5, 0.5];
        }
        let texel = |alpha: u8| [255, 0, 0, alpha];
        let picture = Texture {
            width: 4,
            height: 1,
            rgba: [255, 255, 102, 0].map(texel).concat(),
        };
        asset.texture = Arc::new(Picture::from(picture));
        let sheet = renderer.upload_asset(&asset).unwrap();
        let set = |renderer: &mut Renderer3d, blend: Blend, cutoff: f32| {
            let settings = MaterialSettings {
                blend,
                cutoff,
                sides: Sides::Both,
                ..Default::default()
            };
            renderer.set_material(sheet, settings).unwrap();
        };
        let place = |at: Vec3, size: Vec3, color: [f32; 4]| Instance3d {
            model: (Mat4::from_translation(at) * Mat4::from_scale(size)).to_cols_array_2d(),
            color,
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let unlit = crate::scene3d::UNLIT;
        let camera = Camera3d {
            eye: [0.0, 0.0, 6.0],
            target: [0.0; 3],
            fov_degrees: 40.0,
            ..Default::default()
        };
        let mut target = None;
        let mut line = |renderer: &mut Renderer3d| {
            let wall = [place(
                Vec3::Z * -1.0,
                Vec3::new(9.0, 9.0, 0.1),
                [0.0, 1.0, 0.0, unlit],
            )];
            let red = [place(
                Vec3::ZERO,
                Vec3::new(3.0, 3.0, 0.1),
                [1.0, 1.0, 1.0, unlit],
            )];
            renderer
                .render_to(&mut target, [64, 64], &[(0, &wall), (sheet, &red)], &camera)
                .unwrap();
            let pixels = read_pixels(&context, target.as_ref().unwrap());
            // Whether it is the sheet at four places from left to right.
            [18, 27, 37, 46].map(|x| {
                let [red, green, ..] = pixels[32 * 64 + x];
                red > green
            })
        };
        set(&mut renderer, Blend::Opaque, 0.5);
        assert_eq!(line(&mut renderer), [true; 4]);
        set(&mut renderer, Blend::Cutout, 0.5);
        assert_eq!(line(&mut renderer), [true, true, false, false]);
        set(&mut renderer, Blend::Cutout, 0.2);
        assert_eq!(line(&mut renderer), [true, true, true, false]);
        // From above: the floor under the holes is lit.
        set(&mut renderer, Blend::Cutout, 0.5);
        let sun = Lighting {
            direction: [0.0, 1.0, 0.0],
            ..Default::default()
        };
        renderer.set_lighting(sun).unwrap();
        let shadows = ShadowSettings {
            enabled: true,
            ..Default::default()
        };
        renderer.set_shadows(shadows).unwrap();
        let above = Camera3d {
            eye: [0.0, 0.6, 6.0],
            target: [0.0, -1.0, 0.0],
            fov_degrees: 40.0,
            ..Default::default()
        };
        let mut target = None;
        let mut floor = |renderer: &mut Renderer3d| {
            let ground = [place(Vec3::Y * -1.5, Vec3::new(20.0, 0.1, 20.0), [1.0; 4])];
            let roof = [place(Vec3::Y * 1.5, Vec3::new(4.0, 0.1, 4.0), [1.0; 4])];
            renderer
                .render_to(
                    &mut target,
                    [64, 64],
                    &[(0, &ground), (sheet, &roof)],
                    &above,
                )
                .unwrap();
            let pixels = read_pixels(&context, target.as_ref().unwrap());
            [22, 42].map(|x| u32::from(pixels[40 * 64 + x][1]))
        };
        let [shaded, lit] = floor(&mut renderer);
        assert!(lit > shaded + 20, "{shaded} {lit}");
        set(&mut renderer, Blend::Opaque, 0.5);
        let [left, right] = floor(&mut renderer);
        assert!(
            left.abs_diff(right) < 8 && right + 20 < lit,
            "{left} {right} {lit}"
        );
    }

    /// Every way to discard goes through the compiler of the graphics API:
    /// on Windows that of Direct3D 12, which is stricter than the others.
    #[test]
    fn shaders_that_discard_compile_on_the_card() {
        let context = match pollster::block_on(GpuContext::headless()) {
            Ok(context) => context,
            Err(error) if cfg!(windows) => panic!("nothing to compile shaders with: {error}"),
            Err(_) => {
                eprintln!("no GPU adapter; skipped");
                return;
            }
        };
        let backend = context.adapter.get_info().backend;
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            assert_eq!(backend, wgpu::Backend::Dx12);
        }
        println!("compiled by {backend:?}");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        for kind in Kind::ALL {
            for hdr in [false, true] {
                let _: &wgpu::RenderPipeline = renderer.pipelines.of(kind, hdr);
            }
        }
        let unlit = "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> { return in.color; }";
        let toon = include_str!("../../../testdata/shaders/toon.wgsl");
        let others = [("unlit", unlit), ("toon", toon)];
        let shaders = crate::shader::CUTTING.iter().chain(&others);
        let failed: Vec<String> = std::thread::scope(|scope| {
            let started: Vec<_> = shaders
                .map(|(name, source)| {
                    let shader = CustomShader::new(source).unwrap().named(name);
                    let pipelines = renderer.shared_shader(&shader);
                    scope.spawn(move || {
                        let built = [false, true].map(|hdr| {
                            let built = compiled(pipelines.of(Kind::Plain, hdr), &shader);
                            built.err().map(|error| error.0)
                        });
                        built.into_iter().flatten().collect::<Vec<_>>()
                    })
                })
                .collect();
            let failed = started.into_iter().map(|one| one.join().unwrap());
            failed.flatten().collect()
        });
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// Pictures and meshes another thread gave the card are what a mesh takes
    /// that comes later: nothing is given twice.
    #[test]
    fn another_thread_gives_the_card_what_comes_later() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let red = Texture {
            width: 2,
            height: 2,
            rgba: [255, 0, 0, 255].repeat(4),
        };
        asset.texture = Arc::new(Picture::from(red));
        let asset = Arc::new(asset);
        let mut uploader = renderer.uploader();
        let given = asset.clone();
        let (picture, again, mesh) = std::thread::spawn(move || {
            let picture = uploader.picture(&given.texture, true).unwrap();
            let again = uploader.picture(&given.texture, true).unwrap();
            (picture, again, uploader.mesh(&given).unwrap())
        })
        .join()
        .unwrap();
        assert!(Arc::ptr_eq(&picture._picture, &again._picture), "once");
        renderer.adopt_picture(&picture);
        renderer.adopt_mesh(&mesh);
        let handle = renderer.upload_asset(&asset).unwrap();
        let made = renderer.meshes.get(handle).unwrap();
        assert!(Arc::ptr_eq(&made.base, &picture._picture));
        assert!(mesh._triangles.lock().unwrap().is_none(), "taken");
        let cube = [Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let camera = Camera3d {
            eye: [0.0, 0.0, 4.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let mut target = None;
        renderer
            .render_to(&mut target, [32, 32], &[(handle, &cube)], &camera)
            .unwrap();
        let pixels = context.read_pixels(target.unwrap().texture());
        let middle = &pixels[(16 * 32 + 16) * 4..][..3];
        assert!(middle[0] > middle[1] * 2, "{middle:?}");
    }

    /// White that no light touches: exactly white without a tone curve, and
    /// grey with the usual one, as it always was.
    #[test]
    fn colours_are_exact_without_a_tone_curve() {
        use crate::postprocess::ToneMapping;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let camera = Camera3d {
            // Near: what is far fades into the haze.
            eye: [0.0, 0.0, 0.3],
            target: [0.0; 3],
            ..Default::default()
        };
        let show = |renderer: &mut Renderer3d, color: [f32; 3]| {
            let wall = [Instance3d {
                model: Mat4::from_scale(Vec3::new(4.0, 4.0, 0.1)).to_cols_array_2d(),
                color: [color[0], color[1], color[2], crate::scene3d::UNLIT],
                values: [0.0; 4],
                glow: [0.0; 4],
            }];
            let mut target = None;
            renderer
                .render_to(&mut target, [32, 32], &[(0, &wall)], &camera)
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [16, 16])
        };
        for (tone_mapping, white, red) in [
            (ToneMapping::None, 255, [255, 0, 0]),
            (ToneMapping::Reinhard, 188, [188, 0, 0]),
            (ToneMapping::Aces, 231, [231, 0, 0]),
        ] {
            renderer
                .set_post_settings(PostSettings {
                    enabled: true,
                    bloom: false,
                    tone_mapping,
                    ..Default::default()
                })
                .unwrap();
            let near = |got: [u8; 4], want: [i32; 3]| {
                let mut pairs = got.iter().zip(want);
                assert!(
                    pairs.all(|(got, want)| (i32::from(*got) - want).abs() <= 3),
                    "{tone_mapping:?}: {got:?} {want:?}"
                );
            };
            near(show(&mut renderer, [1.0; 3]), [white; 3]);
            near(show(&mut renderer, [1.0, 0.0, 0.0]), red);
        }
    }

    /// Contrast goes gently to black and white: steps of grey and of colours
    /// stay in their order, none becomes nothing, dark ones keep their hue.
    #[test]
    fn contrast_loses_no_dark_colours() {
        use crate::postprocess::ToneMapping;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 0.3],
            target: [0.0; 3],
            ..Default::default()
        };
        let linear = |level: f32| {
            let part = level / 255.0;
            match part <= 0.04045 {
                true => part / 12.92,
                false => ((part + 0.055) / 1.055).powf(2.4),
            }
        };
        let mut show = |contrast: f32, color: [f32; 3]| {
            renderer
                .set_post_settings(PostSettings {
                    enabled: true,
                    bloom: false,
                    tone_mapping: ToneMapping::None,
                    contrast,
                    ..Default::default()
                })
                .unwrap();
            let [r, g, b] = color.map(linear);
            let wall = [Instance3d {
                model: Mat4::from_scale(Vec3::new(4.0, 4.0, 0.1)).to_cols_array_2d(),
                color: [r, g, b, crate::scene3d::UNLIT],
                values: [0.0; 4],
                glow: [0.0; 4],
            }];
            let mut target = None;
            renderer
                .render_to(&mut target, [8, 8], &[(0, &wall)], &camera)
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [4, 4])
        };
        let steps = || (5..=250).step_by(7).map(|level| level as f32);
        // Grey, and the warm and the cold of a wall's light on something dark.
        for contrast in [0.8, 1.06, 1.3] {
            for hue in [[1.0, 1.0, 1.0], [1.0, 0.82, 0.6], [0.55, 0.75, 1.0]] {
                let mut last = [0; 3];
                for level in steps() {
                    let color = hue.map(|part: f32| part * level);
                    let own = show(contrast, color);
                    for at in 0..3 {
                        // Exactly there may be steps of less than one.
                        assert!(
                            own[at] >= last[at],
                            "{contrast} {color:?}: {own:?} {last:?}"
                        );
                        assert!(own[at] > 0, "{contrast} {color:?}: {own:?}");
                    }
                    if hue[1] == 1.0 {
                        assert!(own[0].abs_diff(own[2]) <= 1, "{own:?}");
                        assert!(own[0] > last[0], "{contrast} {level}: {own:?}");
                    }
                    // The parts of the light are to each other as before.
                    if (30.0..100.0).contains(&level) {
                        let share =
                            |at: usize| linear(f32::from(own[at])) / linear(f32::from(own[1]));
                        let was = |at: usize| linear(color[at]) / linear(color[1]);
                        for at in [0, 2] {
                            assert!(
                                (share(at) / was(at) - 1.0).abs() < 0.12,
                                "{contrast} {color:?} {own:?}"
                            );
                        }
                    }
                    last = [own[0], own[1], own[2]];
                }
            }
        }
        // Around the middle it is contrast: darker below, brighter above.
        let [dark, bright] = [60.0, 200.0].map(|level| show(1.3, [level; 3])[0]);
        assert!(dark < 50 && bright > 210, "{dark} {bright}");
        // The side of a gun by a wall in the sun.
        let gun = show(1.06, [74.0, 61.0, 44.0]);
        assert!(gun[0].abs_diff(71) < 4 && gun[2] > 36, "{gun:?}");
        assert_eq!(show(1.0, [74.0, 61.0, 44.0])[..3], [74, 61, 44]);
    }

    /// What a shader drops is not there, and one the card cannot compile
    /// leaves the material as it is without and is told by its file.
    #[test]
    fn dropped_points_are_open_and_a_broken_shader_is_named() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0, 0.0, 1.0]).unwrap();
        let mesh = renderer
            .upload_asset(&axiom_assets::builtin::Primitive::Cube.asset().unwrap())
            .unwrap();
        let cube = [Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let camera = Camera3d {
            eye: [0.0, 0.0, 4.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let draw = |renderer: &mut Renderer3d| {
            let mut target = None;
            renderer
                .render_to(&mut target, [32, 32], &[(mesh, &cube)], &camera)
                .unwrap();
            context.read_pixels(target.unwrap().texture())
        };
        let at = |pixels: &[u8], x: usize| pixels[(16 * 32 + x) * 4..][..3].to_vec();
        let plain = draw(&mut renderer);
        let shader = CustomShader::new(
            "fn side(x: f32) -> f32 { if x > 0.1 { if x > 0.0 { discard; } } return x; }
            fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
                if side(in.world.x) > 5.0 { discard; }
                return vec4<f32>(0.0, 1.0, 0.0, 1.0);
            }",
        )
        .unwrap();
        pollster::block_on(renderer.set_surface_shader(mesh, &shader)).unwrap();
        let cut = draw(&mut renderer);
        let background = at(&cut, 1);
        assert!(at(&cut, 13)[1] > 200, "{:?}", at(&cut, 13));
        assert_eq!(at(&cut, 18), background);
        assert_ne!(at(&plain, 18), background);
        // One the card does not take.
        let broken = CustomShader::new(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> { return vec4<f32>(1.0); }",
        );
        let broken = broken.unwrap().named("Shaders/Broken.wgsl");
        let module = Module::new(&renderer.gpu.device, "broken", BUILTIN);
        let entries = [["fs_nobody"; 2]; 2];
        let pipelines = MeshPipelines::new(
            module,
            &renderer.pipeline_layout,
            format,
            entries,
            &renderer.samples,
        );
        let worn = Worn {
            pipelines: Arc::new(pipelines),
            name: broken.name().map(str::to_owned),
            told: false,
        };
        renderer.shaders.insert(broken.source().into(), worn);
        renderer.compile_apart();
        pollster::block_on(renderer.set_surface_shader(mesh, &broken)).unwrap();
        while !renderer.shader_ready(mesh) {
            std::thread::yield_now();
        }
        assert_eq!(draw(&mut renderer), plain);
        let errors = renderer.take_shader_errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("the shader Shaders/Broken.wgsl does not compile"));
        assert!(renderer.take_shader_errors().is_empty());
    }

    /// A shader of the project sees the time and the numbers of the object
    /// and the material, and its alpha counts.
    #[test]
    fn custom_shaders_get_time_numbers_and_give_alpha() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        let mesh = renderer
            .upload_asset(&axiom_assets::builtin::Primitive::Cube.asset().unwrap())
            .unwrap();
        let shader = CustomShader::new(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
                return vec4<f32>(game_time(), in.values.y, material.values.z, in.values.x)
                    + vec4<f32>(game_value(5) - 1000.0, game_vector(3).w, game_value(4), 0.0);
            }",
        )
        .unwrap();
        pollster::block_on(renderer.set_surface_shader(mesh, &shader)).unwrap();
        renderer.set_time(0.5);
        // Not cut off at 1, and what is no number is nothing.
        let mut values = [0.0; 16];
        (values[4], values[5]) = (f32::NAN, 1000.0);
        renderer.set_game_values(values);
        let cube = [Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.5, 0.25, 0.0, 0.0],
            glow: [0.0; 4],
        }];
        let camera = Camera3d {
            eye: [0.0, 0.0, 4.0],
            target: [0.0; 3],
            ..Default::default()
        };
        for (blend, part) in [(Blend::Opaque, 1.0), (Blend::Alpha, 0.5)] {
            let settings = MaterialSettings {
                blend,
                values: [0.0, 0.0, 1.0, 0.0],
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            let mut target = None;
            renderer
                .render_to(&mut target, [32, 32], &[(mesh, &cube)], &camera)
                .unwrap();
            let got = read_pixel(&context, target.as_ref().unwrap(), [16, 16]);
            for (got, want) in got.iter().zip([0.5, 0.25, 1.0]) {
                let want = want * part * 255.0;
                assert!(
                    (f32::from(*got) - want).abs() < 2.0,
                    "{blend:?}: {got} {want}"
                );
            }
        }
    }

    #[test]
    fn offscreen_targets_render_independent_views_and_resize() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let cube = [Instance3d {
            model: glam::Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let looking = Camera3d {
            eye: [0.0, 0.0, 4.0],
            target: [0.0; 3],
            fov_degrees: 45.0,
            ..Default::default()
        };
        let away = Camera3d {
            target: [0.0, 0.0, 8.0],
            ..looking
        };
        let (mut scene, mut game) = (None, None);
        renderer
            .render_to(&mut scene, [64, 48], &[(0, &cube)], &looking)
            .unwrap();
        renderer
            .render_to(&mut game, [32, 32], &[(0, &cube)], &away)
            .unwrap();
        let scene = scene.unwrap();
        assert_eq!(scene.size(), [64, 48]);
        let hit = read_pixel(&context, &scene, [32, 24]);
        let miss = read_pixel(&context, game.as_ref().unwrap(), [16, 16]);
        assert_ne!(hit, miss, "the cube is only in front of one camera");
        // A new size recreates the target.
        renderer
            .render_to(&mut game, [40, 20], &[(0, &cube)], &looking)
            .unwrap();
        assert_eq!(game.unwrap().size(), [40, 20]);
    }

    #[test]
    fn a_sheet_with_both_sides_is_seen_and_lit_from_behind() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        // One triangle in XY, seen from +Z.
        let mut asset = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
        asset.mesh.indices.truncate(3);
        let sheet = renderer.upload_asset(&asset).unwrap();
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, both: bool, sun: f32, eye: f32, mirror: f32| {
            let sides = if both { Sides::Both } else { Sides::Front };
            let settings = MaterialSettings {
                sides,
                ..renderer.material(sheet).unwrap()
            };
            renderer.set_material(sheet, settings).unwrap();
            renderer
                .set_lighting(Lighting {
                    direction: [0.0, 0.0, sun],
                    color: [1.0; 3],
                    intensity: 3.0,
                })
                .unwrap();
            let instance = Instance3d {
                model: glam::Mat4::from_scale(Vec3::new(8.0 * mirror, 8.0, 8.0)).to_cols_array_2d(),
                color: [0.5, 0.5, 0.5, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let camera = Camera3d {
                eye: [0.0, 0.0, eye],
                target: [0.0; 3],
                fov_degrees: 45.0,
                ..Default::default()
            };
            // A point inside the triangle, beside the centre.
            renderer
                .render_to(&mut target, [64, 64], &[(sheet, &[instance])], &camera)
                .unwrap();
            let target = target.as_ref().unwrap();
            [[24, 32], [40, 32]]
                .map(|at| read_pixel(&context, target, at)[0])
                .into_iter()
                .max()
                .unwrap()
        };
        for mirror in [1.0, -1.0] {
            let front = draw(&mut renderer, false, 1.0, 6.0, mirror);
            assert!(front > 60, "{front}");
            assert!(draw(&mut renderer, false, 1.0, -6.0, mirror) < 10, "culled");
            // Both sides look the same with the sun before them, and dark
            // with the sun behind.
            for eye in [6.0f32, -6.0] {
                let toward = draw(&mut renderer, true, eye.signum(), eye, mirror);
                let away = draw(&mut renderer, true, -eye.signum(), eye, mirror);
                assert!(toward.abs_diff(front) <= 2, "{toward} {front}");
                assert!(away > 5 && away + 20 < toward, "{away} {toward}");
            }
        }
    }

    #[test]
    fn a_roof_far_from_the_centre_of_the_world_keeps_the_sun_out() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        renderer
            .set_lighting(Lighting {
                direction: [0.0, 1.0, 0.05],
                color: [1.0; 3],
                intensity: 3.0,
            })
            .unwrap();
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, at: Vec3, roof: f32, away: f32| {
            let boxed = |center: Vec3, size: Vec3| Instance3d {
                model: (glam::Mat4::from_translation(at + center) * glam::Mat4::from_scale(size))
                    .to_cols_array_2d(),
                color: [0.6, 0.6, 0.6, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let instances = [
                boxed(Vec3::Y * -0.5, Vec3::new(400.0, 1.0, 400.0)),
                boxed(Vec3::new(0.0, roof, roof * 0.05), Vec3::new(4.0, 0.2, 4.0)),
            ];
            // The camera looks under the roof from the side.
            let camera = Camera3d {
                eye: (at + Vec3::new(away, away * 0.2 + 0.2, 0.0)).to_array(),
                target: at.to_array(),
                fov_degrees: 20.0,
                ..Default::default()
            };
            renderer
                .render_to(&mut target, [64, 64], &[(0, &instances)], &camera)
                .unwrap();
            let target = target.as_ref().unwrap();
            [[32, 32], [32, 63]].map(|pixel| read_pixel(&context, target, pixel))
        };
        for at in [Vec3::ZERO, Vec3::X * 50.0, Vec3::new(-700.0, 30.0, 4000.0)] {
            // Near, in the middle and far slices; a roof high in the sky too.
            for (away, roof) in [(6.0, 3.0), (20.0, 7.0), (60.0, 20.0), (60.0, 200.0)] {
                renderer.set_shadows(ShadowSettings::default()).unwrap();
                let [plain, _] = draw(&mut renderer, at, roof, away);
                renderer
                    .set_shadows(ShadowSettings {
                        enabled: true,
                        ..ShadowSettings::default()
                    })
                    .unwrap();
                let [under, beside] = draw(&mut renderer, at, roof, away);
                assert!(
                    under[0] + 30 < plain[0],
                    "{at}, {away} away, roof {roof}: {under:?} {plain:?}"
                );
                // The open floor does not shade itself.
                assert!(
                    beside[0] + 3 >= plain[0],
                    "{at}, {away} away: {beside:?} {plain:?}"
                );
            }
            // Past the distance the sun shines through, as set.
            renderer
                .set_shadows(ShadowSettings {
                    enabled: true,
                    distance: 40.0,
                    ..Default::default()
                })
                .unwrap();
            let [far, _] = draw(&mut renderer, at, 20.0, 60.0);
            let [near, _] = draw(&mut renderer, at, 7.0, 20.0);
            assert!(far[0] > near[0] + 30, "{far:?} {near:?}");
            // Bigger and smaller maps shade the same places.
            for resolution in [1024, 4096] {
                renderer
                    .set_shadows(ShadowSettings {
                        enabled: true,
                        resolution,
                        ..Default::default()
                    })
                    .unwrap();
                let [under, beside] = draw(&mut renderer, at, 7.0, 20.0);
                assert!(
                    under[0] + 30 < beside[0],
                    "{resolution}: {under:?} {beside:?}"
                );
            }
        }
    }

    #[test]
    fn particles_are_transparent_soft_and_do_not_hide_each_other() {
        use crate::effects::*;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 6.0],
            target: [0.0; 3],
            fov_degrees: 45.0,
            ..Default::default()
        };
        let wall = [Instance3d {
            model: (glam::Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0))
                * glam::Mat4::from_scale(Vec3::new(20.0, 20.0, 0.1)))
            .to_cols_array_2d(),
            color: [0.5, 0.5, 0.5, 2.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let mut target = None;
        // Pixels of the middle and near a corner of the 2 m quads.
        let mut draw = |renderer: &mut Renderer3d, quads: &[ParticleQuad], texture| {
            let frame = renderer.effects_mut();
            frame.clear();
            frame.particles.extend_from_slice(quads);
            if !quads.is_empty() {
                frame.particle_runs.push((texture, quads.len() as u32));
            }
            renderer
                .render_to(&mut target, [64, 64], &[(0, &wall)], &camera)
                .unwrap();
            let target = target.as_ref().unwrap();
            [[32, 32], [44, 44]].map(|at| read_pixel(&context, target, at))
        };
        let quad = |z: f32, color: [f32; 4], cover, blend| {
            let axes = [Vec3::X, Vec3::Y];
            ParticleQuad::new(Vec3::new(0.0, 0.0, z), axes, color, cover, blend)
        };
        let red = |alpha: f32| [1.0, 0.0, 0.0, alpha];
        let square = ParticleCover::Square;
        let (alpha, additive) = (EffectBlend::Alpha, EffectBlend::Additive);
        let [plain, _] = draw(&mut renderer, &[], None);
        let [full, corner] = draw(&mut renderer, &[quad(0.0, red(1.0), square, alpha)], None);
        assert!(full[1] < 20 && corner[1] < 20, "opaque: {full:?}");
        let [half, _] = draw(&mut renderer, &[quad(0.0, red(0.5), square, alpha)], None);
        assert!(
            half[1] > full[1] + 20 && half[1] + 20 < plain[1],
            "half of the wall shows: {half:?} between {full:?} and {plain:?}"
        );
        let [gone, _] = draw(&mut renderer, &[quad(0.0, red(0.0), square, alpha)], None);
        assert_eq!(gone, plain);
        // Soft and round ones end before the corner of their square.
        for cover in [
            ParticleCover::Soft,
            ParticleCover::Glow,
            ParticleCover::Disc,
        ] {
            let [middle, corner] = draw(&mut renderer, &[quad(0.0, red(1.0), cover, alpha)], None);
            assert!(middle[1] + 20 < plain[1], "{cover:?}: {middle:?}");
            assert!(corner[1].abs_diff(plain[1]) <= 3, "{cover:?}: {corner:?}");
        }
        // Light is added.
        let [lit, _] = draw(
            &mut renderer,
            &[quad(0.0, red(0.5), square, additive)],
            None,
        );
        assert!(lit[0] > plain[0] && lit[1] >= plain[1], "{lit:?} {plain:?}");
        // The near one is drawn over the far one and lets it through; the
        // other way round it does not hide it either: no depth is written.
        let blue = quad(1.0, [0.0, 0.0, 1.0, 0.5], square, alpha);
        let far = quad(-1.0, red(1.0), square, alpha);
        let [both, _] = draw(&mut renderer, &[far, blue], None);
        assert!(both[0] > 60 && both[2] > 60, "{both:?}");
        let [turned, _] = draw(&mut renderer, &[blue, far], None);
        assert!(turned[0] > both[0], "{turned:?}");
        // Behind the wall nothing shows.
        let [behind, _] = draw(&mut renderer, &[quad(-4.0, red(1.0), square, alpha)], None);
        assert_eq!(behind, plain);
        // An image gives its colour and opacity.
        let image = axiom_assets::Texture {
            width: 1,
            height: 1,
            rgba: vec![0, 255, 0, 128],
        };
        let texture = renderer.upload_effect_texture(&image).unwrap();
        let white = quad(0.0, [1.0; 4], square, alpha);
        let [green, _] = draw(&mut renderer, &[white], Some(texture));
        assert!(
            green[1] > plain[1] && green[0] < plain[0] && green[0] > 20,
            "{green:?}"
        );
        // Wrong lists are refused before drawing.
        renderer.effects_mut().particle_runs.clear();
        assert!(renderer
            .render_to(&mut None, [8, 8], &[(0, &wall)], &camera)
            .is_err());
    }

    #[test]
    fn effects_draw_glows_projectors_flares_and_visual_effects() {
        use crate::effects::*;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let mut renderer = pollster::block_on(Renderer3d::offscreen(
            &context,
            wgpu::TextureFormat::Rgba8Unorm,
        ))
        .unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 6.0],
            target: [0.0; 3],
            fov_degrees: 45.0,
            ..Default::default()
        };
        // A grey wall (a flattened cube) behind everything.
        let wall = [Instance3d {
            model: (glam::Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0))
                * glam::Mat4::from_scale(Vec3::new(20.0, 20.0, 0.1)))
            .to_cols_array_2d(),
            color: [0.5, 0.5, 0.5, 2.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        }];
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d| {
            renderer
                .render_to(&mut target, [64, 64], &[(0, &wall)], &camera)
                .unwrap();
            let target = target.as_ref().unwrap();
            [
                read_pixel(&context, target, [32, 32]),
                read_pixel(&context, target, [4, 4]),
            ]
        };
        let [plain, corner] = draw(&mut renderer);
        assert!(plain[0] > 50, "the unlit wall is grey: {plain:?}");
        // An additive glow brightens the centre only.
        let axes = camera_axes(Vec3::from_array(camera.eye), Vec3::ZERO);
        renderer.effects_mut().billboard(
            EffectBlend::Additive,
            Vec3::ZERO,
            axes,
            [1.0, 1.0],
            [1.0, 0.2, 0.2, 1.0],
            shape::GLOW,
        );
        let [lit, still] = draw(&mut renderer);
        assert!(lit[0] > plain[0] + 40, "{lit:?} vs {plain:?}");
        assert_eq!(still, corner);
        assert!(renderer.stats().effect_draw_calls >= 1);
        // A glow behind the wall is hidden by the depth test.
        renderer.effects_mut().clear();
        renderer.effects_mut().billboard(
            EffectBlend::Additive,
            Vec3::new(0.0, 0.0, -4.0),
            axes,
            [3.0, 3.0],
            [1.0, 1.0, 1.0, 1.0],
            shape::SOLID,
        );
        assert_eq!(draw(&mut renderer)[0], plain);
        // A multiplying projector darkens the wall where it points.
        renderer.effects_mut().clear();
        let world = glam::Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0));
        renderer.effects_mut().projectors.push(ProjectorDraw {
            uv: ProjectorDraw::PLAIN_UV,
            view_projection: projector_matrix(world, Some(20.0), 1.0, 1.0, 0.1, 10.0)
                .to_cols_array_2d(),
            color: [0.0, 0.0, 0.0, 1.0],
            blend: ProjectorBlend::Multiply,
            shape: ProjectorShape::Disc,
            falloff: 0.0,
        });
        let [shadowed, outside] = draw(&mut renderer);
        assert!(shadowed[0] < plain[0] / 2, "{shadowed:?}");
        assert_eq!(outside, corner);
        // A lens flare in front of the wall shows; behind it, it does not.
        renderer.effects_mut().clear();
        let flare = FlareDraw {
            position: [0.0, 0.0, 1.0],
            directional: false,
            color: [1.0, 1.0, 1.0],
            brightness: 1.0,
        };
        renderer.effects_mut().flares.push(flare);
        assert!(draw(&mut renderer)[0][0] > plain[0] + 40);
        renderer.effects_mut().flares[0].position = [0.0, 0.0, -5.0];
        assert_eq!(draw(&mut renderer)[0], plain, "occluded by the wall");
        // A missing projector texture is an error, not a silent draw.
        renderer.effects_mut().clear();
        renderer.effects_mut().projectors.push(ProjectorDraw {
            uv: ProjectorDraw::PLAIN_UV,
            shape: ProjectorShape::Texture(99),
            view_projection: glam::Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            blend: ProjectorBlend::Alpha,
            falloff: 0.0,
        });
        assert!(renderer
            .render_to(&mut None, [8, 8], &[(0, &wall)], &camera)
            .is_err());
        let texture = renderer
            .upload_effect_texture(&axiom_assets::Texture::white())
            .unwrap();
        renderer.effects_mut().projectors[0].shape = ProjectorShape::Texture(texture);
        draw(&mut renderer);
        renderer.unload_effect_texture(texture).unwrap();
        // GPU particles: spawned by a step, drawn around the origin.
        renderer.effects_mut().clear();
        let effect = VisualEffectDraw {
            id: 7,
            capacity: 4096,
            emitter: glam::Mat4::IDENTITY.to_cols_array_2d(),
            shape: VfxShape::Sphere { radius: 0.3 },
            lifetime: [5.0, 5.0],
            speed: [0.0, 0.0],
            gravity: [0.0; 3],
            drag: 0.0,
            turbulence: 0.0,
            frequency: 1.0,
            swirl: 0.0,
            color: [[1.0, 1.0, 1.0, 1.0]; 2],
            size: [0.3, 0.3],
            world_space: true,
            blend: EffectBlend::Additive,
            spawn: 4096,
            restart: false,
        };
        renderer.step_visual_effects(0.016, &[effect]).unwrap();
        assert_eq!(renderer.visual_effect_usage(), (1, 4096));
        renderer.effects_mut().visual_effects.push(7);
        assert!(draw(&mut renderer)[0][0] > plain[0] + 40);
        // Restarting kills them; dropping the effect frees it.
        let restart = VisualEffectDraw {
            spawn: 0,
            restart: true,
            ..effect
        };
        renderer.step_visual_effects(0.016, &[restart]).unwrap();
        assert_eq!(draw(&mut renderer)[0], plain);
        renderer.step_visual_effects(0.016, &[]).unwrap();
        assert_eq!(renderer.visual_effect_usage(), (0, 0));
        assert!(renderer.step_visual_effects(f32::NAN, &[]).is_err());
        // Screen-space UI: a pure red quad over the corner, after tone
        // mapping (exactly red), clipped to its scissor.
        renderer.effects_mut().clear();
        let corner_quad = |x: f32, y: f32, size: f32| {
            let v = |px: f32, py: f32| crate::effects::ScreenVertex {
                position: [px, py],
                uv: [0.0, 0.0],
                color: [1.0, 0.0, 0.0, 1.0],
                mask: [0.5; 2],
            };
            vec![
                v(x, y),
                v(x + size, y),
                v(x + size, y + size),
                v(x, y),
                v(x + size, y + size),
                v(x, y + size),
            ]
        };
        renderer
            .effects_mut()
            .screen
            .push(crate::effects::ScreenBatch {
                texture: None,
                mask: None,
                clip: None,
                vertices: corner_quad(0.0, 0.0, 10.0),
            });
        renderer
            .effects_mut()
            .screen
            .push(crate::effects::ScreenBatch {
                texture: None,
                mask: None,
                clip: Some([0, 0, 1, 1]),
                vertices: corner_quad(20.0, 20.0, 30.0),
            });
        let [middle, red] = draw(&mut renderer);
        assert_eq!(middle, plain);
        assert!(red[0] > 250 && red[1] < 5 && red[2] < 5, "{red:?}");
        // The sky fills the empty background; without it the camera's
        // background colour does.
        renderer.effects_mut().screen.clear();
        renderer.effects_mut().sky = Some(crate::effects::SkyDraw {
            top: [0.0, 0.0, 1.0],
            horizon: [0.0, 0.0, 1.0],
            bottom: [0.0, 0.0, 1.0],
            tint: [1.0; 3],
            exposure: 2.0,
            rotation: 0.0,
            texture: None,
        });
        let mut empty = None;
        renderer
            .render_to(&mut empty, [16, 16], &[], &camera)
            .unwrap();
        let sky = read_pixel(&context, empty.as_ref().unwrap(), [8, 8]);
        assert!(sky[2] > 100 && sky[0] < 30, "{sky:?}");
        renderer.effects_mut().sky = None;
        renderer.set_background([1.0, 0.0, 0.0]).unwrap();
        assert!(renderer.set_background([f32::NAN, 0.0, 0.0]).is_err());
        renderer
            .render_to(&mut empty, [16, 16], &[], &camera)
            .unwrap();
        let background = read_pixel(&context, empty.as_ref().unwrap(), [8, 8]);
        assert!(background[0] > 100 && background[2] < 30, "{background:?}");
        renderer.set_background(DEFAULT_BACKGROUND).unwrap();
        renderer
            .effects_mut()
            .screen
            .push(crate::effects::ScreenBatch {
                texture: None,
                mask: None,
                clip: None,
                vertices: corner_quad(0.0, 0.0, 10.0),
            });
        renderer.effects_mut().screen[0].vertices[0].position[0] = f32::NAN;
        assert!(renderer.render_to(&mut None, [8, 8], &[], &camera).is_err());
        renderer.effects_mut().clear();
    }

    #[test]
    fn dynamic_mesh_validation_and_bounds() {
        let mut vertices = [
            axiom_assets::Vertex {
                position: [-2.0, 0.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0; 2],
            },
            axiom_assets::Vertex {
                position: [4.0, 2.0, 0.0],
                normal: [0.0, 1.0, 0.0],
                uv: [1.0; 2],
            },
        ];
        let bounds = vertex_update_bounds(&vertices).unwrap();
        assert_eq!(bounds.center, Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(bounds.half_extent, Vec3::new(3.0, 1.0, 0.0));
        vertices[0].normal = [0.0; 3];
        assert!(vertex_update_bounds(&vertices).is_err());
        assert!(vertex_update_bounds(&[]).is_err());
    }

    #[test]
    fn mesh_handles_are_never_reused() {
        let mut meshes = MeshPool::new(0);
        let mut handles = Vec::new();
        for i in 0..500 {
            handles.push(meshes.insert_with(|| Ok(i + 1)).unwrap());
        }
        let stale = handles[0];
        meshes.remove(stale).unwrap();
        assert!(meshes.get(stale).is_none());
        assert!(meshes.remove(stale).is_err());
        assert!(meshes.remove(0).is_err());
        assert!(meshes
            .insert_with(|| Err(Error("failed upload".into())))
            .is_err());
        let fresh = meshes.insert_with(|| Ok(99)).unwrap();
        assert!(fresh > *handles.last().unwrap());
        assert_eq!(meshes.get(fresh), Some(&99));
        assert_eq!(meshes.get(0), Some(&0));
        *meshes.get_mut(fresh).unwrap() = 100;
        assert_eq!(meshes.get(fresh), Some(&100));
        assert!(meshes.get(stale).is_none());
    }

    #[test]
    fn edited_material_uniform_preserves_channels() {
        let settings = MaterialSettings {
            pbr: Some(axiom_assets::PbrMaterial {
                metallic: 0.7,
                roughness: 0.2,
                emissive: [2.0, 0.5, 0.0],
            }),
            normal_strength: 1.5,
            normal_flip_y: true,
            ..Default::default()
        };
        let uniform = MaterialUniform::from(settings);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 112);
        assert_eq!(uniform.parameters, [1.0, 0.7, 0.2, 1.5]);
        assert_eq!(uniform.emissive, [2.0, 0.5, 0.0, -1.0]);
        assert_eq!(
            MaterialUniform::from(MaterialSettings::default()).parameters[0],
            0.0
        );
    }

    /// A grey card is as grey far away as it is near, unless there is fog.
    #[test]
    fn only_fog_changes_colours_with_the_distance() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, far: f32| {
            let size = Vec3::new(far, far, 0.01);
            let card = Instance3d {
                model: Mat4::from_scale_rotation_translation(
                    size,
                    glam::Quat::IDENTITY,
                    Vec3::new(0.0, 0.0, -far),
                )
                .to_cols_array_2d(),
                color: [0.25, 0.25, 0.25, crate::scene3d::UNLIT],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            renderer
                .render_to(&mut target, [32, 32], &[(0, &[card])], &camera)
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [16, 16])
        };
        let near = draw(&mut renderer, 2.0);
        for far in [50.0, 100.0, 1000.0] {
            assert_eq!(draw(&mut renderer, far), near, "{far}");
        }
        for (_, kind) in axiom_core::fog::FogKind::NAMES {
            let fog = Fog {
                enabled: true,
                kind,
                color: [1.0, 0.0, 0.0],
                density: 0.02,
                start: 10.0,
                end: 90.0,
            };
            renderer.set_fog(fog).unwrap();
            for far in [5.0, 40.0, 200.0] {
                let share = fog.share(far);
                let got = draw(&mut renderer, far);
                let want = [0.25 + 0.75 * share, 0.25 * (1.0 - share)];
                for (got, want) in got.iter().zip(want) {
                    let got = f32::from(*got) / 255.0;
                    assert!((got - want).abs() < 0.02, "{kind:?} {far}: {got} {want}");
                }
            }
        }
    }

    /// Edges are made of colours between with several samples, before the sky
    /// and the background, with and without post-processing; what looks at
    /// the depth works as with one.
    #[test]
    fn several_samples_make_edges_smooth() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        assert_eq!((renderer.samples(), renderer.set_samples(0)), (1, 1));
        assert_eq!(renderer.set_samples(4), 4, "every card has these");
        assert!((4..=8).contains(&renderer.set_samples(100)));
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let turn = glam::Quat::from_rotation_z(0.3);
        let size = Vec3::new(2.0, 2.0, 0.01);
        let place = Vec3::new(0.0, 0.0, -4.0);
        let card = Instance3d {
            model: Mat4::from_scale_rotation_translation(size, turn, place).to_cols_array_2d(),
            color: [1.0, 1.0, 1.0, crate::scene3d::UNLIT],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d| {
            renderer
                .render_to(&mut target, [64, 64], &[(0, &[card])], &camera)
                .unwrap();
            read_pixels(&context, target.as_ref().unwrap())
        };
        renderer.set_background([0.0; 3]).unwrap();
        for post in [false, true] {
            renderer
                .set_post_settings(PostSettings {
                    enabled: post,
                    bloom: false,
                    ..Default::default()
                })
                .unwrap();
            for sky in [false, true] {
                renderer.effects_mut().sky = sky.then_some(crate::effects::SkyDraw {
                    top: [0.0; 3],
                    horizon: [0.0; 3],
                    bottom: [0.0; 3],
                    tint: [1.0; 3],
                    exposure: 1.0,
                    rotation: 0.0,
                    texture: None,
                });
                let mut between = |samples: u32| {
                    assert_eq!(renderer.set_samples(samples), samples);
                    let all = draw(&mut renderer);
                    let most = all.iter().map(|pixel| pixel[0]).max().unwrap();
                    let edge = |pixel: &&[u8; 4]| pixel[0] > 30 && pixel[0] < most - 30;
                    assert!(most > 100, "post {post} sky {sky}: {most}");
                    all.iter().filter(edge).count()
                };
                assert_eq!(between(1), 0, "post {post} sky {sky}");
                assert!(between(4) > 40, "post {post} sky {sky}");
            }
        }
    }

    /// Every sun gives its light, on materials of both kinds.
    #[test]
    fn several_suns_shine_together() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 5.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let cube = Instance3d {
            model: Mat4::from_scale(Vec3::splat(2.0)).to_cols_array_2d(),
            color: [0.5, 0.5, 0.5, 1.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let sun = |color: [f32; 3], intensity: f32| Lighting {
            direction: [0.0, 0.3, 1.0],
            color,
            intensity,
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, suns: [Lighting; 2]| {
            renderer.set_lighting(suns[0]).unwrap();
            renderer.set_suns(&suns[1..]).unwrap();
            renderer
                .render_to(&mut target, [16, 16], &[(0, &[cube])], &camera)
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [8, 8])
        };
        let (red, green) = (sun([1.0, 0.0, 0.0], 1.0), sun([0.0, 1.0, 0.0], 1.0));
        let dark = sun([1.0; 3], 0.0);
        for pbr in [false, true] {
            renderer
                .set_material(
                    0,
                    MaterialSettings {
                        pbr: pbr.then_some(axiom_assets::PbrMaterial {
                            metallic: 0.0,
                            roughness: 0.6,
                            emissive: [0.0; 3],
                        }),
                        ..Default::default()
                    },
                )
                .unwrap();
            let none = draw(&mut renderer, [dark, dark]);
            let one = draw(&mut renderer, [red, dark]);
            let both = draw(&mut renderer, [red, green]);
            assert!(one[0] > none[0] + 20, "{none:?} {one:?}");
            assert!(
                both[0] >= one[0] && both[1] > one[1] + 15,
                "{one:?} {both:?}"
            );
            if !pbr {
                // The highlight of the first one has no colour there.
                continue;
            }
            assert!(one[1] == none[1] && both[0] == one[0], "{one:?} {both:?}");
            // It is the same light whichever is the first.
            let turned = draw(&mut renderer, [green, red]);
            assert!(
                (0..3).all(|at| turned[at].abs_diff(both[at]) < 3),
                "{both:?} {turned:?}"
            );
        }
        let error = renderer.set_suns(&[red; 4]).unwrap_err().0;
        assert!(error.contains("at most 4 directional lights"), "{error}");
    }

    /// A wall stands in the light of a lamp and of a spot light; what is
    /// behind it is dark when they have shadows, what is beside it is not.
    #[test]
    fn lamps_throw_shadows() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer
            .set_lighting(Lighting {
                intensity: 0.0,
                ..Lighting::default()
            })
            .unwrap();
        // From above; the lamp is to the left of the wall.
        let camera = Camera3d {
            eye: [0.0, 12.0, 0.0],
            target: [0.0; 3],
            up: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let boxed = |place: [f32; 3], size: [f32; 3]| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                size.into(),
                glam::Quat::IDENTITY,
                place.into(),
            )
            .to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let floor = boxed([0.0, -0.5, 0.0], [14.0, 1.0, 14.0]);
        let wall = boxed([0.0, 1.0, 0.0], [0.4, 2.0, 2.0]);
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, wall: &[Instance3d]| {
            let floor = [floor];
            let batches: [(u32, &[Instance3d]); 2] = [(0, &floor), (0, wall)];
            renderer
                .render_to(&mut target, [64, 64], &batches, &camera)
                .unwrap();
            let all = read_pixels(&context, target.as_ref().unwrap());
            // Behind the wall, before it, and behind but beside it.
            [[42, 32], [22, 32], [42, 12]].map(|[x, y]: [usize; 2]| all[y * 64 + x][0])
        };
        for cone in [
            None,
            Some(crate::lighting::SpotCone {
                direction: [1.0, -0.3, 0.0],
                inner_degrees: 50.0,
                outer_degrees: 60.0,
            }),
        ] {
            let lamp = |shadows: bool| LocalLight {
                position: [-3.0, 1.5, 0.0],
                color: [1.0; 3],
                intensity: 60.0,
                range: 20.0,
                cone,
                shadows,
            };
            renderer.set_local_lights(&[lamp(false)]).unwrap();
            let open = draw(&mut renderer, &[wall]);
            renderer.set_local_lights(&[lamp(true)]).unwrap();
            let shut = draw(&mut renderer, &[wall]);
            assert!(open[0] > shut[0] + 40, "{cone:?}: {open:?} {shut:?}");
            for at in [1, 2] {
                // Its own surface throws no shadow on itself.
                assert!(
                    open[at].abs_diff(shut[at]) < 4,
                    "{cone:?}: {open:?} {shut:?}"
                );
            }
            assert_eq!(draw(&mut renderer, &[])[0], open[0], "nothing in the way");
            let mut glassy = wall;
            glassy.color[3] = crate::scene3d::NO_SHADOW_CAST;
            let through = draw(&mut renderer, &[glassy]);
            assert!(through[0].abs_diff(open[0]) < 4, "it throws none");
        }
        // With many of them the farthest shine through things.
        let many = [LocalLight {
            position: [0.0, 3.0, 0.0],
            color: [1.0; 3],
            intensity: 1.0,
            range: 5.0,
            cone: None,
            shadows: true,
        }; 9];
        renderer.set_local_lights(&many).unwrap();
        draw(&mut renderer, &[]);
        assert_eq!(renderer.lamps_without_shadows(), 4);
    }

    /// Particles, sprites and lines behind a pane of glass are seen through
    /// it, those before it are not.
    #[test]
    fn effects_are_seen_through_the_glass_before_them() {
        use crate::effects::{EffectBlend, EffectVertex, ParticleCover, ParticleQuad, SpriteBatch};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        // Half of a red.
        let pane = Instance3d {
            model: Mat4::from_scale_rotation_translation(
                Vec3::new(20.0, 20.0, 0.01),
                glam::Quat::IDENTITY,
                Vec3::new(0.0, 0.0, -4.0),
            )
            .to_cols_array_2d(),
            color: [
                1.0,
                0.0,
                0.0,
                crate::scene3d::faded(crate::scene3d::UNLIT, 0.5),
            ],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        let mut draw = |kind: usize, far: f32, samples: u32| {
            renderer.set_samples(samples);
            let frame = renderer.effects_mut();
            frame.clear();
            let at = Vec3::new(0.0, 0.0, -far);
            let half = [Vec3::X * far, Vec3::Y * far];
            let white = [1.0; 4];
            match kind {
                0 => {
                    let cover = ParticleCover::Square;
                    let quad = ParticleQuad::new(at, half, white, cover, EffectBlend::Alpha);
                    frame.particles.push(quad);
                    frame.particle_runs.push((None, 1));
                }
                1 => {
                    let corner = |x: f32, y: f32| EffectVertex {
                        position: (at + half[0] * x + half[1] * y).to_array(),
                        shape: crate::effects::sprite::NO_MASK,
                        color: white,
                        uv: [0.5; 2],
                    };
                    frame.sprites.push(SpriteBatch {
                        vertices: vec![corner(-2.0, -1.0), corner(2.0, -1.0), corner(0.0, 2.0)],
                        ..Default::default()
                    });
                }
                _ => {
                    let points = [at - half[0], at + half[0]].map(|at| (at, far, white));
                    let shape = crate::effects::shape::SOLID;
                    frame.ribbon(EffectBlend::Alpha, Vec3::ZERO, points.into_iter(), shape);
                }
            }
            renderer
                .render_to(&mut target, [16, 16], &[(0, &[pane])], &camera)
                .unwrap();
            read_pixel(&context, target.as_ref().unwrap(), [8, 8])
        };
        for samples in [1, 4] {
            for kind in 0..3 {
                let (behind, before) = (draw(kind, 8.0, samples), draw(kind, 2.0, samples));
                assert!(
                    behind[0] > 240 && behind[1].abs_diff(128) < 6,
                    "{kind}: {behind:?}"
                );
                assert!(before[1] > 240, "{kind}: {before:?}");
            }
        }
    }

    /// Pictures of a material repeat and move, and each further one does its
    /// part; one picture for metal and roughness has them as glTF does.
    #[test]
    fn materials_repeat_their_pictures_and_have_further_ones() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer
            .set_lighting(Lighting {
                intensity: 0.0,
                ..Lighting::default()
            })
            .unwrap();
        let picture = |pixels: &[[u8; 3]]| -> Arc<Picture> {
            let texture = Texture {
                width: pixels.len() as u32,
                height: 1,
                rgba: (pixels.iter())
                    .flat_map(|[r, g, b]| [*r, *g, *b, 255])
                    .collect(),
            };
            Arc::new(texture.into())
        };
        let camera = Camera3d {
            eye: [0.0, 0.0, 3.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let card = |flag: f32| Instance3d {
            model: Mat4::from_scale(Vec3::new(3.0, 3.0, 0.1)).to_cols_array_2d(),
            color: [1.0, 1.0, 1.0, flag],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, handle: u32, flag: f32| {
            renderer
                .render_to(&mut target, [64, 64], &[(handle, &[card(flag)])], &camera)
                .unwrap();
            let all = read_pixels(&context, target.as_ref().unwrap());
            all[32 * 64..33 * 64].to_vec()
        };
        // One black and one white half, once, five times and shifted by one.
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        asset.texture = picture(&[[0; 3], [255; 3]]);
        let handle = renderer.upload_asset(&asset).unwrap();
        let mut changes = |tiling: [f32; 2], offset: [f32; 2]| {
            let settings = MaterialSettings {
                tiling,
                offset,
                ..Default::default()
            };
            renderer.set_material(handle, settings).unwrap();
            let row = draw(&mut renderer, handle, crate::scene3d::UNLIT);
            let light: Vec<bool> = row.iter().map(|pixel| pixel[0] > 128).collect();
            let count = light.windows(2).filter(|pair| pair[0] != pair[1]).count();
            (count, light[2])
        };
        let (count, first) = changes([1.0; 2], [0.0; 2]);
        assert_eq!(count, 1);
        assert_eq!(changes([1.0; 2], [0.5, 0.0]), (1, !first));
        assert!(changes([5.0, 1.0], [0.0; 2]).0 >= 7);

        // Its own light by a picture, red to the one side only.
        let pbr = |emissive: f32| {
            Some(axiom_assets::PbrMaterial {
                metallic: 1.0,
                roughness: 1.0,
                emissive: [emissive; 3],
            })
        };
        asset.texture = Picture::white();
        asset.material.pbr = pbr(1.0);
        asset.maps.emissive = Some(picture(&[[255, 0, 0], [0, 0, 0]]));
        let glowing = renderer.upload_asset(&asset).unwrap();
        let row = draw(&mut renderer, glowing, 1.0);
        let (a, b) = (row[4], row[59]);
        assert!(
            a[0].abs_diff(b[0]) > 40 && a[1].abs_diff(b[1]) < 4,
            "{a:?} {b:?}"
        );
        // The light from around is kept out of the corners.
        asset.maps = axiom_assets::Maps::default();
        asset.material.pbr = pbr(0.0);
        let open = renderer.upload_asset(&asset).unwrap();
        asset.maps.occlusion = Some(picture(&[[0; 3]]));
        let shut = renderer.upload_asset(&asset).unwrap();
        let (open, shut) = (
            draw(&mut renderer, open, 1.0)[32],
            draw(&mut renderer, shut, 1.0)[32],
        );
        assert!(open[0] > 5 && shut[0] == 0, "{open:?} {shut:?}");
        // Blue says it is no metal, whatever the red says: it is lighter.
        asset.maps = axiom_assets::Maps::default();
        let both = picture(&[[255, 255, 0]]);
        (asset.maps.metallic, asset.maps.roughness) = (Some(both.clone()), Some(both.clone()));
        let packed = renderer.upload_asset(&asset).unwrap();
        asset.maps.roughness = Some(picture(&[[255, 255, 0]]));
        let apart = renderer.upload_asset(&asset).unwrap();
        let (packed, apart) = (
            draw(&mut renderer, packed, 1.0)[32],
            draw(&mut renderer, apart, 1.0)[32],
        );
        assert!(packed[0] > apart[0] + 10, "{packed:?} {apart:?}");
    }

    /// Two planes two centimetres apart are told apart half a mile away; what
    /// is nearer or farther than the camera sees is not there, and an
    /// orthographic one sees everything in its size.
    #[test]
    fn cameras_see_far_things_apart_and_in_their_size() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        let looking = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let card = |far: f32, size: f32, color: [f32; 3]| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                Vec3::new(size, size, 0.001),
                glam::Quat::from_rotation_y(0.4),
                Vec3::new(0.0, 0.0, -far),
            )
            .to_cols_array_2d(),
            color: [color[0], color[1], color[2], crate::scene3d::UNLIT],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, camera: &Camera3d, cards: &[Instance3d]| {
            renderer
                .render_to(&mut target, [64, 64], &[(0, cards)], camera)
                .unwrap();
            read_pixels(&context, target.as_ref().unwrap())
        };
        let (red, green) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let shown = |all: &[[u8; 4]]| all.iter().filter(|p| p[0] > 9 || p[1] > 9).count();
        // The green one is behind the red one, drawn after it.
        let pair = [card(800.0, 600.0, red), card(800.022, 600.0, green)];
        let all = draw(&mut renderer, &looking, &pair);
        assert!(shown(&all) > 1000);
        assert_eq!(all.iter().filter(|p| p[1] > 9).count(), 0, "no stripes");

        let near_sighted = Camera3d {
            near: 3.0,
            far: 50.0,
            ..looking
        };
        for (far, seen) in [(1.5, false), (20.0, true), (80.0, false)] {
            let one = [card(far, far, red)];
            assert!(shown(&draw(&mut renderer, &looking, &one)) > 0, "{far}");
            let all = draw(&mut renderer, &near_sighted, &one);
            assert_eq!(shown(&all) > 0, seen, "{far}");
        }

        let flat = Camera3d {
            orthographic: Some(5.0),
            ..looking
        };
        let mut count = |renderer: &mut Renderer3d, camera: &Camera3d, far: f32, size: f32| {
            shown(&draw(renderer, camera, &[card(far, size, red)]))
        };
        let (near, far) = (
            count(&mut renderer, &flat, 10.0, 4.0),
            count(&mut renderer, &flat, 500.0, 4.0),
        );
        assert!(near > 300 && near == far, "{near} {far}");
        assert!(count(&mut renderer, &looking, 10.0, 4.0) > 0);
        assert!(count(&mut renderer, &looking, 500.0, 4.0) < 10);
        // Lamps, the sun's shadows and the sky go with it.
        renderer
            .set_local_lights(&[LocalLight {
                shadows: false,
                position: [0.0, 0.0, -96.0],
                color: [1.0; 3],
                intensity: 40.0,
                range: 12.0,
                cone: None,
            }])
            .unwrap();
        renderer
            .set_lighting(Lighting {
                intensity: 0.0,
                ..Lighting::default()
            })
            .unwrap();
        let mut lit = card(100.0, 9.0, [1.0; 3]);
        lit.color[3] = 1.0;
        let all = draw(&mut renderer, &flat, &[lit]);
        assert!(all[32 * 64 + 32][0] > 150, "{:?}", all[32 * 64 + 32]);

        for (near, far, half) in [(0.0, 9.0, None), (5.0, 4.0, None), (0.1, 9.0, Some(0.0))] {
            assert!(Camera3d::check_lens(near, far, half).is_err());
        }
    }

    /// A flat black surface in white surroundings sends back only what the
    /// integral of its reflection says: at flat angles too, and with a map
    /// made matte as with the number alone.
    #[test]
    fn surfaces_reflect_as_much_as_they_should() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let dark = Lighting {
            intensity: 0.0,
            ..Lighting::default()
        };
        renderer.set_lighting(dark).unwrap();
        let settings = EnvironmentSettings {
            enabled: true,
            ..Default::default()
        };
        renderer.set_environment(settings).unwrap();
        renderer.set_surroundings(Surroundings::Color([1.0; 3]));
        let quad = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
        let mesh = renderer.upload_asset(&quad).unwrap();
        let mut target = None;
        let mut share = |roughness: f32, matte: f32, metallic: f32, nv: f32| {
            let tint = if metallic > 0.5 { 1.0 } else { 0.0 };
            let settings = MaterialSettings {
                pbr: Some(axiom_assets::PbrMaterial {
                    metallic,
                    roughness,
                    emissive: [0.0; 3],
                }),
                sides: Sides::Both,
                matte,
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            let card = Instance3d {
                model: Mat4::from_scale(Vec3::splat(50.0)).to_cols_array_2d(),
                color: [tint, tint, tint, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let camera = Camera3d {
                eye: [(1.0 - nv * nv).sqrt() * 5.0, 0.0, nv * 5.0],
                target: [0.0; 3],
                fov_degrees: 1.0,
                ..Default::default()
            };
            renderer
                .render_to(&mut target, [9, 9], &[(mesh, &[card])], &camera)
                .unwrap();
            let seen = read_pixel(&context, target.as_ref().unwrap(), [4, 4])[0];
            let seen = f32::from(seen) / 255.0;
            // As it was before it was made to fit the screen.
            seen / (1.0 - seen)
        };
        // Worked out by themselves (crate::environment tests the same).
        for (roughness, nv, wanted) in [
            (0.3, 0.1, 0.25),
            (0.5, 0.1, 0.12),
            (0.5, 0.2, 0.096),
            (0.7, 0.1, 0.069),
            (0.3, 0.4, 0.095),
            (0.5, 1.0, 0.036),
            (1.0, 0.1, 0.035),
        ] {
            let seen = share(roughness, 0.0, 0.0, nv);
            assert!(
                (seen - wanted).abs() < 0.012,
                "{roughness} {nv}: {seen} {wanted}"
            );
        }
        // A mirror of any roughness gives back what it gets.
        for roughness in [0.2, 0.6, 1.0] {
            let seen = share(roughness, 0.0, 1.0, 0.5);
            assert!((seen - 1.0).abs() < 0.04, "{roughness}: {seen}");
        }
        // Half way from 0.3 to 1.
        let matte = share(0.3, 0.5, 0.0, 0.1);
        assert!((matte - share(0.65, 0.0, 0.0, 0.1)).abs() < 0.01, "{matte}");
        assert!(matte < share(0.3, 0.0, 0.0, 0.1) * 0.5);
    }

    /// A black shiny box with bevels over a floor under a light sky: its lower
    /// bevels show the floor and no bright line, and the upper ones the sky;
    /// also when it is held in hands, drawn over the world.
    #[test]
    fn lower_edges_show_the_floor_and_not_the_sky() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.8, 0.85, 0.9]).unwrap();
        renderer
            .set_lighting(Lighting {
                direction: [0.3, 1.0, 0.4],
                ..Lighting::default()
            })
            .unwrap();
        renderer.set_surroundings(Surroundings::Color([0.8, 0.85, 0.9]));
        let quad = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
        let mut material = |roughness: f32| {
            let mesh = renderer.upload_asset(&quad).unwrap();
            let settings = MaterialSettings {
                pbr: Some(axiom_assets::PbrMaterial {
                    metallic: 0.0,
                    roughness,
                    emissive: [0.0; 3],
                }),
                sides: Sides::Both,
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            mesh
        };
        let (black, floor) = (material(0.3), material(0.9));
        let turn = |angle: f32| Mat4::from_rotation_x(angle.to_radians());
        // Faces around the x axis: top, upper bevel, front, lower bevel, bottom.
        let body = |scale: f32, middle: Vec3, alpha: f32| {
            let faces = [
                (-90.0, 0.8),
                (-45.0, 0.2),
                (0.0, 0.8),
                (45.0, 0.2),
                (90.0, 0.8),
            ];
            faces.map(|(angle, wide)| {
                let out = if wide > 0.5 { 0.5 } else { 0.6 };
                let place = Mat4::from_translation(middle)
                    * Mat4::from_scale(Vec3::splat(scale))
                    * turn(angle)
                    * Mat4::from_translation(Vec3::new(0.0, 0.0, out))
                    * Mat4::from_scale(Vec3::new(3.0, wide, 1.0));
                Instance3d {
                    model: place.to_cols_array_2d(),
                    color: [0.02, 0.02, 0.02, alpha],
                    values: [0.0; 4],
                    glow: [0.0; 4],
                }
            })
        };
        let ground = Instance3d {
            model: (turn(-90.0) * Mat4::from_scale(Vec3::splat(60.0))).to_cols_array_2d(),
            color: [0.35, 0.35, 0.35, 1.0],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        // On the floor, over it, and small and near in hands.
        let near = crate::scene3d::IN_FRONT + 1.0;
        for (name, scale, middle, eye, alpha) in [
            ("lying", 1.0, [0.0, 0.55, 0.0], [0.0, 1.6, 4.5], 1.0),
            ("hanging", 1.0, [0.0, 1.4, 0.0], [0.0, 1.9, 4.5], 1.0),
            ("held", 0.1, [0.0, 1.45, 0.0], [0.0, 1.55, 0.55], near),
        ] {
            let held = alpha > 5.0;
            renderer.set_front_view(held.then_some(50.0));
            let camera = Camera3d {
                eye,
                target: middle,
                ..Default::default()
            };
            let shape = body(scale, Vec3::from(middle), alpha);
            let mut seen = |renderer: &mut Renderer3d, occlusion: f32| {
                renderer
                    .set_environment(EnvironmentSettings {
                        enabled: true,
                        occlusion,
                        ..Default::default()
                    })
                    .unwrap();
                let batches: [(u32, &[Instance3d]); 2] = [(black, &shape), (floor, &[ground])];
                // What is found in one picture is seen in the next.
                for _ in 0..12 {
                    renderer
                        .render_to(&mut target, [320, 240], &batches, &camera)
                        .unwrap();
                }
                let pixels = read_pixels(&context, target.as_ref().unwrap());
                if let Ok(folder) = std::env::var("AXIOM_PICTURES") {
                    let bytes: Vec<u8> = pixels.iter().flatten().copied().collect();
                    let path = format!("{folder}/{name}-{occlusion}.rgba");
                    std::fs::write(path, bytes).unwrap();
                }
                // Where the middle of a face is on the picture.
                let fov = if held { 50.0 } else { camera.fov_degrees };
                let camera = Camera3d {
                    fov_degrees: fov,
                    ..camera
                };
                let view = camera.view_projection(320.0 / 240.0).unwrap();
                shape.map(|face| {
                    let at = view
                        .project_point3(Mat4::from_cols_array_2d(&face.model).w_axis.truncate());
                    let row = ((1.0 - at.y) * 120.0) as usize;
                    i32::from(pixels[row.min(239) * 320 + 160][1])
                })
            };
            let open = seen(&mut renderer, 0.0);
            let [top, upper, front, lower, _] = seen(&mut renderer, 1.0);
            println!("{name}: {open:?} -> {top} {upper} {front} {lower}");
            // Without looking around the sky is in the lower edge.
            assert!(lower < open[3], "{name}: {lower} {open:?}");
            assert!(lower <= top, "{name}: {lower} {top}");
            // The shine from above stays.
            assert!((top - open[0]).abs() <= 2, "{name}: {top} {open:?}");
            assert!((upper - open[1]).abs() <= 2, "{name}: {upper} {open:?}");
        }
    }

    /// A black shiny thing in hands between sunlit walls, under a light sky,
    /// while the camera turns bit by bit: its top has no dark spots with an
    /// edge, and its brightness goes evenly from picture to picture.
    #[test]
    fn reflections_go_evenly_when_the_camera_turns() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let sky = [0.55, 0.7, 0.9];
        renderer.set_background(sky).unwrap();
        renderer.set_surroundings(Surroundings::Color(sky));
        renderer
            .set_lighting(Lighting {
                direction: [0.3, 0.6, 1.0],
                ..Lighting::default()
            })
            .unwrap();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mut material = |roughness: f32| {
            let mesh = renderer.upload_asset(&cube).unwrap();
            let settings = MaterialSettings {
                pbr: Some(axiom_assets::PbrMaterial {
                    metallic: 0.0,
                    roughness,
                    emissive: [0.0; 3],
                }),
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            mesh
        };
        let (black, sand) = (material(0.3), material(0.9));
        let thing = |place: Mat4, [r, g, b]: [f32; 3], alpha: f32| Instance3d {
            model: place.to_cols_array_2d(),
            color: [r, g, b, alpha],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let at = |x: f32, y: f32, z: f32, size: Vec3| {
            Mat4::from_translation(Vec3::new(x, y, z)) * Mat4::from_scale(size)
        };
        let yellow = [0.75, 0.62, 0.4];
        let world = [
            thing(at(0.0, -0.5, 0.0, Vec3::new(80.0, 1.0, 80.0)), yellow, 1.0),
            thing(at(-4.0, 1.5, -9.0, Vec3::new(5.0, 3.0, 0.5)), yellow, 1.0),
            thing(at(4.5, 2.0, -11.0, Vec3::new(4.0, 4.0, 0.5)), yellow, 1.0),
            thing(at(1.2, 0.6, -5.0, Vec3::new(1.2, 1.2, 1.2)), yellow, 1.0),
        ];
        renderer.set_front_view(Some(50.0));
        const SIDE: [u32; 2] = [320, 240];
        let mut target = None;
        // The top of the thing on each picture of a turn.
        let mut turn = |renderer: &mut Renderer3d, occlusion: f32| {
            let settings = EnvironmentSettings {
                enabled: true,
                occlusion,
                ..Default::default()
            };
            renderer.set_environment(settings).unwrap();
            let mut tops = Vec::new();
            for step in 0..40 {
                let angle = (step as f32 - 20.0) * 0.5_f32.to_radians();
                let round = Mat4::from_rotation_y(-angle);
                let eye = Vec3::new(0.0, 1.6, 0.0);
                let look = round.transform_vector3(Vec3::new(0.0, -0.05, -1.0));
                let camera = Camera3d {
                    eye: eye.into(),
                    target: (eye + look).into(),
                    ..Default::default()
                };
                let held = Mat4::from_translation(eye)
                    * round
                    * at(0.0, -0.13, -0.55, Vec3::new(0.24, 0.08, 0.5));
                let held = [thing(held, [0.02; 3], crate::scene3d::IN_FRONT + 1.0)];
                let batches: [(u32, &[Instance3d]); 2] = [(sand, &world), (black, &held)];
                renderer
                    .render_to(&mut target, SIDE, &batches, &camera)
                    .unwrap();
                let pixels = read_pixels(&context, target.as_ref().unwrap());
                if let Ok(folder) = std::env::var("AXIOM_PICTURES") {
                    let bytes: Vec<u8> = pixels.iter().flatten().copied().collect();
                    let path = format!("{folder}/turn-{occlusion}-{step:02}.rgba");
                    std::fs::write(path, bytes).unwrap();
                }
                let row = |y: usize| {
                    let row = &pixels[y * 320 + 110..y * 320 + 210];
                    row.iter().map(|own| i32::from(own[1])).collect::<Vec<_>>()
                };
                tops.push((150..178).map(row).collect::<Vec<_>>());
            }
            tops
        };
        let tops = turn(&mut renderer, 1.0);
        // The first picture has none before it.
        let tops = &tops[1..];
        let mut edge = 0;
        let mut jump = 0;
        for (at, top) in tops.iter().enumerate() {
            for (y, row) in top.iter().enumerate() {
                for x in 2..row.len() {
                    edge = edge.max((row[x] - row[x - 2]).abs());
                }
                if let Some(next) = tops.get(at + 1) {
                    for (own, next) in row.iter().zip(&next[y]) {
                        jump = jump.max((own - next).abs());
                    }
                }
            }
        }
        println!("across two pixels {edge}, between pictures {jump}");
        assert!(edge <= 9, "{edge}");
        assert!(jump <= 9, "{jump}");
    }

    /// A bright lamp over a glossy floor is one soft spot in it, not many
    /// lamps beside each other.
    #[test]
    fn a_lamp_is_one_soft_spot_in_a_rough_floor() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let night = [0.02, 0.02, 0.03];
        renderer.set_background(night).unwrap();
        renderer.set_surroundings(Surroundings::Color(night));
        renderer
            .set_lighting(Lighting {
                intensity: 0.0,
                ..Lighting::default()
            })
            .unwrap();
        renderer
            .set_environment(EnvironmentSettings {
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        renderer
            .set_post_settings(PostSettings {
                enabled: true,
                bloom: false,
                ..Default::default()
            })
            .unwrap();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mut material = |roughness: f32, glow: f32| {
            let mesh = renderer.upload_asset(&cube).unwrap();
            let settings = MaterialSettings {
                pbr: Some(axiom_assets::PbrMaterial {
                    metallic: 0.0,
                    roughness,
                    emissive: [glow; 3],
                }),
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            mesh
        };
        let (floor, lamp) = (material(0.35, 0.0), material(0.9, 12.0));
        let thing = |[x, y, z]: [f32; 3], size: Vec3| {
            let place = Mat4::from_translation(Vec3::new(x, y, z)) * Mat4::from_scale(size);
            [Instance3d {
                model: place.to_cols_array_2d(),
                color: [0.1, 0.1, 0.1, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            }]
        };
        let ground = thing([0.0, -0.5, 0.0], Vec3::new(60.0, 1.0, 60.0));
        let light = thing([0.0, 1.3, -1.0], Vec3::new(0.5, 0.5, 0.1));
        let batches: [(u32, &[Instance3d]); 2] = [(floor, &ground), (lamp, &light)];
        let mut target = None;
        for step in 0..20 {
            let camera = Camera3d {
                eye: [step.min(5) as f32 * 0.01, 1.4, 5.0],
                target: [0.0, 0.7, 0.0],
                ..Default::default()
            };
            renderer
                .render_to(&mut target, [320, 180], &batches, &camera)
                .unwrap();
        }
        let pixels = read_pixels(&context, target.as_ref().unwrap());
        // Across the spot, where it is brightest: up once and down once.
        let row = |y: usize| -> Vec<i32> {
            let row = &pixels[y * 320..(y + 1) * 320];
            row.iter().map(|own| i32::from(own[1])).collect()
        };
        let best = (100..170).max_by_key(|y| row(*y)[160]).unwrap();
        let row = row(best);
        let peak = *row.iter().max().unwrap();
        assert!(peak > row[5] + 40, "{peak} {}", row[5]);
        let mut turns = 0;
        let (mut from, mut up) = (row[0], true);
        for own in &row {
            // A wave smaller than this is not seen.
            if (own - from).abs() >= 4 {
                turns += i32::from((*own > from) != up);
                up = *own > from;
                from = *own;
            } else if (*own > from) == up {
                from = *own;
            }
        }
        assert!(turns <= 1, "{turns} {row:?}");
        let edge = row.windows(3).map(|own| (own[2] - own[0]).abs()).max();
        assert!(edge < Some(9), "{edge:?} {row:?}");
    }

    /// The player's choice goes before the scene's; without reflections only
    /// the sky is in the floor, and nothing is kept for them.
    #[test]
    fn reflections_are_switched_off_and_on() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.6, 0.7, 0.9]).unwrap();
        renderer.set_surroundings(Surroundings::Color([0.6, 0.7, 0.9]));
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mut material = |metallic: f32, roughness: f32| {
            let mesh = renderer.upload_asset(&cube).unwrap();
            let settings = MaterialSettings {
                pbr: Some(axiom_assets::PbrMaterial {
                    metallic,
                    roughness,
                    emissive: [0.0; 3],
                }),
                ..Default::default()
            };
            renderer.set_material(mesh, settings).unwrap();
            mesh
        };
        let (floor, red) = (material(1.0, 0.1), material(0.0, 0.9));
        let thing = |[x, y, z]: [f32; 3], size: Vec3, [r, g, b]: [f32; 3]| {
            let place = Mat4::from_translation(Vec3::new(x, y, z)) * Mat4::from_scale(size);
            [Instance3d {
                model: place.to_cols_array_2d(),
                color: [r, g, b, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            }]
        };
        let ground = thing([0.0, -0.5, 0.0], Vec3::new(40.0, 1.0, 40.0), [0.9; 3]);
        let block = thing([0.0, 0.6, 0.0], Vec3::splat(1.2), [0.9, 0.0, 0.0]);
        let batches: [(u32, &[Instance3d]); 2] = [(floor, &ground), (red, &block)];
        let camera = Camera3d {
            eye: [0.0, 1.5, 5.0],
            target: [0.0, 0.3, 0.0],
            ..Default::default()
        };
        let mut target = None;
        // How much more red than blue the floor before the block is.
        let mut look = |renderer: &mut Renderer3d| {
            for _ in 0..4 {
                renderer
                    .render_to(&mut target, [160, 120], &batches, &camera)
                    .unwrap();
            }
            let kept = target.as_ref().unwrap().history.is_some();
            let pixel = read_pixel(&context, target.as_ref().unwrap(), [80, 84]);
            (i32::from(pixel[0]) - i32::from(pixel[2]), kept)
        };
        let scene = |renderer: &mut Renderer3d, reflections| {
            let settings = EnvironmentSettings {
                enabled: true,
                reflections,
                ..Default::default()
            };
            renderer.set_environment(settings).unwrap();
        };
        for samples in [1, 4] {
            renderer.set_samples(samples);
            for level in [Reflections::Low, Reflections::Medium, Reflections::High] {
                scene(&mut renderer, level);
                let (red, kept) = look(&mut renderer);
                assert!(red > 60 && kept, "{samples} {level:?}: {red}");
            }
            renderer.set_reflections(Some(Reflections::Off));
            let (red, kept) = look(&mut renderer);
            assert!(red < 0 && !kept, "{red}");
            renderer.set_reflections(None);
            assert!(look(&mut renderer).0 > 60);
            scene(&mut renderer, Reflections::Off);
            assert!(look(&mut renderer).0 < 0);
            renderer.set_reflections(Some(Reflections::High));
            assert!(look(&mut renderer).0 > 60);
            renderer.set_reflections(None);
        }
    }

    /// A bevel narrower than a pixel has no row of bright dots on it.
    #[test]
    fn thin_edges_do_not_glitter() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        let sun = Lighting {
            direction: [0.0, 0.0, 1.0],
            intensity: 30.0,
            ..Lighting::default()
        };
        renderer.set_lighting(sun).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
        // Round from one side to the other.
        for vertex in &mut asset.mesh.vertices {
            vertex.normal = Vec3::new(vertex.position[0].signum(), 0.0, 1.0)
                .normalize()
                .into();
        }
        let mesh = renderer.upload_asset(&asset).unwrap();
        let settings = MaterialSettings {
            pbr: Some(axiom_assets::PbrMaterial {
                metallic: 0.0,
                roughness: 0.35,
                emissive: [0.0; 3],
            }),
            ..Default::default()
        };
        renderer.set_material(mesh, settings).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 10.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let mut target = None;
        let mut lit = |renderer: &mut Renderer3d, width: f32| {
            // A little off the rows of pixels.
            let place = Mat4::from_rotation_z(0.03) * Mat4::from_scale(Vec3::new(width, 8.0, 1.0));
            let strip = Instance3d {
                model: place.to_cols_array_2d(),
                color: [0.02, 0.02, 0.02, 1.0],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            renderer
                .render_to(&mut target, [128, 128], &[(mesh, &[strip])], &camera)
                .unwrap();
            let pixels = read_pixels(&context, target.as_ref().unwrap());
            let mut lit: Vec<u8> = (pixels.iter().map(|pixel| pixel[1]))
                .filter(|bright| *bright > 0)
                .collect();
            lit.sort_unstable();
            lit
        };
        // Wide, it shows the sun, as bright as before; thin, it is one calm
        // line and not dots of light in the dark.
        let wide = lit(&mut renderer, 6.0);
        let thin = lit(&mut renderer, 0.09);
        assert!(wide.last().is_some_and(|bright| *bright > 200));
        assert!(thin.len() > 60, "{thin:?}");
        assert!(thin[thin.len() - 1] < 130, "{thin:?}");
    }

    /// Metal shows the sky of its scene, and the next one when it changes.
    #[test]
    fn metal_reflects_the_sky_of_its_scene() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let dark = Lighting {
            intensity: 0.0,
            ..Lighting::default()
        };
        renderer.set_lighting(dark).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        asset.material.pbr = Some(axiom_assets::PbrMaterial {
            metallic: 1.0,
            roughness: 0.2,
            emissive: [0.0; 3],
        });
        let metal = renderer.upload_asset(&asset).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 3.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let card = Instance3d {
            model: Mat4::from_scale(Vec3::new(3.0, 3.0, 0.1)).to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d| {
            renderer
                .render_to(&mut target, [32, 32], &[(metal, &[card])], &camera)
                .unwrap();
            read_pixels(&context, target.as_ref().unwrap())[16 * 32 + 16]
        };
        let off = draw(&mut renderer);
        let settings = EnvironmentSettings {
            enabled: true,
            ..Default::default()
        };
        renderer.set_environment(settings).unwrap();
        renderer.set_surroundings(Surroundings::Color([0.8, 0.1, 0.1]));
        let red = draw(&mut renderer);
        assert!(red[0] > off[0].max(red[1]) + 60, "{off:?} {red:?}");
        renderer.set_surroundings(Surroundings::Color([0.1, 0.8, 0.1]));
        let start = std::time::Instant::now();
        let green = loop {
            let seen = draw(&mut renderer);
            if seen[1] > seen[0].saturating_add(60) || start.elapsed().as_secs() > 20 {
                break seen;
            }
        };
        assert!(green[1] > green[0] + 60, "{green:?}");
        // The studio is as it was: a lamp and a pale wall.
        let studio = EnvironmentSettings {
            source: EnvironmentSource::Studio,
            ..settings
        };
        renderer.set_environment(studio).unwrap();
        let seen = draw(&mut renderer);
        assert!(seen[1] < green[1] && seen[2] > green[2], "{seen:?}");
    }

    /// However many batches there are and whatever is seen of them, their
    /// instances go to the card at once, and all are drawn in their places.
    #[test]
    fn many_batches_are_one_write() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.set_background([0.0; 3]).unwrap();
        let asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let handles: Vec<u32> = (0..64)
            .map(|_| renderer.upload_asset(&asset).unwrap())
            .collect();
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            orthographic: Some(4.0),
            ..Default::default()
        };
        // A cube for each batch, on a grid of eight by eight.
        let cube = |at: usize, z: f32| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                Vec3::splat(0.8),
                glam::Quat::IDENTITY,
                Vec3::new((at % 8) as f32 - 3.5, (at / 8) as f32 - 3.5, z),
            )
            .to_cols_array_2d(),
            color: [1.0, 1.0, 1.0, crate::scene3d::UNLIT],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let cubes: Vec<[Instance3d; 1]> = (0..64).map(|at| [cube(at, -5.0)]).collect();
        let behind = [cube(0, 5.0)];
        let mut target = None;
        let mut draw = |renderer: &mut Renderer3d, batches: &[(u32, &[Instance3d])]| {
            renderer
                .render_to(&mut target, [64, 64], batches, &camera)
                .unwrap();
            let seen = read_pixels(&context, target.as_ref().unwrap());
            let lit = (0..64).filter(|at| seen[(at / 8 * 8 + 4) * 64 + at % 8 * 8 + 4][0] > 200);
            (lit.count(), renderer.stats().instance_writes)
        };
        let mut batches: Vec<(u32, &[Instance3d])> = (handles.iter().zip(&cubes))
            .map(|(handle, cube)| (*handle, cube.as_slice()))
            .collect();
        assert_eq!(draw(&mut renderer, &batches), (64, 1));
        batches.push((0, &behind));
        assert_eq!(
            draw(&mut renderer, &batches),
            (64, 1),
            "one is out of sight"
        );
        batches.push((0, &[]));
        assert_eq!(draw(&mut renderer, &batches[63..64]), (1, 1));
        assert_eq!(draw(&mut renderer, &batches[65..]), (0, 0));
    }

    /// Sixty panes over the whole picture:
    /// `cargo test --release -p axiom-render --all-features --lib glass_cost
    /// -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn glass_cost() {
        let context = pollster::block_on(GpuContext::headless()).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        asset.material.blend = Blend::Alpha;
        asset.material.tint = [0.5, 0.7, 0.9, 0.1];
        for metallic in [None, Some(0.0)] {
            asset.material.pbr = metallic.map(|metallic| axiom_assets::PbrMaterial {
                metallic,
                roughness: 0.4,
                emissive: [0.0; 3],
            });
            let glass = renderer.upload_asset(&asset).unwrap();
            let panes: Vec<Instance3d> = (0..60)
                .map(|at| Instance3d {
                    model: Mat4::from_scale_rotation_translation(
                        Vec3::new(400.0, 400.0, 0.01),
                        glam::Quat::IDENTITY,
                        Vec3::new(0.0, 0.0, -3.0 - at as f32),
                    )
                    .to_cols_array_2d(),
                    color: [0.5, 0.7, 0.9, 1.0],
                    values: [0.0; 4],
                    glow: [0.0; 4],
                })
                .collect();
            let camera = Camera3d {
                eye: [0.0; 3],
                target: [0.0, 0.0, -1.0],
                ..Default::default()
            };
            let mut target = None;
            let mut times: Vec<f64> = (0..12)
                .map(|_| {
                    let start = std::time::Instant::now();
                    renderer
                        .render_to(&mut target, [640, 360], &[(glass, &panes)], &camera)
                        .unwrap();
                    let _ = context.device().poll(wgpu::Maintain::Wait);
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            println!("{metallic:?}: {:.1} ms", times[times.len() / 2]);
        }
    }

    #[test]
    fn light_uniform_matches_wgsl_layout() {
        assert_eq!(std::mem::size_of::<LightUniform>(), 64);
        assert_eq!(std::mem::size_of::<CameraUniform>(), 1344);
        assert_eq!(std::mem::offset_of!(CameraUniform, environment), 928);
        assert_eq!(std::mem::offset_of!(CameraUniform, local_lights), 416);
    }

    #[test]
    fn cube_has_outward_winding() {
        let (vertices, indices) = cube();
        assert_eq!((vertices.len(), indices.len()), (24, 36));
        for triangle in indices.as_chunks::<3>().0 {
            let [a, b, c] = [triangle[0], triangle[1], triangle[2]]
                .map(|index| Vec3::from_array(vertices[index as usize].position));
            let normal = Vec3::from_array(vertices[triangle[0] as usize].normal);
            assert!((b - a).cross(c - a).dot(normal) > 0.0);
        }
    }

    fn plain_shader(color: &str) -> CustomShader {
        CustomShader::new(&format!(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {{ return vec4<f32>({color}, 1.0); }}"
        ))
        .unwrap()
    }

    /// A floor under rows of small lamps, looked at along it.
    fn lamps_over_a_floor(count: usize) -> (Vec<LocalLight>, Instance3d, Camera3d) {
        let lights = (0..count)
            .map(|at| LocalLight {
                shadows: false,
                position: [
                    (at % 20) as f32 * 2.0 - 19.0,
                    0.6,
                    -1.0 - (at / 20) as f32 * 2.0,
                ],
                color: [[1.0, 0.2, 0.1], [0.1, 1.0, 0.2], [0.2, 0.3, 1.0]][at % 3],
                intensity: 3.0,
                range: 1.5 + (at % 7) as f32 * 0.4,
                cone: (at % 5 == 0).then_some(crate::lighting::SpotCone {
                    direction: [0.1, -1.0, 0.0],
                    inner_degrees: 20.0,
                    outer_degrees: 50.0,
                }),
            })
            .collect();
        let floor = Mat4::from_translation(Vec3::new(0.0, -0.5, -40.0))
            * Mat4::from_scale(Vec3::new(60.0, 1.0, 90.0));
        let floor = Instance3d {
            model: floor.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let camera = Camera3d {
            eye: [0.0, 5.0, 6.0],
            target: [0.0, 1.0, -8.0],
            fov_degrees: 70.0,
            ..Default::default()
        };
        (lights, floor, camera)
    }

    /// Hundreds of lamps shine at once, and each pixel looks the same as if
    /// it had asked all of them.
    #[test]
    fn lamps_by_cells_shine_as_all_of_them_would() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer
            .set_lighting(Lighting {
                intensity: 0.0,
                ..Default::default()
            })
            .unwrap();
        for count in [0, 8, 9, 400] {
            let (lights, floor, camera) = lamps_over_a_floor(count);
            renderer.set_local_lights(&lights).unwrap();
            let mut picture = |grid| {
                renderer.lamps.grid = grid;
                let mut target = None;
                renderer
                    .render_to(&mut target, [160, 90], &[(0, &[floor])], &camera)
                    .unwrap();
                read_pixels(&context, target.as_ref().unwrap())
            };
            let (by_cells, all) = (picture([16, 9, 24]), picture([1, 1, 1]));
            assert!(by_cells == all, "{count} lamps");
            // The lamps far away are among them.
            let bright = by_cells
                .iter()
                .filter(|pixel| *pixel[..3].iter().max().unwrap() > 120)
                .count();
            assert_eq!(bright > 1500, count > 9, "{count}: {bright}");
        }
        let (lights, ..) = lamps_over_a_floor(crate::lighting::MAX_LOCAL_LIGHTS + 1);
        let error = renderer.set_local_lights(&lights).unwrap_err().0;
        assert!(error.contains("4096") && error.contains("4097"), "{error}");
        assert_eq!(renderer.local_lights().len(), 400);
    }

    /// `cargo test --release -p axiom-render --all-features --lib lamp_cost
    /// -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn lamp_cost() {
        let context = pollster::block_on(GpuContext::headless()).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        for count in [0, 8, 100, 400, 1000, 4096] {
            let (lights, floor, camera) = lamps_over_a_floor(count);
            renderer.set_local_lights(&lights).unwrap();
            for grid in [[16, 9, 24], [1, 1, 1]] {
                renderer.lamps.grid = grid;
                let view = camera.view_projection(16.0 / 9.0).unwrap();
                let start = std::time::Instant::now();
                for _ in 0..20 {
                    std::hint::black_box(renderer.lamps.cells(&lights, view, &camera));
                }
                let listed = start.elapsed().as_secs_f64() * 50.0;
                let mut target = None;
                let start = std::time::Instant::now();
                for _ in 0..5 {
                    renderer
                        .render_to(&mut target, [640, 360], &[(0, &[floor])], &camera)
                        .unwrap();
                    read_pixels(&context, target.as_ref().unwrap());
                }
                let drawn = start.elapsed().as_secs_f64() * 200.0;
                eprintln!(
                    "{count} lamps, cells {grid:?}: listed {listed:.3} ms, drawn {drawn:.1} ms"
                );
            }
        }
    }

    /// Pictures are as large as the graphics card takes them, and smaller on
    /// one that takes less.
    #[test]
    fn a_picture_too_large_for_the_card_is_drawn_smaller() {
        let Ok(mut context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let most = context.device().limits().max_texture_dimension_2d;
        assert_eq!(
            most,
            context.adapter.limits().max_texture_dimension_2d.max(8192)
        );
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let wide = Texture {
            width: 4096,
            height: 4,
            rgba: [0, 255, 0, 255].repeat(4096 * 4),
        };
        let camera = Camera3d {
            eye: [0.0, 0.0, 2.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let cube = Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        for side in [most, 1000] {
            context.set_side(side);
            asset.texture = wide.clone().into();
            let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
            let mesh = renderer.upload_asset(&asset).unwrap();
            renderer.upload_effect_texture(&wide).unwrap();
            let notes = renderer.take_shader_errors();
            assert_eq!(notes.len(), if side < 4096 { 2 } else { 0 }, "{notes:?}");
            assert!(notes.iter().all(|note| note.contains("1000 × 1")));
            // Frames of a film go the same way.
            assert!(renderer.update_base_texture(mesh, &wide).unwrap());
            let mut target = None;
            renderer
                .render_to(&mut target, [16, 16], &[(mesh, &[cube])], &camera)
                .unwrap();
            let [r, g, b, _] = read_pixel(&context, target.as_ref().unwrap(), [8, 8]);
            assert!(g > 60 && r < g && b < g, "{side}: {r} {g} {b}");
        }
    }

    /// A thing held in the hands is seen before the wall it is in, with an
    /// angle of its own; the wall hides it once it is of the world.
    #[test]
    fn what_is_in_front_is_drawn_over_the_world() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let cube = |at: Vec3, size: f32, color: [f32; 4]| Instance3d {
            model: (Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(size)))
                .to_cols_array_2d(),
            color,
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        // A wall half a metre away and something behind its face.
        let wall = cube(
            Vec3::new(0.0, 0.0, -5.5),
            10.0,
            [0.0, 0.0, 1.0, crate::scene3d::UNLIT],
        );
        let mut red = |flag: f32, front, blended: bool| {
            renderer.set_front_view(front);
            let flag = crate::scene3d::faded(flag, if blended { 0.9 } else { 1.0 });
            let held = cube(Vec3::new(0.0, 0.0, -2.0), 0.6, [1.0, 0.0, 0.0, flag]);
            let mut target = None;
            renderer
                .render_to(&mut target, [96, 96], &[(0, &[wall, held])], &camera)
                .unwrap();
            let pixels = read_pixels(&context, target.as_ref().unwrap());
            pixels.iter().filter(|pixel| pixel[0] > 100).count()
        };
        let (world, held) = (
            crate::scene3d::UNLIT,
            crate::scene3d::UNLIT + crate::scene3d::IN_FRONT,
        );
        assert_eq!(red(world, Some(50.0), false), 0);
        let (wide, narrow) = (red(held, Some(90.0), false), red(held, Some(40.0), false));
        assert!(wide > 100 && narrow > wide * 3, "{wide} {narrow}");
        // Seen through as well, and like all the rest without the layer.
        assert_eq!(red(held, Some(40.0), true), narrow);
        assert_eq!(red(held, None, false), 0);
    }

    /// A fine pattern far away is an even grey, not a shimmer, and at a flat
    /// angle it stays a pattern for longer with the better qualities.
    /// Black and white squares of one texel are an even grey far away: half
    /// of the light, not one of the two.
    #[test]
    fn a_chessboard_far_away_is_grey() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        for (width, height) in [(256, 256), (243, 81), (64, 2)] {
            let name = format!("axiom-chess-{width}-{}.ppm", std::process::id());
            let file = std::env::temp_dir().join(name);
            let mut picture = format!("P6 {width} {height} 255 ").into_bytes();
            for at in 0..width * height {
                let light = (at % width + at / width) % 2 == 0;
                picture.extend([if light { 255 } else { 0 }; 3]);
            }
            std::fs::write(&file, picture).unwrap();
            let mut asset = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
            asset.texture = Picture::read(&file).unwrap();
            for vertex in &mut asset.mesh.vertices {
                vertex.uv = vertex.uv.map(|uv| uv * 30.0);
            }
            let mesh = renderer.upload_asset(&asset).unwrap();
            std::fs::remove_file(&file).unwrap();
            let card = Instance3d {
                model: Mat4::from_scale(Vec3::splat(8.0)).to_cols_array_2d(),
                color: [1.0, 1.0, 1.0, crate::scene3d::UNLIT],
                values: [0.0; 4],
                glow: [0.0; 4],
            };
            let camera = Camera3d {
                eye: [0.0, 0.0, 4.0],
                target: [0.0; 3],
                ..Default::default()
            };
            let mut target = None;
            renderer
                .render_to(&mut target, [32, 32], &[(mesh, &[card])], &camera)
                .unwrap();
            for [r, g, b, _] in read_pixels(&context, target.as_ref().unwrap()) {
                for part in [r, g, b] {
                    assert!((118..=138).contains(&part), "{width}: {part}");
                }
            }
        }
    }

    /// The material "Unlit" and shaders of games that ask for it are in the
    /// fog like everything else.
    #[test]
    fn unlit_materials_are_in_the_fog() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let unlit = axiom_assets::surfaces::SurfaceMaterial {
            shader: axiom_assets::surfaces::SurfaceShader::Unlit,
            ..Default::default()
        };
        let unlit = crate::shader::surface_shader(std::path::Path::new("."), &unlit);
        let own = CustomShader::new(
            "fn custom_shade(in: VertexOut, hdr: bool) -> vec4<f32> {
                return vec4<f32>(in_fog(in.world, in.color.rgb), 1.0);
            }",
        );
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let card = Instance3d {
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, -10.5)).to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let camera = Camera3d {
            eye: [0.0; 3],
            target: [0.0, 0.0, -1.0],
            ..Default::default()
        };
        let mut fog = Fog {
            kind: axiom_core::fog::FogKind::Linear,
            color: [1.0, 0.0, 0.0],
            start: 0.0,
            end: 20.0,
            ..Default::default()
        };
        for shader in [unlit.unwrap().unwrap(), own.unwrap()] {
            let mesh = renderer.upload_asset(&cube).unwrap();
            pollster::block_on(renderer.set_surface_shader(mesh, &shader)).unwrap();
            for (enabled, wanted) in [(false, 255), (true, 128)] {
                fog.enabled = enabled;
                renderer.set_fog(fog).unwrap();
                let mut target = None;
                renderer
                    .render_to(&mut target, [32, 32], &[(mesh, &[card])], &camera)
                    .unwrap();
                let [r, g, b, _] = read_pixel(&context, target.as_ref().unwrap(), [16, 16]);
                assert_eq!(r, 255);
                assert!(g.abs_diff(wanted) < 3 && b == g, "{enabled} {g} {b}");
            }
        }
    }

    #[test]
    fn a_fine_pattern_far_away_does_not_shimmer() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let file = std::env::temp_dir().join(format!("axiom-stripes-{}.ppm", std::process::id()));
        let mut picture = b"P6 256 256 255 ".to_vec();
        for at in 0..256 * 256 {
            picture.extend([if (at % 256) / 8 % 2 == 0 { 255 } else { 0 }; 3]);
        }
        std::fs::write(&file, picture).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Plane.asset().unwrap();
        asset.texture = Picture::read(&file).unwrap();
        // The pattern many times over a floor that goes far away.
        for vertex in &mut asset.mesh.vertices {
            vertex.uv = vertex.uv.map(|uv| uv * 40.0);
        }
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mesh = renderer.upload_asset(&asset).unwrap();
        std::fs::remove_file(&file).unwrap();
        let floor = Instance3d {
            model: Mat4::from_scale(Vec3::new(20.0, 1.0, 20.0)).to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let camera = Camera3d {
            eye: [0.0, 1.5, 0.0],
            target: [0.0, 1.0, -8.0],
            ..Default::default()
        };
        // How far neighbours along a row are apart, near the horizon and
        // half way down.
        let mut rough = |quality| {
            renderer.set_texture_quality(quality);
            let mut target = None;
            renderer
                .render_to(&mut target, [128, 128], &[(mesh, &[floor])], &camera)
                .unwrap();
            let pixels = read_pixels(&context, target.as_ref().unwrap());
            [66, 84].map(|row: usize| {
                let row = &pixels[row * 128..][..128];
                let apart = row
                    .windows(2)
                    .map(|pair| u32::from(pair[0][0].abs_diff(pair[1][0])));
                apart.sum::<u32>() / 127
            })
        };
        let seen = [0, 1, 2, 3].map(&mut rough);
        assert!(seen[0][0] > 20, "{seen:?}");
        assert!(
            seen[1..].iter().all(|now| now[0] * 4 < seen[0][0]),
            "{seen:?}"
        );
        let same = seen[2] == seen[1] && seen[3] == seen[1];
        if same && !context.is_software() {
            // The settings of a driver go before those of the game; without
            // a card there is no such driver.
            eprintln!(
                "texture quality 2 and 3 look like 1: the graphics driver has probably switched anisotropic filtering off; skipped"
            );
        } else {
            assert!(seen[2][1] > seen[1][1] + 3, "{seen:?}");
        }
        assert_eq!(rough(0), seen[0]);
        // A film needs one size only: what is written is all there is.
        asset.texture = Texture::white().into();
        let film = renderer.upload_asset(&asset).unwrap();
        let base = &renderer.meshes.get(film).unwrap().base;
        assert_eq!(base.texture.mip_level_count(), 1);
    }

    /// A built game has pictures in blocks: they look as the pictures do, and
    /// take a quarter of the card.
    #[test]
    fn packed_pictures_look_like_the_pictures_themselves() {
        use axiom_assets::packed::{write_beside, Meaning};
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        if !context.takes_packed() {
            eprintln!("this adapter takes no packed pictures; skipped");
            return;
        }
        let root = std::env::temp_dir().join(format!("axiom-blocks-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let write = |name: &str, color: &dyn Fn(f32, f32) -> [f32; 3]| {
            let mut bytes = b"P6 256 256 255 ".to_vec();
            for at in 0..256 * 256 {
                let color = color((at % 256) as f32, (at / 256) as f32);
                bytes.extend(color.map(|part| (part * 255.0 + 0.5) as u8));
            }
            std::fs::write(root.join(name), bytes).unwrap();
        };
        write("wall.ppm", &|x, y| {
            let on = ((x / 32.0).floor() + (y / 32.0).floor()) % 2.0;
            [0.2 + 0.6 * on, 0.3 + 0.3 * (x * 0.05).sin().abs(), 0.4]
        });
        write("wall_n.ppm", &|x, y| {
            let (a, b) = ((x * 0.1).sin() * 0.4, (y * 0.1).cos() * 0.4);
            let z = (1.0f32 - a * a - b * b).sqrt();
            [a, b, z].map(|part| part * 0.5 + 0.5)
        });
        write("rough.ppm", &|x, _| [x / 255.0; 3]);
        let look = || {
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
            let mut asset = axiom_assets::builtin::Primitive::Quad.asset().unwrap();
            asset.texture = Picture::read(&root.join("wall.ppm")).unwrap();
            asset.normal_texture = Some(Picture::read(&root.join("wall_n.ppm")).unwrap());
            asset.maps.roughness = Some(Picture::read(&root.join("rough.ppm")).unwrap());
            asset.material.pbr = Some(axiom_assets::PbrMaterial {
                metallic: 0.0,
                roughness: 1.0,
                emissive: [0.0; 3],
            });
            asset.material.normal_map = Some(axiom_assets::NormalMap {
                texture: "wall_n.ppm".into(),
                strength: 1.0,
                flip_y: false,
            });
            let mesh = renderer.upload_asset(&asset).unwrap();
            let held = asset.pictures().filter(|picture| picture.is_held()).count();
            assert_eq!(held, 0, "nothing stays in memory");
            let own = renderer.meshes.get(mesh).unwrap();
            let formats = [&own.base, &own.maps[0], &own.maps[2]].map(|own| own.texture.format());
            let sizes = [1.0, 6.0].map(|far| {
                let quad = Instance3d {
                    model: Mat4::from_rotation_y(0.3).to_cols_array_2d(),
                    color: [1.0; 4],
                    values: [0.0; 4],
                    glow: [0.0; 4],
                };
                let camera = Camera3d {
                    eye: [0.0, 0.0, far],
                    target: [0.0; 3],
                    ..Default::default()
                };
                let mut target = None;
                renderer
                    .render_to(&mut target, [128, 128], &[(mesh, &[quad])], &camera)
                    .unwrap();
                read_pixels(&context, target.as_ref().unwrap())
            });
            (formats, sizes)
        };
        let (plain, before) = look();
        let all = [
            ("wall.ppm", Meaning::Colors),
            ("wall_n.ppm", Meaning::Normals),
            ("rough.ppm", Meaning::Numbers),
        ];
        let all = all.map(|(name, meaning)| (name.to_owned(), meaning));
        assert_eq!(write_beside(&root, &all.into(), None).unwrap(), 3);
        let (packed, after) = look();
        use wgpu::TextureFormat::{Bc5RgUnorm, Bc7RgbaUnorm, Bc7RgbaUnormSrgb, Rgba8UnormSrgb};
        assert_eq!(plain[0], Rgba8UnormSrgb);
        assert_eq!(packed, [Bc7RgbaUnormSrgb, Bc5RgUnorm, Bc7RgbaUnorm]);
        for (before, after) in before.iter().zip(&after) {
            let apart = |a: &[u8; 4], b: &[u8; 4]| {
                let all = a.iter().zip(b);
                all.map(|(a, b)| u32::from(a.abs_diff(*b)))
                    .max()
                    .unwrap_or(0)
            };
            let all: Vec<u32> = before.iter().zip(after).map(|(a, b)| apart(a, b)).collect();
            let mean = all.iter().sum::<u32>() as f32 / all.len() as f32;
            let most = all.iter().max().unwrap();
            assert!(mean < 1.5 && *most < 40, "{mean} {most}");
            let seen: u32 = before.iter().map(|pixel| u32::from(pixel[0])).sum();
            assert!(seen > 1000, "something is seen");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Materials of one file have one picture on the card, and none in
    /// memory; a film on one of them leaves the others alone.
    #[test]
    fn a_file_is_uploaded_once_and_let_go_of() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let file = std::env::temp_dir().join(format!("axiom-once-{}.ppm", std::process::id()));
        std::fs::write(&file, b"P6 2 1 255 \x00\xff\x00\x00\xff\x00").unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let handles: Vec<u32> = (0..5)
            .map(|_| {
                asset.texture = Picture::read(&file).unwrap();
                renderer.upload_asset(&asset).unwrap()
            })
            .collect();
        assert!(!asset.texture.is_held());
        let id = asset.texture.id();
        // The card has it: the file is not asked for again.
        std::fs::remove_file(&file).unwrap();
        let more = renderer.upload_asset(&asset).unwrap();
        let base =
            |renderer: &Renderer3d, handle| renderer.meshes.get(handle).unwrap().base.clone();
        let first = base(&renderer, handles[0]);
        assert!(Arc::ptr_eq(&first, &base(&renderer, handles[4])));
        assert!(Arc::ptr_eq(&first, &base(&renderer, more)));
        let frame = Texture {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 255, 0, 0, 255],
        };
        assert!(!renderer.update_base_texture(more, &frame).unwrap());
        asset.texture = frame.clone().into();
        renderer.replace_asset(more, &asset).unwrap();
        assert!(renderer.update_base_texture(more, &frame).unwrap());
        drop(first);
        for handle in handles {
            renderer.unload_asset(handle).unwrap();
        }
        let known = renderer.pictures.known.get(&(id, Meaning::Colors));
        assert_eq!(known.unwrap().strong_count(), 0, "nothing is kept");
    }

    /// Passes nothing is in are left out, not what they showed before.
    #[test]
    fn a_picture_of_nothing_keeps_no_shadow_of_what_was_there() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let new = || pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let object = |at: [f32; 3], size: [f32; 3], flag: f32| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                size.into(),
                glam::Quat::IDENTITY,
                at.into(),
            )
            .to_cols_array_2d(),
            color: [0.8, 0.8, 0.8, flag],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let floor = object(
            [0.0, -0.5, 0.0],
            [20.0, 1.0, 20.0],
            crate::scene3d::NO_SHADOW_CAST,
        );
        let thing = object([0.0, 1.0, 0.0], [1.0; 3], 1.0);
        let camera = Camera3d {
            eye: [3.0, 6.0, 6.0],
            target: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let show = |scenes: &[&[Instance3d]]| {
            let (mut renderer, mut target) = (new(), None);
            let mesh = renderer.upload_asset(&cube).unwrap();
            for scene in scenes {
                let batches = [(mesh, *scene)];
                renderer
                    .render_to(&mut target, [160, 90], &batches, &camera)
                    .unwrap();
            }
            read_pixels(&context, target.as_ref().unwrap())
        };
        let (bare, full) = ([floor], [floor, thing]);
        let alone = show(&[&bare]);
        assert!(show(&[&full]) != alone);
        assert!(show(&[&full, &bare]) == alone, "a shadow of what is gone");
        assert!(show(&[&full, &bare, &bare, &[], &bare]) == alone);
        assert!(show(&[&bare, &bare, &full]) == show(&[&full]));
    }

    /// Times of the processor for a picture, in ms.
    #[test]
    #[ignore = "a measurement"]
    fn picture_cost() {
        let context = pollster::block_on(GpuContext::headless()).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.compile_apart();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mesh = renderer.upload_asset(&cube).unwrap();
        let object = |at: [f32; 3], size: [f32; 3]| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                size.into(),
                glam::Quat::from_rotation_y(if size[2] < 1.0 { 0.3 } else { 0.0 }),
                at.into(),
            )
            .to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        // Yards behind the walls on both sides of a street.
        let mut street: Vec<_> = [-4.0, 4.0]
            .map(|x| object([x, 3.0, -50.0], [0.4, 6.0, 120.0]))
            .into();
        street.extend((0..20_000).map(|at| {
            let (side, row) = (at % 2, at / 2);
            let x = 5.0 + (row % 100) as f32 * 0.5;
            let x = if side == 0 { x } else { -x };
            object([x, 0.4, -(row / 100) as f32], [0.4; 3])
        }));
        let camera = Camera3d {
            eye: [0.0, 1.7, 2.0],
            target: [0.0, 1.7, -10.0],
            ..Default::default()
        };
        for (name, scene) in [("nothing", &[][..]), ("a street", &street[..])] {
            let mut target = None;
            let (mut cull, mut rest, mut whole) = (0.0, 0.0, 0.0);
            let mut left = 90;
            while left > 0 {
                let begun = Instant::now();
                let batches = [(mesh, scene)];
                renderer
                    .render_to(&mut target, [1920, 1080], &batches, &camera)
                    .unwrap();
                let took = begun.elapsed().as_secs_f64() * 1000.0;
                context.device.poll(wgpu::Maintain::Wait);
                if renderer.farthest.pipeline().ready() || scene.is_empty() {
                    let stats = renderer.stats();
                    left -= 1;
                    if left < 60 {
                        cull += stats.cull_ms / 60.0;
                        rest += stats.encode_submit_ms / 60.0;
                        whole += took / 60.0;
                    }
                }
            }
            let shown = renderer.stats().visible;
            eprintln!(
                "{name}: {shown} shown, whole {whole:.3}, chosen in {cull:.3}, sent in {rest:.3}"
            );
        }
    }

    /// What a wall hides is left out, and is there when one looks past it.
    #[test]
    fn what_is_behind_a_wall_is_not_drawn_and_never_missed() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let new = || pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let (mut whole, mut live) = (new(), new());
        live.compile_apart();
        let cube = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let object = |at: [f32; 3], size: [f32; 3], color: [f32; 3]| Instance3d {
            model: Mat4::from_scale_rotation_translation(
                size.into(),
                glam::Quat::IDENTITY,
                at.into(),
            )
            .to_cols_array_2d(),
            color: [color[0], color[1], color[2], crate::scene3d::UNLIT],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        // A wall with an end, and a yard full of things behind it.
        let mut all = vec![object([-6.0, 1.5, 0.0], [12.0, 3.0, 0.3], [0.2, 0.3, 0.4])];
        all.extend((0..200).map(|at| {
            let place = [(at % 20) as f32 * 0.5 - 11.0, 0.3, -2.0 - (at / 20) as f32];
            object(place, [0.3; 3], [0.9, at as f32 / 60.0, 0.1])
        }));
        let meshes = [&mut whole, &mut live].map(|own| own.upload_asset(&cube).unwrap());
        let (mut targets, mut fewest) = ([None, None], usize::MAX);
        let mut seen = Vec::new();
        // The shader for it comes when it is ready; pictures are whole before.
        let begun = Instant::now();
        while !live.farthest.pipeline().ready() {
            assert!(begun.elapsed().as_secs() < 60);
            let camera = Camera3d {
                eye: [-5.0, 1.6, 4.0],
                target: [-5.0, 1.4, -4.0],
                ..Default::default()
            };
            let batches = [(meshes[1], &all[..])];
            live.render_to(&mut targets[1], [320, 180], &batches, &camera)
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for step in 0..180 {
            // Along the wall and past its end, turning a little: a run.
            // The second time close to the wall.
            let (near, step) = (step >= 90, step % 90);
            let along = (step as f32 - 20.0).max(0.0) * 0.12;
            let camera = Camera3d {
                eye: [-5.0 + along, 1.6, if near { 0.6 } else { 4.0 }],
                target: [-5.0 + along * 0.9, 1.4, -4.0],
                ..Default::default()
            };
            let pictures = [&mut whole, &mut live]
                .into_iter()
                .zip(meshes)
                .zip(&mut targets);
            let pictures: Vec<_> = pictures
                .map(|((renderer, mesh), target)| {
                    let batches = [(mesh, &all[..])];
                    renderer
                        .render_to(target, [320, 180], &batches, &camera)
                        .unwrap();
                    read_pixels(&context, target.as_ref().unwrap())
                })
                .collect();
            context.device.poll(wgpu::Maintain::Wait);
            std::thread::sleep(std::time::Duration::from_millis(2));
            let drawn = live.stats().visible;
            fewest = fewest.min(drawn);
            seen.push(drawn);
            let apart = pictures[0].iter().zip(&pictures[1]).filter(|(a, b)| a != b);
            assert_eq!(apart.count(), 0, "picture {step}: {drawn} drawn");
        }
        assert!(fewest < 40, "most were left out: {seen:?}");
        let all_there = whole.stats().visible;
        assert!(
            seen[89] * 10 > all_there * 7,
            "and are there when they are seen: {all_there} {seen:?}"
        );
        // Another scene does not go by the depth of this one.
        live.start_over().unwrap();
        let mesh = live.upload_asset(&cube).unwrap();
        let camera = Camera3d {
            eye: [-5.0, 1.6, 4.0],
            target: [-5.0, 1.4, -4.0],
            ..Default::default()
        };
        let mut target = None;
        let yard = [(mesh, &all[1..])];
        live.render_to(&mut target, [320, 180], &yard, &camera)
            .unwrap();
        assert!(live.stats().visible > 50);
    }

    /// The same text is compiled once, and only what is drawn.
    #[test]
    fn a_shader_is_compiled_once_and_no_more_of_it_than_is_needed() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mut meshes = Vec::new();
        for _ in 0..3 {
            let mesh = renderer.upload_asset(&asset).unwrap();
            let shader = plain_shader("0.0, 1.0, 0.0");
            pollster::block_on(renderer.set_surface_shader(mesh, &shader)).unwrap();
            meshes.push(mesh);
        }
        let other = plain_shader("1.0, 0.0, 0.0");
        pollster::block_on(renderer.set_surface_shader(meshes[2], &other)).unwrap();
        assert_eq!(renderer.shaders.len(), 2);
        let [a, b, c] = [0, 1, 2].map(|at| renderer.surface_pipelines[&meshes[at]].clone());
        assert!(Arc::ptr_eq(&a, &b) && !Arc::ptr_eq(&a, &c));
        let built = |pipelines: &MeshPipelines| {
            let done = pipelines.all().filter(|pipeline| pipeline.done().is_some());
            done.count()
        };
        assert_eq!((built(&a), built(&c)), (1, 1), "of ten");
        // Another scene in the same window needs no compiling.
        renderer.start_over().unwrap();
        assert_eq!(renderer.loaded_mesh_count(), 1);
        let mesh = renderer.upload_asset(&asset).unwrap();
        renderer.compile_apart();
        pollster::block_on(renderer.set_surface_shader(mesh, &plain_shader("0.0, 1.0, 0.0")))
            .unwrap();
        assert!(renderer.shader_ready(mesh));
    }

    /// Frames go on while a shader is compiled, and show it afterwards.
    #[test]
    fn frames_do_not_wait_for_a_shader_that_is_compiled_apart() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        renderer.compile_apart();
        let asset = axiom_assets::builtin::Primitive::Cube.asset().unwrap();
        let mesh = renderer.upload_asset(&asset).unwrap();
        let shader = plain_shader("0.0, 1.0, 0.0");
        pollster::block_on(renderer.set_surface_shader(mesh, &shader)).unwrap();
        let camera = Camera3d {
            eye: [0.0, 0.0, 2.0],
            target: [0.0; 3],
            ..Default::default()
        };
        let cube = Instance3d {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            color: [1.0; 4],
            values: [0.0; 4],
            glow: [0.0; 4],
        };
        let mut target = None;
        // Busy machines without a graphics card take their time.
        let end = Instant::now() + std::time::Duration::from_secs(180);
        loop {
            let ready = renderer.shader_ready(mesh);
            renderer
                .render_to(&mut target, [16, 16], &[(mesh, &[cube])], &camera)
                .unwrap();
            let pixel = read_pixel(&context, target.as_ref().unwrap(), [8, 8]);
            if ready {
                assert_eq!(pixel, [0, 255, 0, 255]);
                break;
            }
            assert!(Instant::now() < end, "the shader never came");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(renderer.take_shader_errors().is_empty());
    }

    /// What the graphics card has against a shader is told, not fatal.
    #[test]
    fn an_error_of_the_card_belongs_to_its_shader() {
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let device = context.device();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let recipe = |source: &'static str| Recipe {
            targets: 1,
            beside: None,
            label: "test",
            module: Module::new(device, "test", source),
            layout: layout.clone(),
            vertex: "main",
            buffers: Vec::new(),
            cull: None,
            depth: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            fragment: None,
            samples: 1,
        };
        let good = "@vertex fn main() -> @builtin(position) vec4<f32> { return vec4<f32>(); }";
        let pairs: Vec<_> = (0..8)
            .map(|_| {
                (
                    Building::begun(recipe(good)),
                    Building::begun(recipe("oops")),
                )
            })
            .collect();
        for (good, bad) in &pairs {
            assert!(good.wait().is_ok());
            let error = bad.wait().as_ref().unwrap_err();
            assert!(error.contains("oops"), "{error}");
        }
    }
}
