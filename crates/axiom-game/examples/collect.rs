use axiom_assets::{Asset, AssetStore};
use axiom_core::{ApplicationState, Error, Result};
use axiom_game::{
    create_renderer,
    runtime::{movement_map, GameRuntime},
    Rules,
};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{Camera3d, Instance3d},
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
    asset: Option<Arc<Asset>>,
    handle: u32,
    instances: Vec<Instance3d>,
}

struct Desktop {
    runtime: GameRuntime,
    batches: BTreeMap<String, Batch>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    last: Instant,
    error: Option<Error>,
}

impl Desktop {
    fn new(root: &Path, scene: &Path, rules: &Path) -> Result<Self> {
        let scene = Scene::load(scene)?;
        let runtime = GameRuntime::new(&scene, &Rules::load(rules)?, movement_map())?;
        let mut store = AssetStore::default();
        let mut batches = BTreeMap::new();
        batches.insert(
            String::new(),
            Batch {
                asset: None,
                handle: 0,
                instances: Vec::new(),
            },
        );
        for (node, _) in scene.iter() {
            if let Some(path) = &node.asset {
                if !batches.contains_key(path) {
                    let id = store.load(root, Path::new(path))?;
                    batches.insert(
                        path.clone(),
                        Batch {
                            asset: Some(store.get(id)?),
                            handle: 0,
                            instances: Vec::new(),
                        },
                    );
                }
            }
        }
        Ok(Self {
            runtime,
            batches,
            window: None,
            renderer: None,
            last: Instant::now(),
            error: None,
        })
    }

    fn draw(&mut self) -> Result<()> {
        let Some(renderer) = &mut self.renderer else {
            return Ok(());
        };
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.runtime.advance(elapsed)?;
        let game = self.runtime.game();
        for batch in self.batches.values_mut() {
            batch.instances.clear();
        }
        for object in game.render_objects() {
            let batch = self
                .batches
                .get_mut(object.asset.unwrap_or(""))
                .ok_or_else(|| Error("missing render batch".into()))?;
            let mut tint = object.tint;
            if let Some(asset) = &batch.asset {
                for (value, material) in tint.iter_mut().zip(asset.material.tint) {
                    *value *= material;
                }
            }
            batch.instances.push(Instance3d {
                model: object.matrix.to_cols_array_2d(),
                color: tint,
            });
        }
        let batches: Vec<_> = self
            .batches
            .values()
            .map(|batch| (batch.handle, batch.instances.as_slice()))
            .collect();
        let camera = Camera3d {
            eye: [10.0, 17.0, 19.0],
            target: [0.0, 0.0, 0.0],
            fov_degrees: 44.0,
        };
        renderer.render_batches(&batches, &camera)?;
        if let Some(window) = &self.window {
            let status = if game.won() {
                "YOU WIN!"
            } else if self.runtime.state() == ApplicationState::Paused {
                "Paused"
            } else if game.scripted() {
                "Find key, reach exit"
            } else {
                "Collect all gems"
            };
            let event = game
                .events()
                .last()
                .map_or("-", |event| event.rule.as_str());
            window.set_title(&format!(
                "AXIOM | {status} | {}/{} | Event: {event} | WASD: move | Space: pause | R: restart | Esc: quit",
                game.score(),
                game.target()
            ));
        }
        Ok(())
    }

    fn key(&mut self, key: KeyCode, pressed: bool, repeat: bool) -> Result<()> {
        match key {
            KeyCode::KeyW => self.runtime.set_control(2, f32::from(u8::from(pressed)))?,
            KeyCode::KeyS => self.runtime.set_control(3, f32::from(u8::from(pressed)))?,
            KeyCode::KeyA => self.runtime.set_control(0, f32::from(u8::from(pressed)))?,
            KeyCode::KeyD => self.runtime.set_control(1, f32::from(u8::from(pressed)))?,
            KeyCode::Space if pressed && !repeat => {
                if self.runtime.state() == ApplicationState::Paused {
                    self.runtime.resume()?;
                } else {
                    self.runtime.pause()?;
                }
                self.last = Instant::now();
            }
            KeyCode::KeyR if pressed && !repeat => {
                self.runtime.reset()?;
                self.last = Instant::now();
            }
            _ => {}
        }
        Ok(())
    }
}

impl ApplicationHandler for Desktop {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let window = Arc::new(
                event_loop
                    .create_window(
                        Window::default_attributes()
                            .with_title("AXIOM | Collect")
                            .with_inner_size(LogicalSize::new(1280.0, 720.0)),
                    )
                    .map_err(|error| Error(error.to_string()))?,
            );
            let mut renderer = create_renderer(window.clone())?;
            for batch in self.batches.values_mut() {
                if let Some(asset) = &batch.asset {
                    batch.handle = renderer.upload_asset(asset)?;
                }
            }
            Ok((window, renderer))
        })();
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

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self
            .window
            .as_ref()
            .filter(|window| window.id() == id)
            .cloned()
        else {
            return;
        };
        let result = match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
                return;
            }
            WindowEvent::Focused(false) => {
                self.runtime.clear_controls();
                Ok(())
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                self.last = Instant::now();
                Ok(())
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key {
                    let pressed = event.state == ElementState::Pressed;
                    if key == KeyCode::Escape && pressed {
                        event_loop.exit();
                        return;
                    }
                    self.key(key, pressed, event.repeat)
                } else {
                    Ok(())
                }
            }
            WindowEvent::RedrawRequested => {
                let size = window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                self.draw()
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(error);
            event_loop.exit();
            return;
        }
        if window.inner_size().width > 0 && window.inner_size().height > 0 {
            window.request_redraw();
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (root, scene, rules) = match args.as_slice() {
        [] => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/scenes/collect.json"
            )),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/games/collect.json"
            )),
        ),
        [root, scene, rules] => (Path::new(root), Path::new(scene), Path::new(rules)),
        _ => return Err("usage: collect [asset-root scene.json rules.json]".into()),
    };
    let mut desktop = Desktop::new(root, scene, rules)?;
    let result = EventLoop::new()?.run_app(&mut desktop);
    let shutdown = desktop.runtime.shutdown();
    result?;
    if let Some(error) = desktop.error {
        return Err(error.into());
    }
    shutdown?;
    Ok(())
}
