use axiom_core::{Error, Result};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{Camera3d, Frame3d, Instance3d},
};
use glam::{Mat4, Vec3};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct Sandbox {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    frame: Frame3d,
    count: usize,
    culling: bool,
    angle: f32,
    distance: f32,
    stats_at: Instant,
    frames: u32,
    error: Option<Error>,
}

impl Sandbox {
    fn new() -> Self {
        let mut result = Self {
            window: None,
            renderer: None,
            frame: Frame3d::default(),
            count: 1000,
            culling: true,
            angle: 0.7,
            distance: 45.0,
            stats_at: Instant::now(),
            frames: 0,
            error: None,
        };
        result.populate(1000);
        result
    }

    fn populate(&mut self, count: usize) {
        self.count = count;
        self.frame.instances.clear();
        let side = (count as f32).sqrt().ceil() as usize;
        for i in 0..count {
            let x = (i % side) as f32 - side as f32 * 0.5;
            let z = (i / side) as f32 - side as f32 * 0.5;
            let h = 0.4 + (i % 7) as f32 * 0.15;
            let model = Mat4::from_scale_rotation_translation(
                Vec3::new(0.8, h, 0.8),
                glam::Quat::IDENTITY,
                Vec3::new(x, h * 0.5, z),
            );
            self.frame.instances.push(Instance3d {
                model: model.to_cols_array_2d(),
                color: if i % 2 == 0 {
                    [0.08, 0.6, 0.8, 1.0]
                } else {
                    [0.8, 0.32, 0.1, 1.0]
                },
            });
        }
        self.stats_at = Instant::now();
        self.frames = 0;
    }

    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        renderer.set_culling(self.culling);
        let camera = Camera3d {
            eye: [
                self.angle.cos() * self.distance,
                self.distance * 0.53,
                self.angle.sin() * self.distance,
            ],
            ..Camera3d::default()
        };
        if renderer.render(&self.frame, &camera)? {
            self.frames += 1;
        }
        let interval = self.stats_at.elapsed().as_secs_f64();
        if interval >= 1.0 {
            let stats = renderer.stats();
            let gpu = stats
                .gpu_pass_ms
                .map_or("n/a".into(), |ms| format!("{ms:.3}"));
            let title = format!(
                "AXIOM | {} | {:.0} FPS | {}/{} visible | cull {:.3} ms | GPU {} ms | 1/2/3 count, C toggle",
                if self.culling { "CULL ON" } else { "CULL OFF" },
                f64::from(self.frames) / interval,
                stats.visible, stats.submitted, stats.cull_ms, gpu
            );
            if let Some(window) = &self.window {
                window.set_title(&title);
            }
            println!("count={},culling={},fps={:.1},visible={},draws={},upload_bytes={},acquire_ms={:.4},cull_pack_ms={:.4},encode_submit_ms={:.4},gpu_opaque_ms={}",
                self.count, self.culling, f64::from(self.frames) / interval, stats.visible, stats.draw_calls,
                stats.uploaded_bytes, stats.acquire_ms, stats.cull_ms, stats.encode_submit_ms, gpu);
            self.stats_at = Instant::now();
            self.frames = 0;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Digit1 => self.populate(1000),
            KeyCode::Digit2 => self.populate(10_000),
            KeyCode::Digit3 => self.populate(100_000),
            KeyCode::KeyC => {
                self.culling = !self.culling;
                self.stats_at = Instant::now();
                self.frames = 0;
            }
            KeyCode::ArrowLeft => self.angle -= 0.12,
            KeyCode::ArrowRight => self.angle += 0.12,
            KeyCode::ArrowUp => self.distance = (self.distance * 0.9).max(4.0),
            KeyCode::ArrowDown => self.distance = (self.distance / 0.9).min(500.0),
            KeyCode::Home => {
                self.angle = 0.7;
                self.distance = 45.0;
            }
            _ => {}
        }
    }
}

impl ApplicationHandler for Sandbox {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("AXIOM | Stress 3D")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let result = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|error| Error(error.to_string()))
            .and_then(|window| {
                let renderer = pollster::block_on(Renderer3d::new(window.clone()))?;
                Ok((window, renderer))
            });
        match result {
            Ok((window, renderer)) => {
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.stats_at = Instant::now();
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
                    } else if !event.repeat {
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
    let mut sandbox = Sandbox::new();
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
