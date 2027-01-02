use super::frames::{Display, Frames, ScreenTimes, Wake};
use axiom_core::{Error, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::window::Window;

/// One GPU device shared by several windows and offscreen views. Textures
/// rendered with it can be shown in any window whose surface uses it.
#[derive(Clone)]
pub struct GpuContext {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    /// What was done otherwise than asked, for the console.
    notes: Arc<std::sync::Mutex<Vec<String>>>,
    /// Longest side of a picture the graphics card takes.
    side: u32,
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

/// Keep compiled shaders in files: look for them in these folders, and put
/// new ones into the last. Only Direct3D needs it; others keep their own.
/// Call it before the first renderer is made.
pub fn keep_shaders(read: Vec<std::path::PathBuf>, write: Option<std::path::PathBuf>) {
    wgpu::hal::shader_store::keep_in(read, write);
}

/// How many shaders came from such files, and how many were compiled, since
/// the program began.
pub fn shader_counts() -> (usize, usize) {
    wgpu::hal::shader_store::counts()
}

/// What the graphics API complains of. Direct3D may end the program right
/// after it, and with that what the test had to say.
#[cfg(test)]
mod errors {
    use std::io::Write;

    struct Tell;

    impl log::Log for Tell {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= log::Level::Error
        }

        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                let thread = std::thread::current();
                let name = thread.name().unwrap_or("?");
                // Not `eprintln`, which a test keeps to itself.
                let line = format!("[{name}] {}: {}\n", record.target(), record.args());
                let _ = std::io::stderr().write_all(line.as_bytes());
            }
        }

        fn flush(&self) {}
    }

    pub fn tell() {
        if log::set_logger(&Tell).is_ok() {
            log::set_max_level(log::LevelFilter::Error);
        }
    }
}

impl GpuContext {
    /// A device without any window, for offscreen rendering and tests.
    pub async fn headless() -> Result<Self> {
        #[cfg(test)]
        errors::tell();
        Ok(Self::open(None, wgpu::Backends::empty()).await?.0)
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
    /// Those in `without` are not tried.
    async fn open(
        window: Option<&Arc<Window>>,
        without: wgpu::Backends,
    ) -> Result<(Self, Option<wgpu::Surface<'static>>)> {
        let mut software = None;
        let mut failure = Error("no compatible GPU adapter".into());
        for backends in backend_order(wgpu::Backends::from_env(), cfg!(windows)) {
            let backends = backends - without;
            if backends.is_empty() {
                continue;
            }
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
        // Other numbers of samples than the four every card has, and packed
        // pictures.
        let formats = wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
            | wgpu::Features::TEXTURE_COMPRESSION_BC;
        let required_features = required_features | adapter.features() & formats;
        // Pictures as large as this card takes them, not as every one does.
        let side = adapter.limits().max_texture_dimension_2d;
        let usual = wgpu::Limits::default();
        let descriptor = wgpu::DeviceDescriptor {
            required_features,
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: side.max(usual.max_texture_dimension_2d),
                ..usual
            },
            ..Default::default()
        };
        let (device, queue) = adapter
            .request_device(&descriptor, None)
            .await
            .map_err(|error| Error(error.to_string()))?;
        #[cfg(feature = "gpu")]
        device.on_uncaptured_error(Box::new(crate::gpu3d::uncaptured));
        let context = Self {
            instance,
            adapter,
            device,
            queue,
            notes: Default::default(),
            side,
        };
        Ok((context, surface))
    }

    pub(crate) fn is_software(&self) -> bool {
        self.adapter.get_info().device_type == wgpu::DeviceType::Cpu
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Whether pictures may be sampled at flat angles.
    pub(crate) fn has_anisotropy(&self) -> bool {
        let able = self.adapter.get_downlevel_capabilities().flags;
        able.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING)
    }

    /// Pixels on a side of the largest picture it takes.
    pub(crate) fn side(&self) -> u32 {
        self.side
    }

    /// Whether it takes pictures in blocks (BC).
    pub(crate) fn takes_packed(&self) -> bool {
        let features = self.device.features();
        features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    }

    /// A picture was made smaller than it is.
    pub(crate) fn note_smaller(&self, from: [u32; 2], to: [u32; 2]) {
        let mut notes = self.notes.lock().unwrap_or_else(|held| held.into_inner());
        notes.push(format!(
            "a picture of {} × {} pixels is drawn at {} × {}: this graphics card takes at most {} on a side",
            from[0], from[1], to[0], to[1], self.side
        ));
    }

    /// Whether compute shaders may write what others draw.
    pub(crate) fn can_compute(&self) -> bool {
        let able = self.adapter.get_downlevel_capabilities().flags;
        able.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
    }

    /// A picture as the graphics card takes it: smaller, with a note, when it
    /// is too large for it.
    pub(crate) fn fit<'a>(
        &self,
        texture: &'a axiom_assets::Texture,
    ) -> std::borrow::Cow<'a, axiom_assets::Texture> {
        let fitted = texture.fitted(self.side);
        if let std::borrow::Cow::Owned(small) = &fitted {
            let [from, to] = [texture, small].map(|own| [own.width, own.height]);
            self.note_smaller(from, to);
        }
        fitted
    }

    pub(crate) fn take_notes(&self) -> Vec<String> {
        let mut notes = self.notes.lock().unwrap_or_else(|held| held.into_inner());
        std::mem::take(&mut notes)
    }

    #[cfg(test)]
    pub(crate) fn set_side(&mut self, side: u32) {
        self.side = side;
    }

    /// The graphics API in use, as [`wgpu::Backends`] name it.
    pub fn backend(&self) -> wgpu::Backends {
        self.adapter.get_info().backend.into()
    }

    pub fn adapter_name(&self) -> String {
        self.adapter.get_info().name
    }
}

