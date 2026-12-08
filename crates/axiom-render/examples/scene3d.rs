use axiom_assets::{Asset, AssetStore};
use axiom_core::{Error, Result};
use axiom_render::{
    environment::EnvironmentSettings,
    gpu3d::{RenderExtensionContext, Renderer3d},
    graph::{ExtensionSpec, ExtensionStage},
    lighting::{LightRig, Lighting},
    postprocess::PostSettings,
    scene3d::{Camera3d, Instance3d},
    shader::CustomShader,
    shadows::ShadowSettings,
};
use axiom_scene::Scene;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

// A native pass that draws a small marker over the presented color without
// touching the scene, depth or built-in shaders.
fn register_marker(renderer: &mut Renderer3d) -> Result<()> {
    let device = renderer.device();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Native extension marker"),
        source: wgpu::ShaderSource::Wgsl(include_str!("extension_marker.wgsl").into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Native extension marker"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: renderer.surface_format(),
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });
    renderer.register_extension(
        ExtensionSpec {
            name: "ext_marker".into(),
            stage: ExtensionStage::SurfaceColor,
        },
        move |context: RenderExtensionContext<'_>| {
            let mut pass = context
                .encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Native extension marker"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: context.target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            let [x, y, width, height] = context.viewport;
            pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
            Ok(())
        },
    )
}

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
    shader_path: Option<PathBuf>,
    angle: f32,
    distance: f32,
    paused: bool,
    rig: LightRig,
    local_enabled: bool,
    solo_light: Option<usize>,
    post: PostSettings,
    demo_hdr: bool,
    demo_ibl: bool,
    environment: EnvironmentSettings,
    normal_mapping: bool,
    last_plan: Option<axiom_render::graph::FrameConfig>,
    light_angle: f32,
    light_intensity: f32,
    shadows: bool,
    last: Instant,
    error: Option<Error>,
}

impl Sandbox {
    fn new(root: &Path, path: &Path, rig: LightRig, hdr: bool, ibl: bool) -> Result<Self> {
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
            shader_path: None,
            angle: if hdr {
                std::f32::consts::FRAC_PI_2
            } else {
                0.7
            },
            distance: if hdr { 13.0 } else { 19.0 },
            paused: hdr,
            light_angle: 0.0,
            light_intensity: rig.directional.intensity,
            rig,
            local_enabled: true,
            solo_light: None,
            post: PostSettings {
                enabled: hdr,
                bloom: !ibl,
                ..Default::default()
            },
            demo_hdr: hdr,
            demo_ibl: ibl,
            normal_mapping: true,
            last_plan: None,
            environment: EnvironmentSettings {
                enabled: ibl,
                ..Default::default()
            },
            shadows: !hdr,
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
        renderer.set_local_lights(if !self.local_enabled {
            &[]
        } else if let Some(index) = self.solo_light {
            self.rig.local.get(index..=index).unwrap_or(&[])
        } else {
            &self.rig.local
        })?;
        renderer.set_post_settings(self.post)?;
        renderer.set_environment(self.environment)?;
        renderer.set_normal_mapping(self.normal_mapping);
        renderer.set_shadows(ShadowSettings {
            enabled: self.shadows,
            ..ShadowSettings::default()
        })?;
        if renderer.render_batches(&batches, &camera)? {
            let plan = renderer.frame_plan();
            if self.last_plan != Some(plan.config()) {
                eprintln!("Render graph: {}", plan.graph().order.join(" -> "));
                eprintln!("Post draws: {}", renderer.stats().post_draw_calls);
                self.last_plan = Some(plan.config());
            }
        }
        Ok(())
    }

    fn update_title(&self) {
        if let Some(window) = &self.window {
            let local = if !self.local_enabled {
                "off".into()
            } else if let Some(index) = self.solo_light {
                format!("only {}", index + 1)
            } else {
                format!("all {}", self.rig.local.len())
            };
            window.set_title(&format!(
                "AXIOM | Normal {} | IBL {} | HDR {} | Bloom {} | EV {:+.1} | Lights {} | G: normal, J/K: sun",
                if self.normal_mapping { "ON" } else { "OFF" },
                if self.environment.enabled {
                    "ON"
                } else {
                    "OFF"
                },
                if self.post.enabled { "ON" } else { "OFF" },
                if self.post.bloom_active() {
                    "ON"
                } else {
                    "OFF"
                },
                self.post.exposure_ev,
                local
            ));
        }
    }

    fn reload_shader(&mut self) {
        if let (Some(renderer), Some(path)) = (&mut self.renderer, &self.shader_path) {
            match CustomShader::load(path)
                .and_then(|shader| pollster::block_on(renderer.set_custom_shader(&shader)))
            {
                Ok(()) => eprintln!("Custom shader active: {}", path.display()),
                Err(error) => {
                    eprintln!("Custom shader rejected; previous pipeline retained: {error}")
                }
            }
        }
    }

