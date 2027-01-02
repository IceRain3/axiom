//! Desktop GPU backend. The surface and device are owned by the window host.
pub(crate) mod frames;
pub(crate) mod surface;

pub use self::frames::{ScreenTimes, Wake};
use self::surface::GpuSurface;
pub use self::surface::{keep_shaders, shader_counts, GpuContext};
use crate::{Frame, Instance};
use axiom_core::{Error, Result};
use axiom_runtime::MAX_ENTITIES;
use std::sync::Arc;
use winit::window::Window;

pub struct Renderer {
    gpu: GpuSurface,
    pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
}

impl Renderer {
    pub async fn new(window: Arc<Window>) -> Result<Self> {
        let gpu = GpuSurface::new(window).await?;
        let device = &gpu.device;
        let config = &gpu.config;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Axiom sprite shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sprite.wgsl").into()),
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];
        let layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Axiom sprite pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[layout],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom instance buffer"),
            size: (MAX_ENTITIES * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            gpu,
            pipeline,
            instances,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.gpu.adapter_name
    }

    pub fn size(&self) -> [u32; 2] {
        [self.gpu.config.width, self.gpu.config.height]
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.gpu.resize(width, height);
    }

    /// Return true if a frame was presented, false if the surface was unavailable.
    pub fn render(&mut self, frame: &Frame) -> Result<bool> {
        if frame.instances.len() > MAX_ENTITIES {
            return Err(Error("render instance limit exceeded".into()));
        }
        let Some(output) = self.gpu.acquire()? else {
            return Ok(false);
        };
        let view = output.texture.create_view(&Default::default());
        if !frame.instances.is_empty() {
            self.gpu
                .queue
                .write_buffer(&self.instances, 0, bytemuck::cast_slice(&frame.instances));
        }
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Axiom frame"),
            });
        {
            let [r, g, b, a] = frame.background.map(f64::from);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Axiom 2D pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if !frame.instances.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, self.instances.slice(..));
                pass.draw(0..6, 0..frame.instances.len() as u32);
            }
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        output.present();
        Ok(true)
    }
}

/// Minimal native window presentation using the shared GPU surface lifecycle.
/// UI providers can draw without constructing the 3D renderer, scene, shadow
/// maps or instance buffers. The caller owns its pipelines and UI state.
pub struct WindowSurface {
    gpu: GpuSurface,
}

impl WindowSurface {
    pub async fn new(window: Arc<Window>) -> Result<Self> {
        Ok(Self {
            gpu: GpuSurface::new(window).await?,
        })
    }

    /// A surface for another window on the same device, so textures
    /// rendered with `context` can be shown in it.
    pub fn shared(context: &GpuContext, window: Arc<Window>) -> Result<Self> {
        Ok(Self {
            gpu: GpuSurface::shared(context, window)?,
        })
    }

    pub fn context(&self) -> &GpuContext {
        &self.gpu.context
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }
    pub fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }
    pub fn format(&self) -> wgpu::TextureFormat {
        self.gpu.config.format
    }
    pub fn size(&self) -> [u32; 2] {
        [self.gpu.config.width, self.gpu.config.height]
    }
    pub fn resize(&mut self, width: u32, height: u32) {
        self.gpu.resize(width, height);
    }

    /// [`Self::paint`], with how long the window waited for a frame.
    pub fn paint_timed(
        &mut self,
        paint: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
        ) -> Result<()>,
    ) -> Result<(bool, std::time::Duration)> {
        let start = std::time::Instant::now();
        let mut waited = None;
        let painted = self.paint(|device, queue, encoder, view| {
            waited = Some(start.elapsed());
            paint(device, queue, encoder, view)
        })?;
        Ok((painted, waited.unwrap_or_else(|| start.elapsed())))
    }

    /// Acquire before invoking paint, so skipped surface frames never consume
    /// the provider's texture updates. Present only after successful encoding.
    pub fn paint(
        &mut self,
        paint: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
        ) -> Result<()>,
    ) -> Result<bool> {
        let Some(output) = self.gpu.acquire()? else {
            return Ok(false);
        };
        let view = output.texture.create_view(&Default::default());
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Axiom window UI"),
            });
        if let Err(error) = paint(&self.gpu.device, &self.gpu.queue, &mut encoder, &view) {
            drop((encoder, view));
            self.gpu.give_back(output);
            return Err(error);
        }
        self.gpu.queue.submit(Some(encoder.finish()));
        output.present();
        Ok(true)
    }
}
