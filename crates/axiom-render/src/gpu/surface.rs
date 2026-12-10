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

impl GpuContext {
    /// A device without any window, for offscreen rendering and tests.
    pub async fn headless() -> Result<Self> {
        let instance = wgpu::Instance::default();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| Error("no GPU adapter".into()))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .map_err(|error| Error(error.to_string()))?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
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
    default_present: wgpu::PresentMode,
    fast_present: Option<wgpu::PresentMode>,
}

impl GpuSurface {
    pub(crate) async fn new(window: Arc<Window>) -> Result<Self> {
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| Error(error.to_string()))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| Error("no compatible GPU adapter".into()))?;
        let required_features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let descriptor = wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor, None)
            .await
            .map_err(|error| Error(error.to_string()))?;
        let context = GpuContext {
            instance,
            adapter,
            device,
            queue,
        };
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
        let config = surface
            .get_default_config(&context.adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| Error("surface has no compatible configuration".into()))?;
        let default_present = config.present_mode;
        let capabilities = surface.get_capabilities(&context.adapter);
        let fast_present = [wgpu::PresentMode::Immediate, wgpu::PresentMode::Mailbox]
            .into_iter()
            .find(|mode| capabilities.present_modes.contains(mode));
        surface.configure(&context.device, &config);
        Ok(Self {
            context: context.clone(),
            surface: Some(surface),
            device: context.device.clone(),
            queue: context.queue.clone(),
            config,
            suspended: size.width == 0 || size.height == 0,
            adapter_name: context.adapter_name(),
            default_present,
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
                present_mode: wgpu::PresentMode::Fifo,
                desired_maximum_frame_latency: 2,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: Vec::new(),
            },
            suspended: false,
            adapter_name: context.adapter_name(),
            default_present: wgpu::PresentMode::Fifo,
            fast_present: None,
        }
    }

    pub(crate) fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled {
            self.default_present
        } else {
            self.fast_present.unwrap_or(self.default_present)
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
