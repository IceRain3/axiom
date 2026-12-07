use axiom_core::{Engine, Error, Result};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{register_meshes, Camera3d, Frame3d, Mesh3d, Scene3dPlugin, MESH_COMPONENT},
};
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
    renderer: Option<Renderer3d>,
    frame: Frame3d,
    angle: f32,
    distance: f32,
    paused: bool,
    last: Instant,
    accumulator: f64,
    stats_at: Instant,
    frames: u32,
    error: Option<Error>,
}

fn add_mesh(world: &mut World, mesh: Mesh3d) -> Result<()> {
    let id = world.spawn("cube".into(), [0.0; 2], [0.0; 2])?;
    world.insert_component(id, MESH_COMPONENT, mesh)
}

impl Sandbox {
    fn new() -> Result<Self> {
        let mut engine = Engine::new();
        engine.add(RuntimePlugin)?.add(Scene3dPlugin)?;
        let world = engine.services_mut().get_mut::<World>().unwrap();
        register_meshes(world)?;
        for z in -6_i32..=6 {
            for x in -6_i32..=6 {
                let shade = if (x + z) % 2 == 0 { 0.13 } else { 0.075 };
                add_mesh(
                    world,
                    Mesh3d {
                        translation: [x as f32, -0.15, z as f32],
                        rotation_y: 0.0,
                        scale: [0.98, 0.2, 0.98],
                        color: [shade, shade * 1.15, shade * 1.5, 1.0],
                    },
                )?;
                if x.abs() % 2 == 0 && z.abs() % 2 == 0 {
                    let h = 0.7 + ((x * x + z * z) % 9) as f32 * 0.25;
                    add_mesh(
                        world,
                        Mesh3d {
                            translation: [x as f32, h * 0.5, z as f32],
                            rotation_y: (x + z) as f32 * 0.2,
                            scale: [0.72, h, 0.72],
                            color: if (x + z) % 4 == 0 {
                                [0.03, 0.56, 0.74, 1.0]
                            } else {
                                [0.86, 0.24, 0.075, 1.0]
                            },
                        },
                    )?;
                }
            }
        }
        let now = Instant::now();
        Ok(Self {
            engine,
            window: None,
            renderer: None,
            frame: Frame3d::default(),
            angle: 0.7,
            distance: 19.0,
            paused: false,
            last: now,
            accumulator: 0.0,
            stats_at: now,
            frames: 0,
            error: None,
        })
    }

    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64().min(0.1);
        self.last = now;
        let world = self.engine.services_mut().get_mut::<World>().unwrap();
        if !self.paused {
            self.accumulator += dt;
            while self.accumulator >= FIXED_DT {
                world.step(1)?;
                self.accumulator -= FIXED_DT;
                let meshes = world
                    .components_mut()
                    .column_mut::<Mesh3d>(MESH_COMPONENT)?;
                for (_, mesh) in meshes.iter_mut() {
                    if mesh.translation[1] > 0.0 {
                        mesh.rotation_y = (mesh.rotation_y + 0.45 * FIXED_DT as f32)
                            .rem_euclid(std::f32::consts::TAU);
                    }
                }
            }
        }
        self.frame.extract(world)?;
        let tick = world.tick();
        let camera = Camera3d {
            eye: [
                self.angle.cos() * self.distance,
                self.distance * 0.53,
                self.angle.sin() * self.distance,
            ],
            ..Camera3d::default()
        };
        *self.engine.services_mut().get_mut::<Camera3d>().unwrap() = camera;
        if renderer.render(&self.frame, &camera)? {
            self.frames += 1;
        }
        let interval = now.duration_since(self.stats_at).as_secs_f64();
        if interval >= 0.5 {
            if let Some(window) = &self.window {
                window.set_title(&format!(
                    "AXIOM 3D | {:.0} FPS | {} meshes | tick {} | arrows: orbit, +/-: zoom, Space: pause",
                    f64::from(self.frames) / interval,
                    self.frame.instances.len(),
                    tick
                ));
            }
            self.frames = 0;
            self.stats_at = now;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Space => {
                self.paused = !self.paused;
                self.accumulator = 0.0;
            }
            KeyCode::ArrowLeft => self.angle -= 0.12,
            KeyCode::ArrowRight => self.angle += 0.12,
            KeyCode::Equal | KeyCode::NumpadAdd | KeyCode::ArrowUp => {
                self.distance = (self.distance * 0.9).max(4.0);
            }
            KeyCode::Minus | KeyCode::NumpadSubtract | KeyCode::ArrowDown => {
                self.distance = (self.distance / 0.9).min(100.0);
            }
            KeyCode::Home => {
                self.angle = 0.7;
                self.distance = 19.0;
            }
            _ => {}
        }
        self.angle = self.angle.rem_euclid(std::f32::consts::TAU);
    }
}

impl ApplicationHandler for Sandbox {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("AXIOM | 3D Sandbox")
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
