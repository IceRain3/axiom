//! Optional desktop player for the shared native game runtime.
use crate::{create_renderer, runtime::GameRuntime};
use axiom_assets::{Asset, AssetStore, MaterialSettings};
use axiom_core::{ApplicationState, Error, Result};
use axiom_render::{
    environment::EnvironmentSettings,
    gpu3d::Renderer3d,
    lighting::LightRig,
    postprocess::PostSettings,
    scene3d::{Camera3d, Instance3d},
    shadows::ShadowSettings,
};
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
    settings: MaterialSettings,
    handle: u32,
    instances: Vec<Instance3d>,
}

/// Renderer state supplied by a native game host, not by an editor.
#[derive(Clone)]
pub struct DesktopSettings {
    pub camera: Camera3d,
    pub culling: bool,
    pub materials: BTreeMap<String, MaterialSettings>,
    pub lighting: LightRig,
    pub local_enabled: bool,
    pub post: PostSettings,
    pub environment: EnvironmentSettings,
    pub shadows: ShadowSettings,
    pub normal_mapping: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            camera: Camera3d {
                eye: [10.0, 17.0, 19.0],
                target: [0.0; 3],
                fov_degrees: 44.0,
            },
            culling: true,
            materials: BTreeMap::new(),
            lighting: LightRig::default(),
            local_enabled: false,
            post: PostSettings::default(),
            environment: EnvironmentSettings::default(),
            shadows: ShadowSettings::default(),
            normal_mapping: true,
        }
    }
}

impl DesktopSettings {
    pub fn validate(&self) -> Result<()> {
        self.camera.view_projection(1.0)?;
        self.lighting.validate()?;
        self.post.validate()?;
        self.environment.validate()?;
        self.shadows.validate()?;
        if self.materials.len() > axiom_assets::MAX_ASSETS {
            return Err(Error("desktop material limit exceeded".into()));
        }
        Ok(())
    }

    fn apply(&self, renderer: &mut Renderer3d) -> Result<()> {
        renderer.set_culling(self.culling);
        renderer.set_normal_mapping(self.normal_mapping);
        renderer.set_lighting(self.lighting.directional)?;
        renderer.set_local_lights(if self.local_enabled {
            &self.lighting.local
        } else {
            &[]
        })?;
        renderer.set_post_settings(self.post)?;
        renderer.set_environment(self.environment)?;
        renderer.set_shadows(self.shadows)
    }
}

pub struct DesktopGame {
    runtime: GameRuntime,
    settings: DesktopSettings,
    batches: BTreeMap<String, Batch>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    last: Instant,
    error: Option<Error>,
}

impl DesktopGame {
    /// Decode assets and validate settings before opening any GPU or window.
    pub fn new(root: &Path, mut runtime: GameRuntime, settings: DesktopSettings) -> Result<Self> {
        let result = Self::prepare(root, &runtime, &settings);
        let batches = match result {
            Ok(batches) => batches,
            Err(error) => {
                let _ = runtime.shutdown();
                return Err(error);
            }
        };
        Ok(Self {
            runtime,
            settings,
            batches,
            window: None,
            renderer: None,
            last: Instant::now(),
            error: None,
        })
    }

    fn prepare(
        root: &Path,
        runtime: &GameRuntime,
        settings: &DesktopSettings,
    ) -> Result<BTreeMap<String, Batch>> {
        settings.validate()?;
        let mut store = AssetStore::default();
        let mut batches = BTreeMap::new();
        batches.insert(
            String::new(),
            Batch {
                asset: None,
                settings: MaterialSettings::default(),
                handle: 0,
                instances: Vec::new(),
            },
        );
        for path in runtime.game().asset_paths() {
            if !batches.contains_key(path) {
                let id = store.load(root, Path::new(path))?;
                let asset = store.get(id)?;
                let material = settings
                    .materials
                    .get(path)
                    .copied()
                    .unwrap_or_else(|| MaterialSettings::from_manifest(&asset.material));
                material.validate(asset.normal_texture.is_some())?;
                batches.insert(
                    path.into(),
                    Batch {
                        asset: Some(asset),
                        settings: material,
                        handle: 0,
                        instances: Vec::new(),
                    },
                );
            }
        }
        Ok(batches)
    }

    /// Run the native desktop event loop on the calling thread.
    pub fn run(mut self) -> Result<()> {
        let result = EventLoop::new()
            .and_then(|event_loop| event_loop.run_app(&mut self))
            .map_err(|error| Error(error.to_string()));
        let shutdown = self.runtime.shutdown();
        result?;
        if let Some(error) = self.error {
            return Err(error);
        }
        shutdown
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
            for (value, material) in tint.iter_mut().zip(batch.settings.tint) {
                *value *= material;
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
        renderer.render_batches(&batches, &self.settings.camera)?;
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

impl ApplicationHandler for DesktopGame {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let window = Arc::new(
                event_loop
                    .create_window(
                        Window::default_attributes()
                            .with_title("AXIOM | Game")
                            .with_inner_size(LogicalSize::new(1280.0, 720.0)),
                    )
                    .map_err(|error| Error(error.to_string()))?,
            );
            let mut renderer = create_renderer(window.clone())?;
            self.settings.apply(&mut renderer)?;
            for batch in self.batches.values_mut() {
                if let Some(asset) = &batch.asset {
                    batch.handle = renderer.upload_asset(asset)?;
                    renderer.set_material(batch.handle, batch.settings)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::movement_map, Rules};
    use axiom_scene::Scene;

    #[test]
    fn desktop_preparation_uses_project_materials_without_opening_gpu() {
        let scene = Scene::from_json(include_bytes!("../../../assets/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str::<Rules>(include_str!("../../../assets/games/gate.json")).unwrap();
        let mut runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut settings = DesktopSettings::default();
        settings.materials.insert(
            "demo-alt.json".into(),
            MaterialSettings {
                tint: [0.1, 0.2, 0.3, 1.0],
                ..Default::default()
            },
        );
        let batches = DesktopGame::prepare(&root, &runtime, &settings).unwrap();
        assert_eq!(batches["demo-alt.json"].settings.tint, [0.1, 0.2, 0.3, 1.0]);
        assert!(batches["demo-alt.json"].asset.is_some());
        assert!(batches[""].asset.is_none());
        settings.materials.get_mut("demo-alt.json").unwrap().tint[0] = 2.0;
        assert!(DesktopGame::prepare(&root, &runtime, &settings).is_err());
        runtime.shutdown().unwrap();
    }
}
