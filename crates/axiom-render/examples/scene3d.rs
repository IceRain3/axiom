use axiom_assets::{Asset, AssetStore};
use axiom_core::{Error, Result};
use axiom_render::{
    gpu3d::Renderer3d,
    lighting::{LightRig, Lighting},
    scene3d::{Camera3d, Instance3d},
    shadows::ShadowSettings,
};
use axiom_scene::Scene;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct Batch {
    asset: Arc<Asset>,
    handle: u32,
    instances: Vec<Instance3d>,
}

struct Sandbox {
    scene: Scene,
    batches: BTreeMap<String, Batch>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    angle: f32,
    distance: f32,
    paused: bool,
    rig: LightRig,
    local_enabled: bool,
    light_angle: f32,
    light_intensity: f32,
    shadows: bool,
    last: Instant,
    error: Option<Error>,
}

impl Sandbox {
    fn new(root: &Path, path: &Path, rig: LightRig) -> Result<Self> {
        let scene = Scene::load(path)?;
        let mut store = AssetStore::default();
        let mut batches = BTreeMap::new();
        for (node, _) in scene.iter() {
            if let Some(asset) = &node.asset {
                if !batches.contains_key(asset) {
                    let id = store.load(root, Path::new(asset))?;
                    batches.insert(
                        asset.clone(),
                        Batch {
                            asset: store.get(id)?,
                            handle: 0,
                            instances: Vec::new(),
                        },
                    );
                }
            }
        }
        if batches.len() > 16 {
            return Err(Error("scene has too many distinct asset references".into()));
        }
        eprintln!(
            "Scene: {} nodes, {} asset batches",
            scene.document().nodes.len(),
            batches.len()
        );
        Ok(Self {
            scene,
            batches,
            window: None,
            renderer: None,
            angle: 0.7,
            distance: 19.0,
            paused: false,
            light_angle: 0.0,
            light_intensity: rig.directional.intensity,
            rig,
            local_enabled: true,
            shadows: true,
            last: Instant::now(),
            error: None,
        })
    }

    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        if !self.paused {
            self.angle = (self.angle + 0.2 * dt).rem_euclid(std::f32::consts::TAU);
        }
        for batch in self.batches.values_mut() {
            batch.instances.clear();
        }
        for (node, matrix) in self.scene.iter() {
            if let Some(asset) = &node.asset {
                let batch = self
                    .batches
                    .get_mut(asset)
                    .ok_or_else(|| Error("missing asset batch".into()))?;
                batch.instances.push(Instance3d {
                    model: matrix.to_cols_array_2d(),
                    color: batch.asset.material.tint,
                });
            }
        }
        let batches: Vec<_> = self
            .batches
            .values()
            .map(|batch| (batch.handle, batch.instances.as_slice()))
            .collect();
        let camera = Camera3d {
            eye: [
                self.angle.cos() * self.distance,
                self.distance * 0.53,
                self.angle.sin() * self.distance,
            ],
            ..Camera3d::default()
        };
        let [x, y, z] = self.rig.directional.direction;
        let (sin, cos) = self.light_angle.sin_cos();
        renderer.set_lighting(Lighting {
            direction: [x * cos - z * sin, y, x * sin + z * cos],
            intensity: self.light_intensity,
            ..self.rig.directional
        })?;
        renderer.set_local_lights(if self.local_enabled {
            &self.rig.local
        } else {
            &[]
        })?;
        renderer.set_shadows(ShadowSettings {
            enabled: self.shadows,
            ..ShadowSettings::default()
        })?;
        renderer.render_batches(&batches, &camera)?;
        Ok(())
    }

    fn key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Space => self.paused = !self.paused,
            KeyCode::ArrowLeft => self.angle -= 0.12,
            KeyCode::ArrowRight => self.angle += 0.12,
            KeyCode::Equal | KeyCode::NumpadAdd | KeyCode::ArrowUp => {
                self.distance = (self.distance * 0.9).max(4.0);
            }
            KeyCode::Minus | KeyCode::NumpadSubtract | KeyCode::ArrowDown => {
                self.distance = (self.distance / 0.9).min(100.0);
            }
            KeyCode::KeyT => {
                self.shadows = !self.shadows;
                eprintln!("Shadows: {}", self.shadows);
            }
            KeyCode::KeyL => {
                self.local_enabled = !self.local_enabled;
                eprintln!("Local lights: {}", self.local_enabled);
            }
            KeyCode::KeyJ => self.light_angle -= 0.15,
            KeyCode::KeyK => self.light_angle += 0.15,
            KeyCode::KeyI => self.light_intensity = (self.light_intensity + 0.5).min(32.0),
            KeyCode::KeyO => self.light_intensity = (self.light_intensity - 0.5).max(0.0),
            KeyCode::Home => {
                self.angle = 0.7;
                self.distance = 19.0;
                self.light_angle = 0.0;
                self.light_intensity = self.rig.directional.intensity;
                self.local_enabled = true;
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
            .with_title(
                "AXIOM | Scene Sandbox | L: local lights | T: shadows | J/K: sun | I/O: intensity",
            )
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let result = event_loop
            .create_window(attributes)
            .map(Arc::new)
            .map_err(|error| Error(error.to_string()))
            .and_then(|window| {
                let mut renderer = pollster::block_on(Renderer3d::new(window.clone()))?;
                for batch in self.batches.values_mut() {
                    batch.handle = renderer.upload_asset(&batch.asset)?;
                }
                Ok((window, renderer))
            });
        match result {
            Ok((window, renderer)) => {
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.last = Instant::now();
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
                    } else if !matches!(key, KeyCode::Space | KeyCode::KeyT | KeyCode::KeyL)
                        || !event.repeat
                    {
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
    let (root, scene, rig) = match args.as_slice() {
        [] => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/scenes/demo.json"
            )),
            LightRig::default(),
        ),
        [root, scene] => (Path::new(root), Path::new(scene), LightRig::default()),
        [root, scene, lights] => (
            Path::new(root),
            Path::new(scene),
            LightRig::load(Path::new(lights))?,
        ),
        _ => return Err("usage: scene3d [asset-root scene.json [lights.json]]".into()),
    };
    let mut sandbox = Sandbox::new(root, scene, rig)?;
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
