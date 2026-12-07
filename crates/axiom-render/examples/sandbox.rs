use axiom_core::{Engine, Error, Result};
use axiom_render::{gpu::Renderer, Frame, RenderPlugin, RenderSettings};
use axiom_runtime::{RuntimePlugin, World, FIXED_DT};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct Sandbox {
    engine: Engine,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    frame: Frame,
    last: Instant,
    accumulator: f64,
    paused: bool,
    wraps: Vec<(u32, [f64; 2])>,
    error: Option<Error>,
    frames: u32,
    stats_at: Instant,
}

impl Sandbox {
    fn new() -> Result<Self> {
        let mut engine = Engine::new();
        engine.add(RuntimePlugin)?.add(RenderPlugin)?;
        let world = engine.services_mut().get_mut::<World>().unwrap();
        for index in 0..2500 {
            let angle = f64::from(index) * 2.399963229728653;
            let radius = 8.0 * (f64::from(index) / 2500.0).sqrt();
            let position = [radius * angle.cos(), radius * angle.sin()];
            let velocity = [-angle.sin() * 2.0, angle.cos() * 2.0];
            world.spawn(format!("Particle {index}"), position, velocity)?;
        }
        let now = Instant::now();
        Ok(Self {
            engine,
            window: None,
            renderer: None,
            frame: Frame::default(),
            last: now,
            accumulator: 0.0,
            paused: false,
            wraps: Vec::new(),
            error: None,
            frames: 0,
            stats_at: now,
        })
    }

    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = self.renderer.as_mut() else {
            return Ok(());
        };
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        if !self.paused {
            self.accumulator += elapsed;
            let world = self.engine.services_mut().get_mut::<World>().unwrap();
            while self.accumulator >= FIXED_DT {
                world.step(1)?;
                self.accumulator -= FIXED_DT;
                self.wraps.clear();
                for entity in world.entities() {
                    let [x, y] = entity.position;
                    if x.abs() > 16.0 || y.abs() > 9.0 {
                        self.wraps.push((
                            entity.id,
                            [
                                (x + 16.0).rem_euclid(32.0) - 16.0,
                                (y + 9.0).rem_euclid(18.0) - 9.0,
                            ],
                        ));
                    }
                }
                for &(id, position) in &self.wraps {
                    world.set_position(id, position)?;
                }
            }
        }
        let services = self.engine.services();
        let world = services.get::<World>().unwrap();
        let settings = services.get::<RenderSettings>().unwrap();
        let [width, height] = renderer.size();
        self.frame.extract(world, settings, width, height)?;
        if renderer.render(&self.frame)? {
            self.frames += 1;
        }
        let interval = now.duration_since(self.stats_at).as_secs_f64();
        if interval >= 0.5 {
            if let Some(window) = &self.window {
                window.set_title(&format!(
                    "AXIOM | {:.0} FPS | {} visible / {} | tick {} | Space: pause, arrows: pan, +/-: zoom",
                    f64::from(self.frames) / interval,
                    self.frame.instances.len(),
                    world.entities().len(),
                    world.tick()
                ));
            }
            self.frames = 0;
            self.stats_at = now;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode) {
        let settings = self
            .engine
            .services_mut()
            .get_mut::<RenderSettings>()
            .unwrap();
        let delta = settings.vertical_span * 0.05;
        match key {
            KeyCode::Space => {
                self.paused = !self.paused;
                self.accumulator = 0.0;
            }
            KeyCode::ArrowLeft => settings.center[0] -= delta,
            KeyCode::ArrowRight => settings.center[0] += delta,
            KeyCode::ArrowUp => settings.center[1] += delta,
            KeyCode::ArrowDown => settings.center[1] -= delta,
            KeyCode::Equal | KeyCode::NumpadAdd => {
                settings.vertical_span = (settings.vertical_span * 0.85).max(0.05);
            }
            KeyCode::Minus | KeyCode::NumpadSubtract => {
                settings.vertical_span = (settings.vertical_span / 0.85).min(1e5);
            }
            KeyCode::Home => *settings = RenderSettings::default(),
            _ => {}
        }
        settings.center = settings.center.map(|v| v.clamp(-1e9, 1e9));
    }
}

impl ApplicationHandler for Sandbox {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("AXIOM | Rendering sandbox")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let result = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|error| Error(error.to_string()))
            .and_then(|window| {
                let renderer = pollster::block_on(Renderer::new(window.clone()))?;
                Ok((window, renderer))
            });
        match result {
            Ok((window, renderer)) => {
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.last = Instant::now();
                self.stats_at = self.last;
                window.request_redraw();
                self.window = Some(window);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.window.as_ref().map(|window| window.id()) != Some(window_id) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    if key == KeyCode::Escape {
                        event_loop.exit();
                    } else if key != KeyCode::Space || !event.repeat {
                        self.key(key);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error);
                    event_loop.exit();
                } else if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut sandbox = Sandbox::new()?;
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
