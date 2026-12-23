use axiom_core::{Error, Result};
use std::sync::Arc;
use winit::window::Window;

/// One GPU device shared by several windows and offscreen views. Textures
/// rendered with it can be shown in any window whose surface uses it.
#[derive(Clone)]
pub struct GpuContext {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
}

/// The graphics APIs to try, best first. Vulkan windows on Windows show
/// their frames in bursts (three at once, then a pause of 40 ms), and those
/// of Direct3D 12 evenly, so Vulkan is only the reserve there. The variable
/// `WGPU_BACKEND` (`dx12`, `vulkan`, `gl`, `metal`) names one instead.
fn backend_order(named: Option<wgpu::Backends>, windows: bool) -> Vec<wgpu::Backends> {
    match named {
        Some(named) => vec![named],
        None if windows => vec![wgpu::Backends::DX12, wgpu::Backends::all()],
        None => vec![wgpu::Backends::all()],
    }
}

/// Wait for the screen: every device has this mode.
const VSYNC: wgpu::PresentMode = wgpu::PresentMode::Fifo;

/// Present without waiting, when the surface can.
fn fast_present(modes: &[wgpu::PresentMode]) -> Option<wgpu::PresentMode> {
    [wgpu::PresentMode::Immediate, wgpu::PresentMode::Mailbox]
        .into_iter()
        .find(|mode| modes.contains(mode))
}

impl GpuContext {
    /// A device without any window, for offscreen rendering and tests.
    pub async fn headless() -> Result<Self> {
        Ok(Self::open(None).await?.0)
    }

    /// The pixels of a texture that was drawn into (it needs `COPY_SRC` and
    /// four bytes a pixel), row after row. Waits for the graphics card.
    pub fn read_pixels(&self, texture: &wgpu::Texture) -> Vec<u8> {
        let (width, height) = (texture.width(), texture.height());
        let row = (width * 4).next_multiple_of(256);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Axiom read back"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::Maintain::Wait);
        let bytes = buffer.slice(..).get_mapped_range();
        let rows = bytes.chunks_exact(row as usize);
        rows.flat_map(|line| &line[..width as usize * 4])
            .copied()
            .collect()
    }

    /// A device of the first graphics API that works, with a surface for
    /// `window`. A processor drawing in place of a video card is taken only
    /// when no API has a real one.
    async fn open(window: Option<&Arc<Window>>) -> Result<(Self, Option<wgpu::Surface<'static>>)> {
        let mut software = None;
        let mut failure = Error("no compatible GPU adapter".into());
        for backends in backend_order(wgpu::Backends::from_env(), cfg!(windows)) {
            match Self::open_with(backends, window).await {
                Ok(opened) if opened.0.is_software() => {
                    software.get_or_insert(opened);
                }
                Ok(opened) => return Ok(opened),
                Err(error) => failure = error,
            }
        }
        software.ok_or(failure)
    }

    async fn open_with(
        backends: wgpu::Backends,
        window: Option<&Arc<Window>>,
    ) -> Result<(Self, Option<wgpu::Surface<'static>>)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });
        let surface = window
            .map(|window| instance.create_surface(window.clone()))
            .transpose()
            .map_err(|error| Error(error.to_string()))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| Error("no compatible GPU adapter".into()))?;
        // Timings of the GPU, when a window's device has them.
        let required_features = match window {
            Some(_) => adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            None => wgpu::Features::empty(),
        };
        let descriptor = wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor, None)
            .await
            .map_err(|error| Error(error.to_string()))?;
        let context = Self {
            instance,
            adapter,
            device,
            queue,
        };
        Ok((context, surface))
    }

    fn is_software(&self) -> bool {
        self.adapter.get_info().device_type == wgpu::DeviceType::Cpu
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn adapter_name(&self) -> String {
        self.adapter.get_info().name
    }
}

/// Shared desktop surface/device lifecycle for all render backends. A
/// headless instance has no surface and only renders offscreen.
pub(crate) struct GpuSurface {
    pub(crate) context: GpuContext,
    pub(crate) surface: Option<wgpu::Surface<'static>>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) suspended: bool,
    pub(crate) adapter_name: String,
    fast_present: Option<wgpu::PresentMode>,
}

