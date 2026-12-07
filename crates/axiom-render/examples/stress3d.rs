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
    cpu_sums: [f64; 4],
    vsync: bool,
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
            cpu_sums: [0.0; 4],
            vsync: true,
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
        self.reset_stats();
    }

    fn reset_stats(&mut self) {
        self.stats_at = Instant::now();
        self.frames = 0;
        self.cpu_sums = [0.0; 4];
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
        let start = Instant::now();
        if renderer.render(&self.frame, &camera)? {
            self.frames += 1;
            let stats = renderer.stats();
            for (sum, sample) in self.cpu_sums.iter_mut().zip([
                stats.acquire_ms,
                stats.cull_ms,
                stats.encode_submit_ms,
                start.elapsed().as_secs_f64() * 1000.0,
            ]) {
                *sum += sample;
            }
        }
        let interval = self.stats_at.elapsed().as_secs_f64();
        if interval >= 1.0 && self.frames > 0 {
            let stats = renderer.stats();
            let means = self.cpu_sums.map(|sum| sum / f64::from(self.frames));
            let present = renderer.present_mode();
            let gpu = stats
                .gpu_pass_ms
                .map_or("n/a".into(), |ms| format!("{ms:.3}"));
            let title = format!(
                "AXIOM | {} | {:?} | {:.0} FPS | {}/{} visible | cull {:.3} ms | GPU {} ms | 1/2/3 count, C/V toggle",
                if self.culling { "CULL ON" } else { "CULL OFF" },
                present,
                f64::from(self.frames) / interval,
                stats.visible, stats.submitted, means[1], gpu
            );
            if let Some(window) = &self.window {
                window.set_title(&title);
            }
            println!("count={},culling={},present={:?},frames={},fps={:.1},visible={},draws={},upload_bytes={},mean_acquire_ms={:.4},mean_cull_pack_ms={:.4},mean_encode_submit_ms={:.4},mean_render_call_ms={:.4},gpu_opaque_latest_ms={}",
                self.count, self.culling, present, self.frames, f64::from(self.frames) / interval, stats.visible, stats.draw_calls,
                stats.uploaded_bytes, means[0], means[1], means[2], means[3], gpu);
            self.reset_stats();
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
                self.reset_stats();
            }
            KeyCode::KeyV => {
                self.vsync = !self.vsync;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_vsync(self.vsync);
                    eprintln!("Present mode: {:?}", renderer.present_mode());
                }
                self.reset_stats();
            }
            KeyCode::ArrowLeft => {
                self.angle -= 0.12;
                self.reset_stats();
            }
            KeyCode::ArrowRight => {
                self.angle += 0.12;
                self.reset_stats();
            }
            KeyCode::ArrowUp => {
                self.distance = (self.distance * 0.9).max(4.0);
                self.reset_stats();
            }
            KeyCode::ArrowDown => {
                self.distance = (self.distance / 0.9).min(500.0);
                self.reset_stats();
            }
            KeyCode::Home => {
                self.angle = 0.7;
                self.distance = 45.0;
                self.reset_stats();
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
                self.reset_stats();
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