    fn key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Space => self.paused = !self.paused,
            KeyCode::F5 => self.reload_shader(),
            KeyCode::F6 => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.reset_custom_shader();
                    eprintln!("Built-in shader active");
                }
            }
            KeyCode::F7 => {
                if let Some(renderer) = &mut self.renderer {
                    let enabled = renderer
                        .extension_specs()
                        .iter()
                        .any(|spec| spec.name == "ext_marker");
                    let result = if enabled {
                        renderer.remove_extension("ext_marker")
                    } else {
                        register_marker(renderer)
                    };
                    match result {
                        Ok(()) => {
                            self.last_plan = None;
                            eprintln!("Native extension marker: {}", !enabled);
                        }
                        Err(error) => eprintln!("Render extension rejected: {error}"),
                    }
                }
            }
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
            KeyCode::KeyG => self.normal_mapping = !self.normal_mapping,
            KeyCode::KeyE => self.environment.enabled = !self.environment.enabled,
            KeyCode::KeyN => {
                self.environment.rotation_degrees =
                    (self.environment.rotation_degrees - 15.0).rem_euclid(360.0)
            }
            KeyCode::KeyM => {
                self.environment.rotation_degrees =
                    (self.environment.rotation_degrees + 15.0).rem_euclid(360.0)
            }
            KeyCode::KeyH => self.post.enabled = !self.post.enabled,
            KeyCode::KeyB => self.post.bloom = !self.post.bloom,
            KeyCode::KeyU => self.post.exposure_ev = (self.post.exposure_ev + 0.5).min(4.0),
            KeyCode::KeyY => self.post.exposure_ev = (self.post.exposure_ev - 0.5).max(-4.0),
            KeyCode::Digit0 => {
                self.solo_light = None;
                self.local_enabled = true;
            }
            KeyCode::Digit1 | KeyCode::Digit2 | KeyCode::Digit3 => {
                let index = match key {
                    KeyCode::Digit1 => 0,
                    KeyCode::Digit2 => 1,
                    _ => 2,
                };
                if index < self.rig.local.len() {
                    self.solo_light = Some(index);
                    self.local_enabled = true;
                }
            }
            KeyCode::KeyJ => self.light_angle -= 0.15,
            KeyCode::KeyK => self.light_angle += 0.15,
            KeyCode::KeyI => self.light_intensity = (self.light_intensity + 0.5).min(32.0),
            KeyCode::KeyO => self.light_intensity = (self.light_intensity - 0.5).max(0.0),
            KeyCode::Home => {
                self.angle = if self.demo_hdr {
                    std::f32::consts::FRAC_PI_2
                } else {
                    0.7
                };
                self.distance = if self.demo_hdr { 13.0 } else { 19.0 };
                self.post = PostSettings {
                    enabled: self.demo_hdr,
                    bloom: !self.demo_ibl,
                    ..Default::default()
                };
                self.solo_light = None;
                self.environment = EnvironmentSettings {
                    enabled: self.demo_ibl,
                    ..Default::default()
                };
                self.normal_mapping = true;
                self.paused = self.demo_hdr;
                self.shadows = !self.demo_hdr;
                self.light_angle = 0.0;
                self.light_intensity = self.rig.directional.intensity;
                self.local_enabled = true;
            }
            _ => {}
        }
        self.update_title();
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
                self.reload_shader();
                self.last = Instant::now();
                window.request_redraw();
                self.window = Some(window);
                self.update_title();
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
                    } else if !matches!(
                        key,
                        KeyCode::Space
                            | KeyCode::KeyT
                            | KeyCode::KeyL
                            | KeyCode::KeyH
                            | KeyCode::KeyB
                            | KeyCode::KeyE
                            | KeyCode::KeyG
                            | KeyCode::F5
                            | KeyCode::F6
                            | KeyCode::F7
                    ) || !event.repeat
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
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut hdr = false;
    let mut ibl = false;
    while let Some(arg) = args.last() {
        if arg == "--hdr" {
            hdr = true;
        } else if arg == "--ibl" {
            ibl = true;
            hdr = true;
        } else {
            break;
        }
        args.pop();
    }
    let shader_path = if args.len() >= 2 && args[args.len() - 2] == "--shader" {
        let path = PathBuf::from(args.pop().expect("shader path"));
        args.pop();
        Some(path)
    } else {
        None
    };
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
        _ => {
            return Err(
                "usage: scene3d [asset-root scene.json [lights.json]] [--shader path.wgsl] [--hdr] [--ibl]".into(),
            )
        }
    };
    let mut sandbox = Sandbox::new(root, scene, rig, hdr, ibl)?;
    sandbox.shader_path = shader_path;
    EventLoop::new()?.run_app(&mut sandbox)?;
    if let Some(error) = sandbox.error {
        return Err(error.into());
    }
    Ok(())
}
