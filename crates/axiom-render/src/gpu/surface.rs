use axiom_core::{Error, Result};
use std::sync::Arc;
use winit::window::Window;

/// Shared desktop surface/device lifecycle for all render backends.
pub(crate) struct GpuSurface {
    pub(crate) surface: wgpu::Surface<'static>,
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
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window)
            .map_err(|error| Error(error.to_string()))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .ok_or_else(|| Error("no compatible GPU adapter".into()))?;
        let adapter_name = adapter.get_info().name;
        let required_features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let descriptor = wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor, None)
            .await
            .map_err(|error| Error(error.to_string()))?;
        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| Error("surface has no compatible configuration".into()))?;
        let default_present = config.present_mode;
        let capabilities = surface.get_capabilities(&adapter);
        let fast_present = [wgpu::PresentMode::Immediate, wgpu::PresentMode::Mailbox]
            .into_iter()
            .find(|mode| capabilities.present_modes.contains(mode));
        surface.configure(&device, &config);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            suspended: size.width == 0 || size.height == 0,
            adapter_name,
            default_present,
            fast_present,
        })
    }

    pub(crate) fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled {
            self.default_present
        } else {
            self.fast_present.unwrap_or(self.default_present)
        };
        if mode != self.config.present_mode {
            self.config.present_mode = mode;
            if !self.suspended {
                self.surface.configure(&self.device, &self.config);
            }
        }
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        self.suspended = width == 0 || height == 0;
        if !self.suspended {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub(crate) fn acquire(&self) -> Result<Option<wgpu::SurfaceTexture>> {
        if self.suspended {
            return Ok(None);
        }
        match self.surface.get_current_texture() {
            Ok(output) => Ok(Some(output)),
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                Ok(None)
            }
            Err(wgpu::SurfaceError::Timeout) => Ok(None),
            Err(error) => Err(Error(error.to_string())),
        }
    }
}
