use axiom_assets::AssetStore;
use axiom_core::{Engine, Error, Result};
use axiom_physics::{initialize, Body3d, ColliderShape, PhysicsPlugin, BODY_COMPONENT};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{
        register_meshes, Camera3d, Frame3d, Instance3d, Mesh3d, Scene3dPlugin, MESH_COMPONENT,
    },
};
use axiom_runtime::{RuntimePlugin, World, FIXED_DT};
use glam::{Mat4, Quat, Vec3};
use std::path::Path;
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
    spheres: Vec<Instance3d>,
    sphere_handle: Option<u32>,
    mixed: bool,
    rolling: bool,
    ccd_demo: bool,
    angle: f32,
    distance: f32,
    paused: bool,
    last: Instant,
    accumulator: f64,
    stats_at: Instant,
    frames: u32,
    error: Option<Error>,
    checkpoint: u32,
}

fn add_body(world: &mut World, body: Body3d, color: [f32; 4]) -> Result<()> {
    let id = world.spawn("box".into(), [0.0; 2], [0.0; 2])?;
    world.insert_component(id, BODY_COMPONENT, body)?;
    world.insert_component(
        id,
        MESH_COMPONENT,
        Mesh3d {
            translation: body.position,
            rotation_y: 0.0,
            scale: body.half_extents.map(|v| v * 2.0),
            color,
        },
    )
}