impl GpuSurface {
    pub(crate) async fn new(window: Arc<Window>) -> Result<Self> {
        let (context, surface) = GpuContext::open(Some(&window)).await?;
        let surface = surface.ok_or_else(|| Error("no surface for the window".into()))?;
        Self::with_surface(&context, surface, window)
    }

    /// A new window surface on an existing device.
    pub(crate) fn shared(context: &GpuContext, window: Arc<Window>) -> Result<Self> {
        let surface = context
            .instance
            .create_surface(window.clone())
            .map_err(|error| Error(error.to_string()))?;
        Self::with_surface(context, surface, window)
    }

    fn with_surface(
        context: &GpuContext,
        surface: wgpu::Surface<'static>,
        window: Arc<Window>,
    ) -> Result<Self> {
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&context.adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| Error("surface has no compatible configuration".into()))?;
        // The first mode a device names may draw frames nobody sees.
        config.present_mode = VSYNC;
        let capabilities = surface.get_capabilities(&context.adapter);
        let fast_present = fast_present(&capabilities.present_modes);
        surface.configure(&context.device, &config);
        Ok(Self {
            context: context.clone(),
            surface: Some(surface),
            device: context.device.clone(),
            queue: context.queue.clone(),
            config,
            suspended: size.width == 0 || size.height == 0,
            adapter_name: context.adapter_name(),
            fast_present,
        })
    }

    /// No window: render targets only, in `format`.
    pub(crate) fn headless(context: &GpuContext, format: wgpu::TextureFormat) -> Self {
        Self {
            context: context.clone(),
            surface: None,
            device: context.device.clone(),
            queue: context.queue.clone(),
            config: wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: 1,
                height: 1,
                present_mode: VSYNC,
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: Vec::new(),
            },
            suspended: false,
            adapter_name: context.adapter_name(),
            fast_present: None,
        }
    }

    pub(crate) fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled {
            VSYNC
        } else {
            self.fast_present.unwrap_or(VSYNC)
        };
        if mode != self.config.present_mode {
            self.config.present_mode = mode;
            if let (false, Some(surface)) = (self.suspended, &self.surface) {
                surface.configure(&self.device, &self.config);
            }
        }
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        self.suspended = width == 0 || height == 0;
        if !self.suspended {
            self.config.width = width;
            self.config.height = height;
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
        }
    }

    pub(crate) fn acquire(&self) -> Result<Option<wgpu::SurfaceTexture>> {
        let Some(surface) = &self.surface else {
            return Ok(None);
        };
        if self.suspended {
            return Ok(None);
        }
        match surface.get_current_texture() {
            Ok(output) => Ok(Some(output)),
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                surface.configure(&self.device, &self.config);
                Ok(None)
            }
            Err(wgpu::SurfaceError::Timeout) => Ok(None),
            Err(error) => Err(Error(error.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{Backends, PresentMode};

    #[test]
    fn windows_shows_frames_through_direct3d_and_keeps_a_reserve() {
        let order = backend_order(None, true);
        assert_eq!(order[0], Backends::DX12);
        assert!(order[1].contains(Backends::VULKAN));
        assert_eq!(backend_order(None, false), [Backends::all()]);
        // A named API is the only one.
        assert_eq!(
            backend_order(Some(Backends::VULKAN), true),
            [Backends::VULKAN]
        );
    }

    #[test]
    fn frames_wait_for_the_screen_unless_asked_not_to() {
        assert_eq!(VSYNC, PresentMode::Fifo);
        let direct3d = [PresentMode::Mailbox, PresentMode::Fifo];
        assert_eq!(fast_present(&direct3d), Some(PresentMode::Mailbox));
        let tearing = [PresentMode::Mailbox, PresentMode::Immediate];
        assert_eq!(fast_present(&tearing), Some(PresentMode::Immediate));
        assert_eq!(fast_present(&[PresentMode::Fifo]), None);
    }
}
