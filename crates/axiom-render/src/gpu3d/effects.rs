//! GPU side of [`crate::effects`]: projector (decal), transparent and lens
//! flare passes after the opaque pass, and Visual Effect simulation.
//! Pipelines are built on first use for each target format.
use super::building::{BufferLayout, Building, Module, Recipe};
use super::DEPTH_FORMAT;
use crate::effects::{
    layers, shape, EffectBlend, EffectFrame, EffectVertex, FlareDraw, Layer, ParticleQuad,
    ProjectorBlend, ProjectorShape, SpriteBatch, VfxShape, VisualEffectDraw, MAX_EFFECT_TEXTURES,
    MAX_FLARES, MAX_PROJECTORS, MAX_VISUAL_EFFECTS,
};
use crate::scene3d::Camera3d;
use axiom_assets::Texture;
use axiom_core::{Error, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

const COMMON: &str = include_str!("../effects_common.wgsl");
const EFFECTS: &str = include_str!("../effects.wgsl");
const VFX_TYPES: &str = include_str!("../vfx_types.wgsl");
const VFX_DRAW: &str = include_str!("../vfx.wgsl");
const VFX_SIM: &str = include_str!("../vfx_sim.wgsl");
const SPRITES: &str = include_str!("../effect_sprites.wgsl");
const PARTICLES: &str = include_str!("../particles.wgsl");

/// Shader sources, as compiled (for validation tests).
pub(crate) fn shader_sources() -> [String; 5] {
    [
        format!("{COMMON}{EFFECTS}"),
        format!("{COMMON}{VFX_TYPES}{VFX_DRAW}"),
        format!("{VFX_TYPES}{VFX_SIM}"),
        format!("{COMMON}{SPRITES}"),
        format!("{COMMON}{PARTICLES}"),
    ]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaskEntry {
    world_to_mask: [[f32; 4]; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MaskUniform {
    count: [u32; 4],
    masks: [MaskEntry; crate::effects::MAX_SPRITE_MASKS],
}

/// Uniform alignment of one projector slot (dynamic offsets).
const PROJECTOR_STRIDE: u64 = 256;
/// Quads of one lens flare.
const FLARE_ELEMENTS: usize = 11;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EffectCamera {
    view_projection: [[f32; 4]; 4],
    inverse_view_projection: [[f32; 4]; 4],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    viewport: [f32; 4],
    fog: [[f32; 4]; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FlareVertex {
    position: [f32; 3],
    shape: f32,
    color: [f32; 4],
    uv: [f32; 2],
    source: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ProjectorUniform {
    view_projection: [[f32; 4]; 4],
    color: [f32; 4],
    params: [f32; 4],
    range: [f32; 4],
    uv: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VfxParams {
    emitter: [[f32; 4]; 4],
    shape: [f32; 4],
    box_size: [f32; 4],
    life_speed: [f32; 4],
    gravity_drag: [f32; 4],
    noise: [f32; 4],
    color_start: [f32; 4],
    color_end: [f32; 4],
    size: [f32; 4],
    counts: [u32; 4],
}

/// Bytes of one simulated particle (see vfx_types.wgsl).
const PARTICLE_BYTES: u64 = 32;

pub(super) struct Pipelines {
    format: wgpu::TextureFormat,
    samples: u32,
    alpha: Building,
    additive: Building,
    vfx_alpha: Building,
    vfx_additive: Building,
    flare: Building,
    sprite_alpha: Building,
    sprite_additive: Building,
    particles: Building,
    /// Multiply, additive, alpha.
    projector: [Building; 3],
    sky: Building,
    grid: Building,
}

struct GpuVisualEffect {
    capacity: u32,
    particles: wgpu::Buffer,
    params: wgpu::Buffer,
    step_group: wgpu::BindGroup,
    draw_group: wgpu::BindGroup,
    cursor: u32,
    blend: EffectBlend,
    last: VfxParams,
}

pub(super) struct EffectTexture {
    group: wgpu::BindGroup,
    texture: wgpu::Texture,
    size: [u32; 2],
}

pub(super) struct EffectRenderer {
    camera_layout: wgpu::BindGroupLayout,
    depth_layout: wgpu::BindGroupLayout,
    projector_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    vfx_draw_layout: wgpu::BindGroupLayout,
    vfx_step_layout: wgpu::BindGroupLayout,
    mask_layout: wgpu::BindGroupLayout,
    masks: wgpu::Buffer,
    mask_group: wgpu::BindGroup,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    projectors: wgpu::Buffer,
    projector_group: wgpu::BindGroup,
    white: wgpu::BindGroup,
    textures: BTreeMap<u32, EffectTexture>,
    textures_of: EffectUploader,
    /// Alpha, additive and sprite vertices.
    vertices: [Option<(wgpu::Buffer, usize)>; 3],
    particles: Option<(wgpu::Buffer, usize)>,
    flares: wgpu::Buffer,
    flare_upload: Vec<FlareVertex>,
    pipelines: Vec<Pipelines>,
    /// Build whole sets at once.
    eager: bool,
    step_pipeline: Option<wgpu::ComputePipeline>,
    effects: BTreeMap<u32, GpuVisualEffect>,
    time: f32,
    steps: u32,
}

fn layout_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}

fn uniform_type(dynamic: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: dynamic,
        min_binding_size: None,
    }
}

fn storage_type(read_only: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only },
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}

impl Pipelines {
    /// All but the sky, which most scenes show at once.
    fn rest(&self) -> [&Building; 12] {
        [
            &self.alpha,
            &self.sprite_alpha,
            &self.particles,
            &self.additive,
            &self.sprite_additive,
            &self.projector[2],
            &self.projector[0],
            &self.projector[1],
            &self.flare,
            &self.vfx_alpha,
            &self.vfx_additive,
            &self.grid,
        ]
    }

    fn begin_rest(&self) {
        self.rest().into_iter().for_each(Building::begin_later);
    }
}

/// Draws some of the transparent meshes, by their numbers.
type DrawGlass<'a> = dyn Fn(&mut wgpu::RenderPass<'_>, std::ops::Range<usize>) -> usize + 'a;

/// Transparent meshes among the effects.
pub(super) struct Glass<'a> {
    /// How far each is, squared; far ones first.
    pub far: Vec<f32>,
    pub draw: &'a DrawGlass<'a>,
}

/// Where effects are drawn.
pub(super) struct EffectTarget<'a> {
    pub color: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    /// The depth of the scene with as many samples, to be behind it.
    pub tested: &'a wgpu::TextureView,
    /// The same with one sample, to look at.
    pub depth: &'a wgpu::TextureView,
    pub samples: u32,
}

impl EffectRenderer {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        use wgpu::ShaderStages as Stage;
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let camera_entry = layout_entry(0, Stage::VERTEX_FRAGMENT, uniform_type(false));
        let depth_entry = layout_entry(
            1,
            Stage::VERTEX_FRAGMENT,
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        );
        let camera_layout = layout("Axiom effect camera", &[camera_entry]);
        let depth_layout = layout("Axiom effect depth", &[camera_entry, depth_entry]);
        let projector_layout = layout(
            "Axiom projector",
            &[layout_entry(0, Stage::FRAGMENT, uniform_type(true))],
        );
        let texture_layout = layout(
            "Axiom effect texture",
            &[
                layout_entry(
                    0,
                    Stage::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                layout_entry(
                    1,
                    Stage::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        );
        let vfx_draw_layout = layout(
            "Axiom visual effect draw",
            &[
                layout_entry(0, Stage::VERTEX, uniform_type(false)),
                layout_entry(1, Stage::VERTEX, storage_type(true)),
            ],
        );
        let vfx_step_layout = layout(
            "Axiom visual effect step",
            &[
                layout_entry(0, Stage::COMPUTE, uniform_type(false)),
                layout_entry(1, Stage::COMPUTE, storage_type(false)),
            ],
        );
        let mask_layout = layout(
            "Axiom sprite masks",
            &[layout_entry(0, Stage::FRAGMENT, uniform_type(false))],
        );
        let masks = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom sprite masks"),
            size: std::mem::size_of::<MaskUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mask_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom sprite masks"),
            layout: &mask_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: masks.as_entire_binding(),
            }],
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom effect camera"),
            size: std::mem::size_of::<EffectCamera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom effect camera"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            }],
        });
        let projectors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom projectors"),
            // The last slots hold the sky and the grid.
            size: PROJECTOR_STRIDE * (MAX_PROJECTORS as u64 + 2),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let projector_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom projectors"),
            layout: &projector_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &projectors,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<ProjectorUniform>() as u64),
                }),
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Axiom effect sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let flares = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom lens flares"),
            size: (MAX_FLARES * FLARE_ELEMENTS * 6 * std::mem::size_of::<FlareVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let textures_of = EffectUploader {
            layout: texture_layout.clone(),
            sampler,
            next: Arc::new(AtomicU32::new(1)),
        };
        let white = textures_of.make(device, queue, &Texture::white()).group;
        Self {
            camera_layout,
            depth_layout,
            projector_layout,
            vfx_draw_layout,
            vfx_step_layout,
            mask_layout,
            masks,
            mask_group,
            camera,
            camera_group,
            projectors,
            projector_group,
            white,
            textures_of,
            texture_layout,
            textures: BTreeMap::new(),
            vertices: [None, None, None],
            particles: None,
            flares,
            flare_upload: Vec::new(),
            pipelines: Vec::new(),
            eager: true,
            step_pipeline: None,
            effects: BTreeMap::new(),
            time: 0.0,
            steps: 0,
        }
    }

    pub(super) fn upload_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &Texture,
    ) -> Result<u32> {
        texture.validate()?;
        if self.textures.len() >= MAX_EFFECT_TEXTURES {
            return Err(Error("effect texture limit exceeded".into()));
        }
        let (handle, made) = self.textures_of.give(device, queue, texture);
        self.textures.insert(handle, made);
        Ok(handle)
    }

    pub(super) fn texture_uploader(&self) -> EffectUploader {
        self.textures_of.clone()
    }

    /// Take in textures another thread gave the card.
    pub(super) fn adopt(&mut self, made: BTreeMap<u32, EffectTexture>) {
        self.textures.extend(made);
    }

    /// Replace an effect texture's image (video frames).
    pub(super) fn replace_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: u32,
        texture: &Texture,
    ) -> Result<()> {
        texture.validate()?;
        let slot = self
            .textures
            .get_mut(&handle)
            .ok_or_else(|| Error("unknown effect texture".into()))?;
        // The same size takes the new picture as it is.
        if slot.size == [texture.width, texture.height] {
            write(queue, &slot.texture, texture, 0..texture.height);
        } else {
            *slot = self.textures_of.make(device, queue, texture);
        }
        Ok(())
    }

    /// See [`EffectTexture::write_rows`].
    pub(super) fn write_rows(
        &self,
        queue: &wgpu::Queue,
        handle: u32,
        texture: &Texture,
        rows: std::ops::Range<u32>,
    ) -> Result<bool> {
        let slot = self.textures.get(&handle);
        let slot = slot.ok_or_else(|| Error("unknown effect texture".into()))?;
        slot.write_rows(queue, texture, rows)
    }

    /// The bind group of an effect texture (white when none or unknown).
    pub(super) fn texture_bind(&self, handle: Option<u32>) -> &wgpu::BindGroup {
        handle
            .and_then(|handle| self.textures.get(&handle))
            .map_or(&self.white, |texture| &texture.group)
    }

    pub(super) fn texture_layout(&self) -> &wgpu::BindGroupLayout {
        &self.texture_layout
    }

    pub(super) fn unload_texture(&mut self, handle: u32) -> Result<()> {
        self.textures
            .remove(&handle)
            .map(|_| ())
            .ok_or_else(|| Error("unknown effect texture".into()))
    }

    pub(super) fn validate(&self, frame: &EffectFrame) -> Result<()> {
        frame.validate()?;
        for projector in &frame.projectors {
            if let ProjectorShape::Texture(handle) = projector.shape {
                if !self.textures.contains_key(&handle) {
                    return Err(Error("unknown effect texture".into()));
                }
            }
        }
        Ok(())
    }

    /// Let go of what a scene uploaded; the pipelines stay.
    pub(super) fn forget_scene(&mut self) -> BTreeMap<u32, EffectTexture> {
        self.effects.clear();
        self.time = 0.0;
        std::mem::take(&mut self.textures)
    }

    /// Build no more than what is asked for, until [`Self::begin_rest`].
    pub(super) fn wait_with_rest(&mut self) {
        self.eager = false;
    }

    pub(super) fn begin_rest(&mut self) {
        self.eager = true;
        self.pipelines.iter().for_each(Pipelines::begin_rest);
    }

    /// Build all there is for a format now.
    pub(super) fn prepare(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let set = self.pipelines(device, format, 1);
        let all = set.rest().into_iter().chain([&set.sky]);
        all.clone().for_each(Building::begin);
        all.for_each(|pipeline| _ = pipeline.wait());
    }

    /// Whether the sky of a set that was asked for is not there yet.
    pub(super) fn compiling_sky(&self) -> bool {
        self.pipelines.iter().any(|set| set.sky.pending())
    }

    pub(super) fn visual_effect_count(&self) -> usize {
        self.effects.len()
    }

    pub(super) fn particle_capacity(&self) -> u64 {
        self.effects
            .values()
            .map(|effect| u64::from(effect.capacity))
            .sum()
    }

    fn shader(device: &wgpu::Device, label: &str, source: String) -> wgpu::ShaderModule {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        })
    }

    pub(super) fn pipelines(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> &Pipelines {
        let known = |set: &Pipelines| (set.format, set.samples) == (format, samples);
        if let Some(index) = self.pipelines.iter().position(known) {
            return &self.pipelines[index];
        }
        let [effects_source, vfx_source, _, sprites_source, particles_source] = shader_sources();
        let effects = Module::new(device, "Axiom effects", effects_source);
        let sprites = Module::new(device, "Axiom sprites", sprites_source);
        let vfx = Module::new(device, "Axiom visual effects", vfx_source);
        let particles = Module::new(device, "Axiom particles", particles_source);
        let layout = |groups: &[&wgpu::BindGroupLayout]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: groups,
                push_constant_ranges: &[],
            })
        };
        let camera_only = layout(&[&self.camera_layout]);
        let with_depth = layout(&[&self.depth_layout]);
        let vfx_layout = layout(&[&self.camera_layout, &self.vfx_draw_layout]);
        let sprite_layout = layout(&[&self.camera_layout, &self.texture_layout, &self.mask_layout]);
        let particle_layout = layout(&[&self.camera_layout, &self.texture_layout]);
        let projector_layout = layout(&[
            &self.depth_layout,
            &self.projector_layout,
            &self.texture_layout,
        ]);
        let alpha_blend = wgpu::BlendState::ALPHA_BLENDING;
        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let multiply_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let projector_additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: additive_blend.alpha,
        };
        let effect_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x4, 3 => Float32x2
        ];
        let flare_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x4, 3 => Float32x2, 4 => Float32x4
        ];
        let particle_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32, 2 => Float32x3, 3 => Float32, 4 => Float32x3
        ];
        let particle_attributes = [
            particle_attributes[0],
            particle_attributes[1],
            particle_attributes[2],
            particle_attributes[3],
            particle_attributes[4],
            // After the padding of `up`.
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 5,
            },
        ];
        let particle_buffer = [(
            std::mem::size_of::<ParticleQuad>() as u64,
            wgpu::VertexStepMode::Instance,
            particle_attributes.to_vec(),
        )];
        let effect_buffer = [(
            std::mem::size_of::<EffectVertex>() as u64,
            wgpu::VertexStepMode::Vertex,
            effect_attributes.to_vec(),
        )];
        let flare_buffer = [(
            std::mem::size_of::<FlareVertex>() as u64,
            wgpu::VertexStepMode::Vertex,
            flare_attributes.to_vec(),
        )];
        let depth_test = Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Greater,
            stencil: Default::default(),
            bias: Default::default(),
        });
        let pipeline = |label: &'static str,
                        layout: &wgpu::PipelineLayout,
                        module: &Module,
                        vertex: &'static str,
                        buffers: &[BufferLayout],
                        fragment: &'static str,
                        blend: wgpu::BlendState,
                        depth: Option<wgpu::DepthStencilState>| {
            Building::new(Recipe {
                targets: 1,
                beside: None,
                label,
                module: module.clone(),
                layout: layout.clone(),
                vertex,
                buffers: buffers.to_vec(),
                cull: None,
                depth,
                fragment: Some((
                    fragment,
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                )),
                samples,
            })
        };
        let set = Pipelines {
            format,
            samples,
            alpha: pipeline(
                "Axiom effects (alpha)",
                &camera_only,
                &effects,
                "vs_effect",
                &effect_buffer,
                "fs_effect",
                alpha_blend,
                depth_test.clone(),
            ),
            additive: pipeline(
                "Axiom effects (additive)",
                &camera_only,
                &effects,
                "vs_effect",
                &effect_buffer,
                "fs_effect",
                additive_blend,
                depth_test.clone(),
            ),
            vfx_alpha: pipeline(
                "Axiom visual effects (alpha)",
                &vfx_layout,
                &vfx,
                "vs_particle",
                &[],
                "fs_effect",
                alpha_blend,
                depth_test.clone(),
            ),
            vfx_additive: pipeline(
                "Axiom visual effects (additive)",
                &vfx_layout,
                &vfx,
                "vs_particle",
                &[],
                "fs_effect",
                additive_blend,
                depth_test.clone(),
            ),
            flare: pipeline(
                "Axiom lens flares",
                &with_depth,
                &effects,
                "vs_flare",
                &flare_buffer,
                "fs_effect",
                additive_blend,
                None,
            ),
            sprite_alpha: pipeline(
                "Axiom sprites (alpha)",
                &sprite_layout,
                &sprites,
                "vs_sprite",
                &effect_buffer,
                "fs_sprite",
                alpha_blend,
                depth_test.clone(),
            ),
            sprite_additive: pipeline(
                "Axiom sprites (additive)",
                &sprite_layout,
                &sprites,
                "vs_sprite",
                &effect_buffer,
                "fs_sprite",
                additive_blend,
                depth_test.clone(),
            ),
            particles: pipeline(
                "Axiom particles",
                &particle_layout,
                &particles,
                "vs_particle_quad",
                &particle_buffer,
                "fs_particle_quad",
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                depth_test.clone(),
            ),
            sky: pipeline(
                "Axiom sky",
                &projector_layout,
                &effects,
                "vs_sky",
                &[],
                "fs_sky",
                wgpu::BlendState::REPLACE,
                // Behind everything, for each sample.
                Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: false,
                    depth_compare: wgpu::CompareFunction::GreaterEqual,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
            ),
            grid: pipeline(
                "Axiom grid",
                &projector_layout,
                &effects,
                "vs_fullscreen",
                &[],
                "fs_grid",
                alpha_blend,
                None,
            ),
            projector: [multiply_blend, projector_additive, alpha_blend].map(|blend| {
                pipeline(
                    "Axiom projector",
                    &projector_layout,
                    &effects,
                    "vs_fullscreen",
                    &[],
                    "fs_projector",
                    blend,
                    None,
                )
            }),
        };
        set.sky.hurry();
        if self.eager {
            set.begin_rest();
        }
        self.pipelines.push(set);
        self.pipelines.last().expect("pipelines")
    }

    /// Advance the Visual Effects one step, dropping those not listed.
    pub(super) fn step(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dt: f32,
        effects: &[VisualEffectDraw],
    ) -> Result<()> {
        if !dt.is_finite() || !(0.0..=1.0).contains(&dt) {
            return Err(Error("invalid visual effect step".into()));
        }
        if effects.len() > MAX_VISUAL_EFFECTS {
            return Err(Error("visual effect limit exceeded".into()));
        }
        for effect in effects {
            effect.validate()?;
        }
        self.effects
            .retain(|id, _| effects.iter().any(|effect| effect.id == *id));
        if effects.is_empty() {
            return Ok(());
        }
        self.time = (self.time + dt) % 3600.0;
        self.steps = self.steps.wrapping_add(1);
        let pipeline = self.step_pipeline.get_or_insert_with(|| {
            let [_, _, source, _, _] = shader_sources();
            let module = Self::shader(device, "Axiom visual effect step", source);
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[&self.vfx_step_layout],
                push_constant_ranges: &[],
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("Axiom visual effect step"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("cs_step"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Axiom visual effects"),
        });
        for effect in effects {
            let fresh = self
                .effects
                .get(&effect.id)
                .is_none_or(|gpu| gpu.capacity != effect.capacity);
            if fresh {
                let particles = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom visual effect particles"),
                    size: u64::from(effect.capacity) * PARTICLE_BYTES,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let params = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom visual effect parameters"),
                    size: std::mem::size_of::<VfxParams>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = |layout| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Axiom visual effect"),
                        layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: params.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: particles.as_entire_binding(),
                            },
                        ],
                    })
                };
                let step_group = group(&self.vfx_step_layout);
                let draw_group = group(&self.vfx_draw_layout);
                self.effects.insert(
                    effect.id,
                    GpuVisualEffect {
                        capacity: effect.capacity,
                        particles,
                        params,
                        step_group,
                        draw_group,
                        cursor: 0,
                        blend: effect.blend,
                        last: VfxParams::zeroed(),
                    },
                );
            }
            let gpu = self.effects.get_mut(&effect.id).expect("visual effect");
            // New buffers start zeroed: every particle dead.
            if effect.restart && !fresh {
                encoder.clear_buffer(&gpu.particles, 0, None);
                gpu.cursor = 0;
            }
            gpu.blend = effect.blend;
            let params = vfx_params(effect, dt, self.time, gpu.cursor, self.steps);
            gpu.cursor = (gpu.cursor + effect.spawn) % effect.capacity;
            gpu.last = params;
            queue.write_buffer(&gpu.params, 0, bytemuck::bytes_of(&params));
            // Each effect has its own parameter buffer; all writes land
            // before this submission.
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Axiom visual effect step"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &gpu.step_group, &[]);
            pass.dispatch_workgroups(effect.capacity.div_ceil(64), 1, 1);
        }
        queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Whether `frame` draws anything (and the opaque depth must be kept).
    pub(super) fn active(&self, frame: &EffectFrame) -> bool {
        frame.sky.is_some()
            || frame.grid.is_some()
            || !frame.alpha.is_empty()
            || !frame.additive.is_empty()
            || !frame.sprites.is_empty()
            || !frame.particles.is_empty()
            || !frame.flares.is_empty()
            || !frame.projectors.is_empty()
            || frame
                .visual_effects
                .iter()
                .any(|id| self.effects.contains_key(id))
    }

    /// Whether something of the frame looks at the depth of the scene.
    pub(super) fn reads_depth(&self, frame: &EffectFrame) -> bool {
        frame.grid.is_some() || !frame.projectors.is_empty() || !frame.flares.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: EffectTarget<'_>,
        viewport: [u32; 4],
        camera: &Camera3d,
        view_projection: Mat4,
        fog: [[f32; 4]; 2],
        frame: &EffectFrame,
        glass: Glass<'_>,
    ) -> Result<usize> {
        if !self.active(frame) && glass.far.is_empty() {
            return Ok(0);
        }
        let EffectTarget {
            color: target,
            format,
            tested,
            depth,
            samples,
        } = target;
        let [x, y, width, height] = viewport;
        let eye = Vec3::from_array(camera.eye);
        let [right, up] = camera.axes();
        let uniform = EffectCamera {
            view_projection: view_projection.to_cols_array_2d(),
            inverse_view_projection: view_projection.inverse().to_cols_array_2d(),
            eye: [eye.x, eye.y, eye.z, 1.0],
            right: right.extend(0.0).to_array(),
            up: up.extend(0.0).to_array(),
            viewport: [x as f32, y as f32, width as f32, height as f32],
            fog,
        };
        queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&uniform));
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom effect depth"),
            layout: &self.depth_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        // Sprites: one buffer, a range per batch; masks in a uniform.
        let sprite_vertices: Vec<EffectVertex> = frame
            .sprites
            .iter()
            .flat_map(|batch| batch.vertices.iter().copied())
            .collect();
        if !frame.sprites.is_empty() {
            let mut uniform = MaskUniform::zeroed();
            uniform.count[0] = frame.masks.len().min(crate::effects::MAX_SPRITE_MASKS) as u32;
            for (slot, mask) in uniform.masks.iter_mut().zip(&frame.masks) {
                slot.world_to_mask = mask.world_to_mask;
                slot.params = [f32::from(u8::from(mask.ellipse)), 0.0, 0.0, 0.0];
            }
            queue.write_buffer(&self.masks, 0, bytemuck::bytes_of(&uniform));
        }
        // Vertex uploads (grown to the next power of two).
        for (slot, list) in [&frame.alpha, &frame.additive, &sprite_vertices]
            .into_iter()
            .enumerate()
        {
            if list.is_empty() {
                continue;
            }
            let needed = list.len();
            if self.vertices[slot]
                .as_ref()
                .is_none_or(|(_, capacity)| *capacity < needed)
            {
                let capacity = needed.next_power_of_two().max(1024);
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom effect vertices"),
                    size: (capacity * std::mem::size_of::<EffectVertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.vertices[slot] = Some((buffer, capacity));
            }
            let (buffer, _) = self.vertices[slot].as_ref().expect("effect vertices");
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(list));
        }
        if !frame.particles.is_empty() {
            let needed = frame.particles.len();
            if self
                .particles
                .as_ref()
                .is_none_or(|(_, capacity)| *capacity < needed)
            {
                let capacity = needed.next_power_of_two().max(1024);
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Axiom particles"),
                    size: (capacity * std::mem::size_of::<ParticleQuad>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.particles = Some((buffer, capacity));
            }
            let (buffer, _) = self.particles.as_ref().expect("particles");
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&frame.particles));
        }
        for (index, projector) in frame.projectors.iter().enumerate() {
            let uniform = projector_uniform(projector);
            queue.write_buffer(
                &self.projectors,
                index as u64 * PROJECTOR_STRIDE,
                bytemuck::bytes_of(&uniform),
            );
        }
        if let Some(sky) = &frame.sky {
            let column = |rgb: [f32; 3], w: f32| [rgb[0], rgb[1], rgb[2], w];
            let uniform = ProjectorUniform {
                view_projection: [
                    column(sky.top, sky.exposure),
                    column(sky.horizon, sky.rotation),
                    column(sky.bottom, if sky.texture.is_some() { 1.0 } else { 0.0 }),
                    [0.0; 4],
                ],
                color: column(sky.tint, 1.0),
                params: [0.0; 4],
                range: [0.0; 4],
                uv: [0.0; 4],
            };
            queue.write_buffer(
                &self.projectors,
                MAX_PROJECTORS as u64 * PROJECTOR_STRIDE,
                bytemuck::bytes_of(&uniform),
            );
        }
        // Its lines are made for a camera with an eye.
        let grid = (frame.grid.as_ref()).filter(|_| camera.orthographic.is_none());
        if let Some(grid) = grid {
            let uniform = ProjectorUniform {
                view_projection: [grid.minor, grid.major, grid.x_axis, grid.z_axis],
                color: [0.0; 4],
                params: [grid.cell, 0.0, 0.0, 0.0],
                range: [0.0; 4],
                uv: [0.0; 4],
            };
            queue.write_buffer(
                &self.projectors,
                (MAX_PROJECTORS as u64 + 1) * PROJECTOR_STRIDE,
                bytemuck::bytes_of(&uniform),
            );
        }
        let aspect = width as f32 / height.max(1) as f32;
        self.flare_upload.clear();
        for flare in &frame.flares {
            flare_quads(&mut self.flare_upload, flare, eye, view_projection, aspect);
        }
        if !self.flare_upload.is_empty() {
            queue.write_buffer(&self.flares, 0, bytemuck::cast_slice(&self.flare_upload));
        }
        let flare_vertices = self.flare_upload.len() as u32;
        self.pipelines(device, format, samples);
        let pipelines = self
            .pipelines
            .iter()
            .find(|set| (set.format, set.samples) == (format, samples))
            .expect("effect pipelines");
        let mut draws = 0;
        let color = |load| wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        };
        let viewport_of = |pass: &mut wgpu::RenderPass<'_>| {
            pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, width, height);
        };
        // The sky fills what the opaque pass left empty.
        if let Some(sky) = &frame.sky {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom sky"),
                color_attachments: &[Some(color(wgpu::LoadOp::Load))],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: tested,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            viewport_of(&mut pass);
            pass.set_bind_group(0, &depth_group, &[]);
            pass.set_pipeline(&pipelines.sky);
            pass.set_bind_group(
                1,
                &self.projector_group,
                &[(MAX_PROJECTORS as u64 * PROJECTOR_STRIDE) as u32],
            );
            let texture = sky
                .texture
                .and_then(|handle| self.textures.get(&handle))
                .map_or(&self.white, |texture| &texture.group);
            pass.set_bind_group(2, texture, &[]);
            pass.draw(0..3, 0..1);
            draws += 1;
        }
        if frame.grid.is_some() && camera.orthographic.is_none() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom grid"),
                color_attachments: &[Some(color(wgpu::LoadOp::Load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            viewport_of(&mut pass);
            pass.set_bind_group(0, &depth_group, &[]);
            pass.set_pipeline(&pipelines.grid);
            pass.set_bind_group(
                1,
                &self.projector_group,
                &[((MAX_PROJECTORS as u64 + 1) * PROJECTOR_STRIDE) as u32],
            );
            pass.set_bind_group(2, &self.white, &[]);
            pass.draw(0..3, 0..1);
            draws += 1;
        }
        // Projectors land on the opaque surfaces before anything transparent.
        if !frame.projectors.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom projectors"),
                color_attachments: &[Some(color(wgpu::LoadOp::Load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            viewport_of(&mut pass);
            pass.set_bind_group(0, &depth_group, &[]);
            for (index, projector) in frame.projectors.iter().enumerate() {
                let blend = match projector.blend {
                    ProjectorBlend::Multiply => 0,
                    ProjectorBlend::Additive => 1,
                    ProjectorBlend::Alpha => 2,
                };
                pass.set_pipeline(&pipelines.projector[blend]);
                pass.set_bind_group(
                    1,
                    &self.projector_group,
                    &[(index as u64 * PROJECTOR_STRIDE) as u32],
                );
                let texture = match projector.shape {
                    ProjectorShape::Texture(handle) => self
                        .textures
                        .get(&handle)
                        .map_or(&self.white, |texture| &texture.group),
                    _ => &self.white,
                };
                pass.set_bind_group(2, texture, &[]);
                pass.draw(0..3, 0..1);
                draws += 1;
            }
        }
        let effects = frame.visual_effects.iter();
        let effects = effects.filter_map(|id| {
            let [x, y, z, _] = self.effects.get(id)?.last.emitter[3];
            Some((*id, Vec3::new(x, y, z)))
        });
        let steps = layers(
            frame,
            |at| camera.away(at),
            glass.far.iter().copied(),
            effects,
        );
        if !steps.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom transparent things"),
                color_attachments: &[Some(color(wgpu::LoadOp::Load))],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: tested,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            viewport_of(&mut pass);
            // Where the vertices of each sprite batch and the particles of
            // each run begin.
            let starts = |counts: &mut dyn Iterator<Item = usize>| {
                let mut all = vec![0u32];
                let mut sum = 0;
                for count in counts {
                    sum += count as u32;
                    all.push(sum);
                }
                all
            };
            let sprites = starts(&mut frame.sprites.iter().map(|batch| batch.vertices.len()));
            let runs = starts(&mut frame.particle_runs.iter().map(|run| run.1 as usize));
            for step in steps {
                if !matches!(step, Layer::Glass(..)) {
                    pass.set_bind_group(0, &self.camera_group, &[]);
                }
                match step {
                    Layer::Glass(from, to) => draws += (glass.draw)(&mut pass, from..to),
                    Layer::Triangles(blend, from, to) => {
                        let (slot, pipeline) = match blend {
                            EffectBlend::Alpha => (0, &pipelines.alpha),
                            EffectBlend::Additive => (1, &pipelines.additive),
                        };
                        let (buffer, _) = self.vertices[slot].as_ref().expect("effect vertices");
                        pass.set_pipeline(pipeline);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.draw(from as u32..to as u32, 0..1);
                        draws += 1;
                    }
                    Layer::Sprites(from, to) => {
                        let Some((buffer, _)) = self.vertices[2].as_ref() else {
                            continue;
                        };
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.set_bind_group(2, &self.mask_group, &[]);
                        // Neighbours with the same picture are one draw.
                        let same = |a: &SpriteBatch, b: &SpriteBatch| {
                            a.texture == b.texture && a.blend == b.blend
                        };
                        let mut at = from;
                        for group in frame.sprites[from..to].chunk_by(same) {
                            let vertices = sprites[at]..sprites[at + group.len()];
                            at += group.len();
                            if vertices.is_empty() {
                                continue;
                            }
                            let batch = &group[0];
                            pass.set_pipeline(match batch.blend {
                                EffectBlend::Alpha => &pipelines.sprite_alpha,
                                EffectBlend::Additive => &pipelines.sprite_additive,
                            });
                            let texture = batch
                                .texture
                                .and_then(|handle| self.textures.get(&handle))
                                .map_or(&self.white, |texture| &texture.group);
                            pass.set_bind_group(1, texture, &[]);
                            pass.draw(vertices, 0..1);
                            draws += 1;
                        }
                    }
                    Layer::Particles(from, to) => {
                        let (from, to) = (from as u32, to as u32);
                        let (buffer, _) = self.particles.as_ref().expect("particles");
                        pass.set_pipeline(&pipelines.particles);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        // The runs that have some of them.
                        let first = runs.partition_point(|start| *start <= from) - 1;
                        for (at, &(texture, _)) in
                            frame.particle_runs.iter().enumerate().skip(first)
                        {
                            let own = runs[at].max(from)..runs[at + 1].min(to);
                            if runs[at] >= to {
                                break;
                            }
                            pass.set_bind_group(1, self.texture_bind(texture), &[]);
                            pass.draw(0..6, own);
                            draws += 1;
                        }
                    }
                    Layer::VisualEffect(id) => {
                        let Some(effect) = self.effects.get(&id) else {
                            continue;
                        };
                        pass.set_pipeline(match effect.blend {
                            EffectBlend::Alpha => &pipelines.vfx_alpha,
                            EffectBlend::Additive => &pipelines.vfx_additive,
                        });
                        pass.set_bind_group(1, &effect.draw_group, &[]);
                        pass.draw(0..effect.capacity * 6, 0..1);
                        draws += 1;
                    }
                }
            }
        }
        if flare_vertices > 0 {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom lens flares"),
                color_attachments: &[Some(color(wgpu::LoadOp::Load))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            viewport_of(&mut pass);
            pass.set_pipeline(&pipelines.flare);
            pass.set_bind_group(0, &depth_group, &[]);
            pass.set_vertex_buffer(0, self.flares.slice(..));
            pass.draw(0..flare_vertices, 0..1);
            draws += 1;
        }
        Ok(draws)
    }
}

/// Rows of the pixels into a texture of their size.
fn write(queue: &wgpu::Queue, into: &wgpu::Texture, texture: &Texture, rows: std::ops::Range<u32>) {
    let long = texture.width as usize * 4;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: into,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: rows.start,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &texture.rgba[rows.start as usize * long..rows.end as usize * long],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width * 4),
            rows_per_image: Some(rows.len() as u32),
        },
        wgpu::Extent3d {
            width: texture.width,
            height: rows.len() as u32,
            depth_or_array_layers: 1,
        },
    );
}