impl Sandbox {
    fn new(mixed: bool, rolling: bool, ccd_demo: bool) -> Result<Self> {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)?
            .add(Scene3dPlugin)?
            .add(PhysicsPlugin)?;
        let world = engine.services_mut().get_mut::<World>().unwrap();
        register_meshes(world)?;
        initialize(world)?;
        add_body(
            world,
            Body3d::fixed([0.0, -0.5, 0.0], [7.0, 0.5, 7.0]),
            [0.12, 0.16, 0.23, 1.0],
        )?;
        if ccd_demo {
            add_body(
                world,
                Body3d::fixed([0.0, 0.75, 0.0], [0.04, 0.75, 2.5]),
                [0.6, 0.65, 0.7, 1.0],
            )?;
            for enabled in [false, true] {
                let mut body =
                    Body3d::dynamic_sphere([-1.5, 0.75, if enabled { 1.2 } else { -1.2 }], 0.2);
                body.velocity = [180.0, 0.0, 0.0];
                body.restitution = 0.0;
                body.ccd = enabled;
                let color = if enabled {
                    [0.15, 1.0, 0.25, 1.0]
                } else {
                    [1.0, 0.15, 0.1, 1.0]
                };
                add_body(world, body, color)?;
            }
        } else if rolling {
            for i in 0..6 {
                let mut body = Body3d::rolling_sphere([-4.5, 0.75, i as f32 * 1.7 - 4.25], 0.75);
                body.velocity = [3.0, 0.0, 0.0];
                body.restitution = 0.0;
                if i % 2 == 0 {
                    body.apply_angular_impulse([0.0, 0.0, -0.9])?;
                }
                add_body(world, body, [0.9, 0.9, 0.9, 1.0])?;
            }
            add_body(
                world,
                Body3d::fixed([3.5, 0.5, 0.0], [0.4, 0.5, 5.5]),
                [0.3, 0.4, 0.5, 1.0],
            )?;
        } else {
            for layer in 0..3 {
                for z in -3..3 {
                    for x in -3..3 {
                        let mut body = Body3d::dynamic(
                            [
                                x as f32 * 1.35 + 0.675,
                                2.0 + layer as f32 * 2.0,
                                z as f32 * 1.35 + 0.675,
                            ],
                            [0.5; 3],
                        );
                        if mixed && (x + z + layer) % 2 == 0 {
                            body.shape = ColliderShape::Sphere;
                        }
                        body.restitution = 0.4;
                        body.velocity = [x as f32 * 0.09, 0.0, z as f32 * 0.09];
                        let color = match layer {
                            0 => [0.04, 0.58, 0.78, 1.0],
                            1 => [0.9, 0.28, 0.07, 1.0],
                            _ => [0.45, 0.2, 0.85, 1.0],
                        };
                        add_body(world, body, color)?;
                    }
                }
            }
        }
        let checkpoint = world.checkpoint()?;
        let now = Instant::now();
        Ok(Self {
            engine,
            window: None,
            renderer: None,
            frame: Frame3d::default(),
            spheres: Vec::new(),
            sphere_handle: None,
            mixed,
            rolling,
            ccd_demo,
            angle: 0.7,
            distance: if ccd_demo { 9.0 } else { 19.0 },
            paused: rolling || ccd_demo,
            last: now,
            accumulator: 0.0,
            stats_at: now,
            frames: 0,
            error: None,
            checkpoint,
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
            }
        }
        if self.mixed {
            self.frame.instances.clear();
            self.spheres.clear();
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
            let meshes = world.components().column::<Mesh3d>(MESH_COMPONENT)?;
            for (id, mesh) in meshes.iter() {
                let mut mesh = *mesh;
                if let Some(body) = bodies.get(id) {
                    mesh.translation = body.position;
                    if body.shape == ColliderShape::Sphere {
                        // Bundled sphere has unit radius, cube has unit width.
                        mesh.scale = body.half_extents;
                        let model = if let Some(angular) = body.angular {
                            Mat4::from_scale_rotation_translation(
                                Vec3::from_array(mesh.scale),
                                Quat::from_array(angular.orientation),
                                Vec3::from_array(body.position),
                            )
                        } else {
                            mesh.matrix()
                        };
                        self.spheres.push(Instance3d {
                            model: model.to_cols_array_2d(),
                            color: mesh.color,
                        });
                        continue;
                    }
                }
                self.frame.instances.push(Instance3d {
                    model: mesh.matrix().to_cols_array_2d(),
                    color: mesh.color,
                });
            }
        } else {
            self.frame.extract_physics(world)?;
        }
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
        let presented = if let Some(handle) = self.sphere_handle {
            renderer.render_batches(
                &[(0, &self.frame.instances), (handle, &self.spheres)],
                &camera,
            )?
        } else {
            renderer.render(&self.frame, &camera)?
        };
        if presented {
            self.frames += 1;
        }
        let interval = now.duration_since(self.stats_at).as_secs_f64();
        if interval >= 0.5 {
            if let Some(window) = &self.window {
                window.set_title(&format!(
                    "AXIOM PHYSICS | {:.0} FPS | {} boxes / {} spheres | tick {} | arrows: orbit, +/-: zoom, Space: pause, R: reset",
                    f64::from(self.frames) / interval,
                    self.frame.instances.len(),
                    self.spheres.len(),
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
            KeyCode::KeyN if self.ccd_demo && self.paused => {
                let world = self.engine.services_mut().get_mut::<World>().unwrap();
                if let Err(error) = world.step(1) {
                    self.error = Some(error);
                    return;
                }
                if let Ok(bodies) = world.components().column::<Body3d>(BODY_COMPONENT) {
                    for (_, body) in bodies
                        .iter()
                        .filter(|(_, body)| body.shape == ColliderShape::Sphere)
                    {
                        println!(
                            "tick {} | CCD {} | x = {:.4} | vx = {:.4}",
                            world.tick(),
                            if body.ccd { "ON " } else { "OFF" },
                            body.position[0],
                            body.velocity[0]
                        );
                    }
                }
            }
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
            KeyCode::KeyR => {
                let world = self.engine.services_mut().get_mut::<World>().unwrap();
                if let Err(error) = world.rollback(self.checkpoint) {
                    self.error = Some(error);
                }
                self.accumulator = 0.0;
                self.paused = self.ccd_demo;
            }
            KeyCode::Home => {
                self.angle = 0.7;
                self.distance = if self.ccd_demo { 9.0 } else { 19.0 };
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
            .with_title("AXIOM | Physics Sandbox")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let result = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|error| Error(error.to_string()))
            .and_then(|window| {
                let mut renderer = pollster::block_on(Renderer3d::new(window.clone()))?;
                if self.mixed {
                    let mut store = AssetStore::default();
                    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
                    let material = if self.rolling {
                        "materials/rolling-sphere.json"
                    } else {
                        "materials/physics-sphere.json"
                    };
                    let id = store.load(root, Path::new(material))?;
                    let asset = store.get(id)?;
                    self.sphere_handle = Some(renderer.upload_asset(&asset)?);
                }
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
                    } else if !matches!(key, KeyCode::Space | KeyCode::KeyN) || !event.repeat {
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
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (mixed, rolling, ccd_demo) = match args.as_slice() {
        [] => (false, false, false),
        [flag] if flag == "--mixed" => (true, false, false),
        [flag] if flag == "--rolling" => (true, true, false),
        [flag] if flag == "--ccd" => (true, false, true),
        _ => return Err("usage: physics3d [--mixed|--rolling|--ccd]".into()),
    };
    if ccd_demo {
        println!("CCD comparison: red OFF, green ON. Press N for one tick, R to reset.");
    }
    let mut sandbox = Sandbox::new(mixed, rolling, ccd_demo)?;
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