/// The surface of a window, on the thread that waits for it.
pub(crate) struct WindowScreen {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    /// wgpu shows a picture by the queue and does not keep it: when a game
    /// ends, this thread is the last to use it.
    _queue: wgpu::Queue,
    configured: wgpu::SurfaceConfiguration,
    counts: bool,
}

/// Give a picture back that was not drawn into. wgpu lets go of it by
/// itself, but on Direct3D 12 the wait for it has used up a signal that only
/// showing a picture brings back: without one the next wait takes a second.
/// What it shows is what the buffer held before. Vulkan must not be shown a
/// picture that nothing was drawn into, and does not need it.
fn let_go(picture: wgpu::SurfaceTexture, counts: bool) {
    if counts {
        picture.present();
    }
}

impl Display for WindowScreen {
    type Settings = wgpu::SurfaceConfiguration;
    type Picture = wgpu::SurfaceTexture;

    fn next(&mut self, wanted: &wgpu::SurfaceConfiguration) -> Result<Option<Self::Picture>> {
        if self.configured != *wanted {
            self.surface.configure(&self.device, wanted);
            self.configured = wanted.clone();
        }
        next_picture(&self.surface, &self.device, &self.configured)
    }

    fn show(&mut self, picture: Self::Picture) {
        picture.present();
    }

    fn let_go(&mut self, picture: Self::Picture) {
        let_go(picture, self.counts);
    }
}

fn next_picture(
    surface: &wgpu::Surface<'static>,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) -> Result<Option<wgpu::SurfaceTexture>> {
    match surface.get_current_texture() {
        Ok(output) => Ok(Some(output)),
        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
            surface.configure(device, config);
            Ok(None)
        }
        Err(wgpu::SurfaceError::Timeout) => Ok(None),
        Err(error) => Err(Error(error.to_string())),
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
    /// The surface on a thread of its own, after [`Self::wait_apart`].
    frames: Option<Frames<WindowScreen>>,
    wake: Option<Wake>,
}

impl GpuSurface {
    pub(crate) async fn new(window: Arc<Window>) -> Result<Self> {
        Self::new_without(window, wgpu::Backends::empty()).await
    }