impl EffectTexture {
    /// Take some rows of the picture; false when it has another size.
    pub(super) fn write_rows(
        &self,
        queue: &wgpu::Queue,
        texture: &Texture,
        rows: std::ops::Range<u32>,
    ) -> Result<bool> {
        if self.size != [texture.width, texture.height] {
            return Ok(false);
        }
        texture.validate()?;
        let rows = rows.start..rows.end.min(texture.height);
        if !rows.is_empty() {
            write(queue, &self.texture, texture, rows);
        }
        Ok(true)
    }
}

/// Makes effect textures, on any thread: the numbers of them all are of one
/// row.
#[derive(Clone)]
pub(super) struct EffectUploader {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    next: Arc<AtomicU32>,
}

impl EffectUploader {
    pub fn give(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &Texture,
    ) -> (u32, EffectTexture) {
        let handle = self.next.fetch_add(1, Ordering::Relaxed);
        (handle, self.make(device, queue, texture))
    }

    pub fn make(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &Texture,
    ) -> EffectTexture {
        let size = [texture.width, texture.height];
        let gpu = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Axiom effect texture"),
            size: wgpu::Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        write(queue, &gpu, texture, 0..texture.height);
        let view = gpu.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Axiom effect texture"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        EffectTexture {
            group,
            texture: gpu,
            size,
        }
    }
}

