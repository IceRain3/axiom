use axiom_assets::{Asset, AssetPlugin, AssetStore};
use axiom_core::{Engine, Error, Result};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{register_meshes, Camera3d, Frame3d, Mesh3d, Scene3dPlugin, MESH_COMPONENT},
};
use axiom_runtime::{RuntimePlugin, World, FIXED_DT};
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
    asset: Arc<Asset>,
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
    fn new(root: &Path, manifest: &Path) -> Result<Self> {
        let mut engine = Engine::new();
        engine
            .add(RuntimePlugin)?
            .add(Scene3dPlugin)?
            .add(AssetPlugin)?;
        let store = engine.services_mut().get_mut::<AssetStore>().unwrap();
        let handle = store.load(root, manifest)?;
        let asset = store.get(handle)?;
        eprintln!("{}", engine.invoke("assets.list", serde_json::json!({}))?);
        let world = engine.services_mut().get_mut::<World>().unwrap();
        register_meshes(world)?;
        for z in -2_i32..=2 {
            for x in -2_i32..=2 {
                add_mesh(
                    world,
                    Mesh3d {
                        translation: [x as f32 * 2.5, 1.0, z as f32 * 2.5],
                        rotation_y: (x + z) as f32 * 0.2,
                        scale: [1.0; 3],
                        color: asset.material.tint,
                    },
                )?;
            }
        }
        let now = Instant::now();
        Ok(Self {
            engine,
            asset,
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
                    "AXIOM ASSETS | {:.0} FPS | {} meshes | tick {} | arrows: orbit, +/-: zoom, Space: pause",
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
            .with_title("AXIOM | Asset Sandbox")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let result = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|error| Error(error.to_string()))
            .and_then(|window| {
                let renderer =
                    pollster::block_on(Renderer3d::new_with_asset(window.clone(), &self.asset))?;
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
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (root, manifest) = match args.as_slice() {
        [] => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            Path::new("demo.json"),
        ),
        [root, manifest] => (Path::new(root), Path::new(manifest)),
        _ => return Err("usage: asset3d [asset-root manifest.json]".into()),
    };
    let mut sandbox = Sandbox::new(root, manifest)?;
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