    pub(crate) async fn new_without(window: Arc<Window>, without: wgpu::Backends) -> Result<Self> {
        let (context, surface) = GpuContext::open(Some(&window), without).await?;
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
        // Reflections look into the last picture.
        config.usage |= capabilities.usages & wgpu::TextureUsages::COPY_SRC;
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
            frames: None,
            wake: None,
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
            frames: None,
            wake: None,
        }
    }

    pub(crate) fn set_vsync(&mut self, enabled: bool) {
        let mode = if enabled {
            VSYNC
        } else {
            self.fast_present.unwrap_or(VSYNC)
        };
        // The thread that waits for the screen takes the change up itself.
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

    /// From now on a thread waits for the screen: pictures are asked for
    /// ([`Self::ask_frame`]), `wake` is called when one is there, and
    /// [`Self::acquire`] gives it or nothing. No more than one frame waits
    /// to be shown.
    pub(crate) fn wait_apart(&mut self, wake: Wake) -> Result<()> {
        let Some(surface) = self.surface.take() else {
            return Err(Error("there is no window to wait for".into()));
        };
        let configured = self.config.clone();
        self.config.desired_maximum_frame_latency = 1;
        let screen = WindowScreen {
            surface,
            device: self.device.clone(),
            _queue: self.queue.clone(),
            configured,
            counts: self.counts(),
        };
        self.frames = Some(Frames::start(screen, wake.clone())?);
        self.wake = Some(wake);
        Ok(())
    }

    pub(crate) fn ask_frame(&mut self, from: Instant) -> Result<()> {
        match &mut self.frames {
            Some(frames) if !self.suspended => frames.ask(&self.config, from),
            _ => Ok(()),
        }
    }

    pub(crate) fn frame_ready(&mut self) -> Result<bool> {
        match &mut self.frames {
            Some(frames) if self.suspended => {
                frames.let_go();
                Ok(false)
            }
            Some(frames) => frames.ready(&self.config),
            None => Ok(!self.suspended && self.surface.is_some()),
        }
    }

    pub(crate) fn drop_frame(&mut self) {
        if let Some(frames) = &mut self.frames {
            frames.let_go();
        }
    }

    /// Whether the screen counts the pictures it hands out.
    fn counts(&self) -> bool {
        self.context.backend() == wgpu::Backends::DX12
    }

    /// Give back a picture whose drawing failed.
    pub(crate) fn give_back(&mut self, picture: wgpu::SurfaceTexture) {
        let counts = self.counts();
        match &mut self.frames {
            Some(frames) => frames.give_back(picture),
            None => let_go(picture, counts),
        }
    }

    pub(crate) fn frame_waits(&self, now: Instant) -> Option<Duration> {
        self.frames.as_ref()?.waits(now)
    }

    pub(crate) fn screen_times(&self) -> ScreenTimes {
        self.frames.as_ref().map(Frames::times).unwrap_or_default()
    }

    /// Begin again with the window. False while the old surface is still
    /// waited for: a window has one at a time.
    pub(crate) fn reopen(&mut self, window: &Arc<Window>) -> Result<bool> {
        if self.frames.as_mut().is_some_and(|frames| !frames.close()) {
            return Ok(false);
        }
        self.frames = None;
        let surface = self.context.instance.create_surface(window.clone());
        let surface = surface.map_err(|error| Error(error.to_string()))?;
        surface.configure(&self.device, &self.config);
        self.surface = Some(surface);
        if let Some(wake) = self.wake.take() {
            self.wait_apart(wake)?;
        }
        Ok(true)
    }

    /// Show a picture that was drawn into.
    pub(crate) fn present(&mut self, picture: wgpu::SurfaceTexture) -> Result<()> {
        match &mut self.frames {
            Some(frames) => frames.show(picture),
            None => {
                picture.present();
                Ok(())
            }
        }
    }

    pub(crate) fn acquire(&mut self) -> Result<Option<wgpu::SurfaceTexture>> {
        if self.frames.is_some() {
            let ready = self.frame_ready()?;
            let held = self.frames.as_mut().and_then(Frames::take);
            return Ok(held.filter(|_| ready));
        }
        let Some(surface) = &self.surface else {
            return Ok(None);
        };
        if self.suspended {
            return Ok(None);
        }
        next_picture(surface, &self.device, &self.config)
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