fn projector_uniform(projector: &crate::effects::ProjectorDraw) -> ProjectorUniform {
    let matrix = Mat4::from_cols_array_2d(&projector.view_projection);
    // An orthographic projection keeps w = 1 everywhere; then clip z is
    // already linear. A perspective one has w = view depth: near and far
    // are w at the centre of its z = 0 and z = 1 planes.
    let row = matrix.row(3);
    let orthographic = row.abs_diff_eq(Vec4::new(0.0, 0.0, 0.0, 1.0), 1e-6);
    let range = if orthographic {
        [0.0, 1.0]
    } else {
        let inverse = matrix.inverse();
        let w = |z: f32| row.dot(inverse.project_point3(Vec3::new(0.0, 0.0, z)).extend(1.0));
        [w(0.0), w(1.0)]
    };
    ProjectorUniform {
        view_projection: projector.view_projection,
        color: projector.color,
        params: [
            shape_index(projector.shape),
            projector.falloff.clamp(0.0, 1.0),
            blend_index(projector.blend),
            if orthographic { 1.0 } else { 0.0 },
        ],
        range: [range[0], range[1], 0.0, 0.0],
        uv: projector.uv,
    }
}

fn shape_index(shape: ProjectorShape) -> f32 {
    match shape {
        ProjectorShape::Disc => 0.0,
        ProjectorShape::Square => 1.0,
        ProjectorShape::Texture(_) => 2.0,
    }
}

fn blend_index(blend: ProjectorBlend) -> f32 {
    match blend {
        ProjectorBlend::Multiply => 0.0,
        ProjectorBlend::Additive => 1.0,
        ProjectorBlend::Alpha => 2.0,
    }
}

fn vfx_params(effect: &VisualEffectDraw, dt: f32, time: f32, cursor: u32, step: u32) -> VfxParams {
    let (kind, radius, angle, box_size) = match effect.shape {
        VfxShape::Point => (0.0, 0.0, 0.0, [0.0; 3]),
        VfxShape::Sphere { radius } => (1.0, radius, 0.0, [0.0; 3]),
        VfxShape::Cone { radius, angle } => (2.0, radius, angle.to_radians(), [0.0; 3]),
        VfxShape::Box { size } => (3.0, 0.0, 0.0, size),
    };
    let draw_shape = match effect.blend {
        EffectBlend::Additive => shape::GLOW,
        EffectBlend::Alpha => shape::DISC,
    };
    let [gx, gy, gz] = effect.gravity;
    VfxParams {
        emitter: effect.emitter,
        shape: [kind, radius, angle, draw_shape],
        box_size: [box_size[0], box_size[1], box_size[2], 0.0],
        life_speed: [
            effect.lifetime[0],
            effect.lifetime[1],
            effect.speed[0],
            effect.speed[1],
        ],
        gravity_drag: [gx, gy, gz, effect.drag],
        noise: [effect.turbulence, effect.frequency, effect.swirl, time],
        color_start: effect.color[0],
        color_end: effect.color[1],
        size: [
            effect.size[0],
            effect.size[1],
            dt,
            if effect.world_space { 1.0 } else { 0.0 },
        ],
        counts: [cursor, effect.spawn, step, effect.capacity],
    }
}

/// Screen-space quads of one lens flare: a glow, a core, a streak, a ring
/// and ghosts mirrored through the screen centre. Off-screen sources fade.
fn flare_quads(
    out: &mut Vec<FlareVertex>,
    flare: &FlareDraw,
    eye: Vec3,
    view_projection: Mat4,
    aspect: f32,
) {
    let position = Vec3::from_array(flare.position);
    let (point, directional) = if flare.directional {
        // The sun: far along the direction light comes from.
        let toward = -position.normalize_or_zero();
        if toward == Vec3::ZERO {
            return;
        }
        (eye + toward * 1500.0, true)
    } else {
        // Ignore the light's own object: test a point a little closer.
        let back = (eye - position).normalize_or_zero();
        let distance = (eye - position).length();
        (position + back * (distance * 0.5).min(0.5), false)
    };
    let clip = view_projection * point.extend(1.0);
    if clip.w <= 1e-4 {
        return;
    }
    let ndc = clip.truncate() / clip.w;
    let edge = ndc.x.abs().max(ndc.y.abs());
    let fade = ((1.25 - edge) / 0.35).clamp(0.0, 1.0);
    if fade <= 0.0 || flare.brightness <= 0.0 {
        return;
    }
    let source = [ndc.x, ndc.y, ndc.z, if directional { 1.0 } else { 0.0 }];
    let [r, g, b] = flare.color;
    let strength = flare.brightness * fade;
    let centre = glam::Vec2::new(ndc.x, ndc.y);
    // (offset along source → mirror, size (height share), shape, rgb tint, alpha)
    type Element = (f32, [f32; 2], f32, [f32; 3], f32);
    let elements: [Element; FLARE_ELEMENTS] = [
        (0.0, [0.55, 0.55], shape::GLOW, [1.0, 1.0, 1.0], 0.7),
        (0.0, [0.12, 0.12], shape::GLOW, [1.0, 1.0, 1.0], 1.0),
        (0.0, [1.6, 0.035], shape::GLOW, [0.8, 0.9, 1.0], 0.6),
        (0.0, [0.7, 0.7], shape::RING, [1.0, 0.8, 0.6], 0.08),
        (0.45, [0.07, 0.07], shape::DISC, [0.6, 1.0, 0.7], 0.25),
        (0.7, [0.16, 0.16], shape::DISC, [0.5, 0.6, 1.0], 0.12),
        (0.95, [0.05, 0.05], shape::DISC, [1.0, 0.7, 0.4], 0.3),
        (1.2, [0.24, 0.24], shape::DISC, [0.7, 0.5, 1.0], 0.08),
        (1.45, [0.1, 0.1], shape::DISC, [1.0, 0.9, 0.5], 0.18),
        (1.75, [0.3, 0.3], shape::RING, [0.5, 0.8, 1.0], 0.1),
        (2.0, [0.13, 0.13], shape::DISC, [1.0, 0.6, 0.6], 0.15),
    ];
    for (offset, size, kind, tint, alpha) in elements {
        let at = centre * (1.0 - offset);
        let half = glam::Vec2::new(size[0] / aspect, size[1]) * 0.5;
        let color = [
            r * tint[0] * strength,
            g * tint[1] * strength,
            b * tint[2] * strength,
            alpha,
        ];
        let corner = |dx: f32, dy: f32, uv: [f32; 2]| FlareVertex {
            position: [at.x + half.x * dx, at.y + half.y * dy, 0.0],
            shape: kind,
            color,
            uv,
            source,
        };
        let [a, b, c, d] = [
            corner(-1.0, -1.0, [0.0, 1.0]),
            corner(1.0, -1.0, [1.0, 1.0]),
            corner(1.0, 1.0, [1.0, 0.0]),
            corner(-1.0, 1.0, [0.0, 0.0]),
        ];
        out.extend_from_slice(&[a, b, c, a, c, d]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flares_fade_off_screen_and_skip_behind_the_camera() {
        let camera = Camera3d {
            eye: [0.0, 0.0, 5.0],
            target: [0.0; 3],
            fov_degrees: 60.0,
            ..Default::default()
        };
        let view_projection = camera.view_projection(1.0).unwrap();
        let eye = Vec3::from_array(camera.eye);
        let mut out = Vec::new();
        let flare = FlareDraw {
            position: [0.0; 3],
            directional: false,
            color: [1.0; 3],
            brightness: 1.0,
        };
        flare_quads(&mut out, &flare, eye, view_projection, 1.0);
        assert_eq!(out.len(), FLARE_ELEMENTS * 6);
        out.clear();
        let behind = FlareDraw {
            position: [0.0, 0.0, 10.0],
            ..flare
        };
        flare_quads(&mut out, &behind, eye, view_projection, 1.0);
        assert!(out.is_empty(), "behind the camera");
        // A sun straight ahead (light travels towards the camera).
        let sun = FlareDraw {
            position: [0.0, 0.0, 1.0],
            directional: true,
            ..flare
        };
        flare_quads(&mut out, &sun, eye, view_projection, 1.0);
        assert_eq!(out[0].source[3], 1.0);
    }

    #[test]
    fn projector_uniforms_know_their_range() {
        let world = Mat4::from_translation(Vec3::new(0.0, 0.0, 5.0));
        let perspective = crate::effects::projector_matrix(world, Some(40.0), 1.0, 1.0, 0.5, 8.0);
        let draw = crate::effects::ProjectorDraw {
            view_projection: perspective.to_cols_array_2d(),
            color: [1.0; 4],
            blend: ProjectorBlend::Additive,
            shape: ProjectorShape::Square,
            falloff: 0.5,
            uv: crate::effects::ProjectorDraw::PLAIN_UV,
        };
        let uniform = projector_uniform(&draw);
        assert!((uniform.range[0] - 0.5).abs() < 1e-3 && (uniform.range[1] - 8.0).abs() < 1e-2);
        assert_eq!(uniform.params, [1.0, 0.5, 1.0, 0.0]);
        let ortho = crate::effects::projector_matrix(world, None, 2.0, 1.0, 0.5, 8.0);
        let uniform = projector_uniform(&crate::effects::ProjectorDraw {
            view_projection: ortho.to_cols_array_2d(),
            ..draw
        });
        assert_eq!(uniform.params[3], 1.0);
    }
}
