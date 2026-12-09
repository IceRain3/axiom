//! Replaceable Scene View provider. Native rendering and camera navigation.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use crate::system_colliders::{ColliderDriver, Wireframe};
use crate::viewport::{project, Bounds, Ray};
use axiom_assets::AssetStore;
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use axiom_game::runtime::GameRuntime;
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{Camera3d, Instance3d},
    shadows::ShadowSettings,
};
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::window::Window;

pub const SCENE_ROLE: &str = "scene_view";
pub const SCENE_REVISION: u32 = 1;
pub static SCENE_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

pub type Overlay<'a> =
    dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::TextureView) + 'a;

/// The native UI hosts a replaceable scene surface. A provider owns its GPU
/// resources and view state; project objects live only in ProjectSession.
pub trait SceneView {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession);
    /// The host may hide the Scene tab behind another tool.
    fn hidden(&mut self, _session: &ProjectSession) {}
    fn set_collider_driver(&mut self, _driver: ColliderDriver) {}
    fn device(&self) -> &wgpu::Device;
    fn queue(&self) -> &wgpu::Queue;
    fn format(&self) -> wgpu::TextureFormat;
    fn size(&self) -> [u32; 2];
    fn resize(&mut self, width: u32, height: u32);
    fn render(&mut self, pixels_per_point: f32, overlay: &mut Overlay<'_>) -> Result<bool>;
}

#[derive(Clone, Copy)]
pub struct SceneDriver {
    pub create: fn(Arc<Window>) -> Result<Box<dyn SceneView>>,
}

pub struct SystemScene;
impl Plugin for SystemScene {
    fn name(&self) -> &'static str {
        SCENE_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(SceneDriver {
            create: |window| Ok(Box::new(Viewport::new(window)?)),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemScene,
        SCENE_REVISION,
        "system_scene",
        7,
        &SCENE_REQUIREMENTS,
    )
}

#[derive(Clone, Copy)]
struct Orbit {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 0.7,
            pitch: 0.45,
            distance: 18.0,
        }
    }
}

impl Orbit {
    fn camera(self) -> Camera3d {
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        Camera3d {
            eye: (self.target + direction * self.distance).to_array(),
            target: self.target.to_array(),
            fov_degrees: 50.0,
        }
    }

    fn rotate(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 0.008).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + dy * 0.008).clamp(-1.54, 1.54);
    }

    fn zoom(&mut self, delta: f32) {
        self.distance = (self.distance * (-delta * 0.004).exp()).clamp(0.5, 500.0);
    }

    fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let camera = self.camera();
        let forward = (self.target - Vec3::from_array(camera.eye)).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let scale = 2.0 * self.distance * (25.0_f32.to_radians()).tan() / height.max(1.0);
        self.target = (self.target + (-right * dx + up * dy) * scale)
            .clamp(Vec3::splat(-100000.0), Vec3::splat(100000.0));
    }
}

struct Preview {
    runtime: GameRuntime,
    last: Instant,
    camera: Camera3d,
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.runtime.shutdown();
    }
}

struct Viewport {
    renderer: Renderer3d,
    orbit: Orbit,
    grid: bool,
    show_all_colliders: bool,
    collider_driver: Option<ColliderDriver>,
    collider_lines: Vec<(u32, Wireframe)>,
    grid_instances: Vec<Instance3d>,
    batches: BTreeMap<u32, Vec<Instance3d>>,
    objects: Vec<(u32, Mat4, Bounds)>,
    cameras: Vec<(u32, Camera3d)>,
    main_camera: Option<Camera3d>,
    camera_view: bool,
    context_target: Option<u32>,
    handles: Vec<u32>,
    asset_handles: BTreeMap<String, (u32, [f32; 4])>,
    node_surfaces: BTreeMap<u32, (u32, [f32; 4], Bounds)>,
    preview: Option<Preview>,
    revision: Option<u64>,
    rect: egui::Rect,
    hidden: bool,
    error: String,
}

fn instance(position: Vec3, scale: Vec3, color: [f32; 4]) -> Instance3d {
    Instance3d {
        model: Mat4::from_scale_rotation_translation(scale, glam::Quat::IDENTITY, position)
            .to_cols_array_2d(),
        color,
    }
}

fn grid_instances() -> Vec<Instance3d> {
    let mut grid = Vec::new();
    for i in -20..=20 {
        let value = i as f32;
        let width = if i % 5 == 0 { 0.025 } else { 0.012 };
        let gray = if i % 5 == 0 {
            [0.35, 0.37, 0.40, 1.0]
        } else {
            [0.19, 0.21, 0.24, 1.0]
        };
        grid.push(instance(
            Vec3::new(value, -0.02, 0.0),
            Vec3::new(width, 0.012, 40.0),
            if i == 0 {
                [0.12, 0.35, 0.95, 1.0]
            } else {
                gray
            },
        ));
        grid.push(instance(
            Vec3::new(0.0, -0.02, value),
            Vec3::new(40.0, 0.012, width),
            if i == 0 { [0.9, 0.15, 0.12, 1.0] } else { gray },
        ));
    }
    grid
}

impl Viewport {
    fn new(window: Arc<Window>) -> Result<Self> {
        let renderer = pollster::block_on(Renderer3d::new(window))?;
        Ok(Self {
            renderer,
            orbit: Orbit::default(),
            grid: true,
            show_all_colliders: false,
            collider_driver: None,
            collider_lines: Vec::new(),
            grid_instances: grid_instances(),
            batches: BTreeMap::new(),
            objects: Vec::new(),
            cameras: Vec::new(),
            main_camera: None,
            camera_view: false,
            context_target: None,
            handles: Vec::new(),
            asset_handles: BTreeMap::new(),
            node_surfaces: BTreeMap::new(),
            preview: None,
            revision: None,
            rect: egui::Rect::NOTHING,
            hidden: false,
            error: String::new(),
        })
    }

    fn clear_assets(&mut self) {
        self.batches.clear();
        self.objects.clear();
        self.collider_lines.clear();
        self.cameras.clear();
        self.main_camera = None;
        self.asset_handles.clear();
        self.node_surfaces.clear();
        for handle in self.handles.drain(..) {
            let _ = self.renderer.unload_asset(handle);
        }
    }

    fn refresh(&mut self, session: &ProjectSession) -> Result<()> {
        let project = session.project();
        let scene = project.validated_scene()?;
        self.clear_assets();
        self.renderer
            .set_lighting(project.visual.lighting.directional)?;
        self.renderer
            .set_local_lights(if project.visual.local_enabled {
                &project.visual.lighting.local
            } else {
                &[]
            })?;
        self.renderer.set_post_settings(project.visual.post)?;
        self.renderer.set_environment(project.visual.environment)?;
        self.renderer
            .set_normal_mapping(project.visual.normal_mapping);
        self.renderer.set_culling(project.view.culling);
        self.renderer.set_shadows(ShadowSettings {
            enabled: project.visual.shadows,
            ..Default::default()
        })?;
        let mut assets = AssetStore::default();
        let mut loaded = BTreeMap::new();
        for (path, settings) in &project.visual.materials {
            let id = assets.load(session.root(), Path::new(path))?;
            let asset = assets.get(id)?;
            let handle = self.renderer.upload_asset(&asset)?;
            self.handles.push(handle);
            self.renderer.set_material(handle, *settings)?;
            let bounds =
                Bounds::from_positions(asset.mesh.vertices.iter().map(|vertex| vertex.position))
                    .ok_or_else(|| Error("invalid scene mesh bounds".into()))?;
            loaded.insert(path.as_str(), (handle, settings.tint, bounds));
            self.asset_handles
                .insert(path.clone(), (handle, settings.tint));
        }
        let mut variants = BTreeMap::new();
        for (node, matrix) in scene.iter() {
            if let (Some(path), Some(material)) =
                (node.asset.as_deref(), project.surfaces.for_node(node.id))
            {
                let key = project.surfaces.key(path, node.id).into_owned();
                let variant = if let Some(variant) = variants.get(&key) {
                    *variant
                } else {
                    let id = assets.load(session.root(), Path::new(path))?;
                    let base = assets.get(id)?;
                    let surface = material.resolve(session.root(), &base)?;
                    let handle = self.renderer.upload_surface(&surface)?;
                    self.handles.push(handle);
                    self.renderer.set_material(handle, material.settings())?;
                    if let Some(shader) =
                        axiom_render::shader::surface_shader(session.root(), material)?
                    {
                        pollster::block_on(self.renderer.set_surface_shader(handle, &shader))?;
                    }
                    let bounds = loaded
                        .get(path)
                        .ok_or_else(|| Error("missing surface mesh".into()))?
                        .2;
                    let variant = (handle, material.tint, bounds);
                    variants.insert(key, variant);
                    variant
                };
                self.node_surfaces.insert(node.id, variant);
            }
            if let (Some(driver), Some(spec)) = (self.collider_driver, project.collider(node.id)) {
                let center = matrix.w_axis.truncate();
                self.collider_lines
                    .push((node.id, (driver.wireframe)(spec, center)));
                if project.empty_nodes.contains(&node.id) {
                    let model = Mat4::from_scale_rotation_translation(
                        Vec3::from_array(spec.half_extents) * 2.0,
                        glam::Quat::IDENTITY,
                        center,
                    );
                    self.objects.push((node.id, model, Bounds::CUBE));
                }
            }
            if project.cameras.components.contains_key(&node.id) {
                let camera = project.cameras.resolve(&scene, node.id)?;
                if project.cameras.main == Some(node.id) {
                    self.main_camera = Some(camera);
                }
                self.cameras.push((node.id, camera));
                self.objects.push((node.id, *matrix, Bounds::CUBE));
                continue;
            }
            if project.empty_nodes.contains(&node.id) {
                continue;
            }
            let (handle, color, bounds) = if let Some(variant) = self.node_surfaces.get(&node.id) {
                *variant
            } else {
                match node.asset.as_deref() {
                    Some(path) => *loaded
                        .get(path)
                        .ok_or_else(|| Error("missing scene mesh".into()))?,
                    None => (0, [0.76, 0.79, 0.84, 1.0], Bounds::CUBE),
                }
            };
            self.objects.push((node.id, *matrix, bounds));
            self.batches.entry(handle).or_default().push(Instance3d {
                model: matrix.to_cols_array_2d(),
                color,
            });
        }
        Ok(())
    }

    fn begin_preview(&mut self, session: &ProjectSession) -> Result<()> {
        // Start from the current snapshot, not the last saved file.
        let runtime = session.project().start_portable_game(session.root())?;
        let camera = session.project().game_camera()?;
        self.preview = Some(Preview {
            runtime,
            last: Instant::now(),
            camera,
        });
        Ok(())
    }

    fn stop_preview(&mut self, session: &ProjectSession) {
        self.preview = None;
        // Restore authored render batches, not simulated transforms.
        self.revision = None;
        self.sync(session);
    }

    fn advance_preview(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        session: &ProjectSession,
    ) -> Result<()> {
        let preview = self
            .preview
            .as_mut()
            .ok_or_else(|| Error("preview not active".into()))?;
        let now = Instant::now();
        let dt = now.duration_since(preview.last).as_secs_f64();
        preview.last = now;
        let active = response.has_focus() && ui.input(|input| input.focused);
        if active && ui.input(|input| input.key_pressed(egui::Key::R)) {
            preview.runtime.reset()?;
        }
        for (slot, key) in [egui::Key::A, egui::Key::D, egui::Key::W, egui::Key::S]
            .into_iter()
            .enumerate()
        {
            let down = active && ui.input(|input| input.key_down(key));
            preview
                .runtime
                .set_control(slot as u16, if down { 1.0 } else { 0.0 })?;
        }
        preview.runtime.advance(dt)?;
        for batch in self.batches.values_mut() {
            batch.clear();
        }
        for object in preview.runtime.game().render_objects() {
            if session.project().empty_nodes.contains(&object.node) {
                continue;
            }
            let (handle, tint) =
                if let Some(&(handle, tint, _)) = self.node_surfaces.get(&object.node) {
                    (handle, tint)
                } else {
                    match object.asset {
                        Some(path) => *self
                            .asset_handles
                            .get(path)
                            .ok_or_else(|| Error("missing preview asset".into()))?,
                        None => (0, [1.0; 4]),
                    }
                };
            let color = std::array::from_fn(|i| object.tint[i] * tint[i]);
            self.batches.entry(handle).or_default().push(Instance3d {
                model: object.matrix.to_cols_array_2d(),
                color,
            });
        }
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        Ok(())
    }

    fn sync(&mut self, session: &ProjectSession) {
        if self.revision == Some(session.revision()) {
            return;
        }
        self.preview = None;
        self.revision = Some(session.revision());
        match self.refresh(session) {
            Ok(()) => self.error.clear(),
            Err(error) => {
                self.clear_assets();
                self.error = error.to_string();
            }
        }
    }
}

impl SceneView for Viewport {
    fn set_collider_driver(&mut self, driver: ColliderDriver) {
        self.collider_driver = Some(driver);
        self.revision = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession) {
        self.sync(session);
        if std::mem::take(&mut self.hidden) {
            if let Some(preview) = &mut self.preview {
                preview.last = Instant::now();
            }
        }
        let mut started = false;
        ui.horizontal(|ui| {
            if self.preview.is_some() {
                if ui.button("Stop").clicked() {
                    self.stop_preview(session);
                    ui.ctx().request_repaint();
                }
                if let Some(preview) = &self.preview {
                    let game = preview.runtime.game();
                    if game.native_mode() {
                        ui.label(game.behavior_status().unwrap_or_else(|| "Playing".into()));
                    } else {
                        ui.label(format!(
                            "{}/{}{}",
                            game.score(),
                            game.target(),
                            if game.won() { " — Victory" } else { "" }
                        ));
                    }
                }
            } else {
                ui.checkbox(&mut self.grid, "Grid");
                ui.checkbox(&mut self.show_all_colliders, "All Colliders");
                if self.main_camera.is_none() {
                    self.camera_view = false;
                }
                ui.add_enabled(
                    self.main_camera.is_some(),
                    egui::Checkbox::new(&mut self.camera_view, "Camera View"),
                );
                if ui.button("Play").clicked() {
                    match self.begin_preview(session) {
                        Ok(()) => {
                            self.error.clear();
                            started = true;
                            ui.ctx().request_repaint();
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
            }
        });
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        ui.separator();
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1.0, 1.0)),
            egui::Sense::click_and_drag(),
        );
        self.rect = rect;
        if self.preview.is_some() {
            if started || response.clicked() {
                response.request_focus();
            }
            if response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.stop_preview(session);
            } else if let Err(error) = self.advance_preview(ui, &response, session) {
                self.stop_preview(session);
                self.error = error.to_string();
            }
            return;
        }
        if self.camera_view && self.main_camera.is_some() {
            return;
        }
        let delta = ui.input(|input| input.pointer.delta());
        if response.dragged_by(egui::PointerButton::Secondary)
            || (response.dragged_by(egui::PointerButton::Primary)
                && ui.input(|input| input.modifiers.alt))
        {
            self.orbit.rotate(delta.x, delta.y);
        }
        if response.dragged_by(egui::PointerButton::Middle) {
            self.orbit.pan(delta.x, delta.y, rect.height());
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.orbit.zoom(scroll);
            }
            if ui.input(|input| input.key_pressed(egui::Key::Home)) {
                self.orbit = Orbit::default();
            }
        }
        let painter = ui.painter_at(rect);
        if let Ok(vp) = self
            .orbit
            .camera()
            .view_projection(rect.width() / rect.height())
        {
            let primary = response.clicked_by(egui::PointerButton::Primary)
                && !ui.input(|input| input.modifiers.alt);
            let secondary = response.secondary_clicked();
            if primary || secondary {
                let selected = response.interact_pointer_pos().and_then(|point| {
                    let uv = Vec2::new(
                        (point.x - rect.min.x) / rect.width(),
                        (point.y - rect.min.y) / rect.height(),
                    );
                    Ray::from_viewport(vp, uv)
                        .and_then(|ray| ray.pick(self.objects.iter().copied()))
                });
                let _ = session.select(selected);
                if secondary {
                    self.context_target = selected;
                }
                response.request_focus();
                ui.ctx().request_repaint();
            }
            for (id, lines) in &self.collider_lines {
                let selected = session.selected() == Some(*id);
                if selected || self.show_all_colliders {
                    let color = if selected {
                        egui::Color32::from_rgb(90, 255, 115)
                    } else {
                        egui::Color32::from_rgb(65, 155, 90)
                    };
                    let stroke = egui::Stroke::new(if selected { 1.7_f32 } else { 1.0 }, color);
                    let screen = |point| {
                        let uv = project(vp, point)?;
                        Some(rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height()))
                    };
                    for &[a, b] in lines {
                        if let (Some(a), Some(b)) = (screen(a), screen(b)) {
                            painter.line_segment([a, b], stroke);
                        }
                    }
                }
            }
            for &(id, camera) in &self.cameras {
                draw_camera_marker(&painter, rect, vp, camera, session.selected() == Some(id));
            }
            if let Some((_, model, bounds)) = self
                .objects
                .iter()
                .find(|(id, _, _)| Some(*id) == session.selected())
            {
                draw_selection(&painter, rect, vp, *model, *bounds);
            }
        }
        crate::object_catalog::context_menu(&response, session, self.context_target);
        crate::object_catalog::delete_key(&response, session);
        // Orientation marker, projected from the same world camera.
        let camera = self.orbit.camera();
        let forward = (Vec3::from_array(camera.target) - Vec3::from_array(camera.eye)).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let origin = rect.right_top() + egui::vec2(-47.0, 47.0);
        for (axis, label, color) in [
            (Vec3::X, "X", egui::Color32::LIGHT_RED),
            (Vec3::Y, "Y", egui::Color32::LIGHT_GREEN),
            (Vec3::Z, "Z", egui::Color32::LIGHT_BLUE),
        ] {
            let end = origin + egui::vec2(axis.dot(right), -axis.dot(up)) * 29.0;
            painter.line_segment([origin, end], egui::Stroke::new(2.0_f32, color));
            painter.text(
                end,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(12.0),
                color,
            );
        }
    }

    fn hidden(&mut self, session: &ProjectSession) {
        self.sync(session);
        self.hidden = true;
    }

    fn device(&self) -> &wgpu::Device {
        self.renderer.device()
    }
    fn queue(&self) -> &wgpu::Queue {
        self.renderer.queue()
    }
    fn format(&self) -> wgpu::TextureFormat {
        self.renderer.surface_format()
    }
    fn size(&self) -> [u32; 2] {
        self.renderer.size()
    }
    fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
    }

    fn render(&mut self, pixels_per_point: f32, overlay: &mut Overlay<'_>) -> Result<bool> {
        if self.hidden {
            // Present the UI overlay without drawing stale scene geometry.
            return self.renderer.render_with_overlay(
                &[],
                &self.orbit.camera(),
                [0, 0, 1, 1],
                overlay,
            );
        }
        let [width, height] = self.renderer.size();
        let pixel =
            |value: f32, max: u32| (value * pixels_per_point).round().clamp(0.0, max as f32) as u32;
        let x = pixel(self.rect.min.x, width).min(width - 1);
        let y = pixel(self.rect.min.y, height).min(height - 1);
        let right = pixel(self.rect.max.x, width).max(x + 1);
        let bottom = pixel(self.rect.max.y, height).max(y + 1);
        let mut batches: Vec<_> = self
            .batches
            .iter()
            .map(|(&id, instances)| (id, instances.as_slice()))
            .collect();
        if self.grid && self.preview.is_none() && !self.camera_view {
            batches.push((0, self.grid_instances.as_slice()));
        }
        let camera = self.preview.as_ref().map_or_else(
            || {
                if self.camera_view {
                    self.main_camera.unwrap_or_else(|| self.orbit.camera())
                } else {
                    self.orbit.camera()
                }
            },
            |preview| preview.camera,
        );
        self.renderer
            .render_with_overlay(&batches, &camera, [x, y, right - x, bottom - y], overlay)
    }
}

/// A camera is an editor-only icon and frustum, never a mesh.
fn draw_camera_marker(
    painter: &egui::Painter,
    rect: egui::Rect,
    vp: Mat4,
    camera: Camera3d,
    selected: bool,
) {
    let eye = Vec3::from_array(camera.eye);
    let Some(uv) = project(vp, eye) else {
        return;
    };
    let screen = |uv: Vec2| rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height());
    let center = screen(uv);
    let color = if selected {
        egui::Color32::YELLOW
    } else {
        egui::Color32::LIGHT_BLUE
    };
    let stroke = egui::Stroke::new(1.5_f32, color);
    painter.rect_stroke(
        egui::Rect::from_center_size(center, egui::vec2(17.0, 12.0)),
        2.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            center + egui::vec2(8.0, -4.0),
            center + egui::vec2(14.0, -7.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(14.0, -7.0),
            center + egui::vec2(14.0, 7.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(14.0, 7.0),
            center + egui::vec2(8.0, 4.0),
        ],
        stroke,
    );
    if selected {
        let forward = (Vec3::from_array(camera.target) - eye).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        let up = right.cross(forward);
        let height = (camera.fov_degrees.to_radians() * 0.5).tan() * 2.0;
        let target = eye + forward * 2.0;
        let corners = [
            target + up * height - right * height * 1.6,
            target + up * height + right * height * 1.6,
            target - up * height + right * height * 1.6,
            target - up * height - right * height * 1.6,
        ];
        for i in 0..4 {
            if let Some(a) = project(vp, corners[i]) {
                painter.line_segment([center, screen(a)], stroke);
                if let Some(b) = project(vp, corners[(i + 1) % 4]) {
                    painter.line_segment([screen(a), screen(b)], stroke);
                }
            }
        }
    }
}

/// Editor-only bounds outline: no change to materials or saved transforms.
fn draw_selection(
    painter: &egui::Painter,
    rect: egui::Rect,
    vp: Mat4,
    model: Mat4,
    bounds: Bounds,
) {
    let corners: [Option<egui::Pos2>; 8] = std::array::from_fn(|index| {
        let p = Vec3::new(
            if index & 1 == 0 {
                bounds.min.x
            } else {
                bounds.max.x
            },
            if index & 2 == 0 {
                bounds.min.y
            } else {
                bounds.max.y
            },
            if index & 4 == 0 {
                bounds.min.z
            } else {
                bounds.max.z
            },
        );
        let uv = project(vp, model.transform_point3(p))?;
        Some(rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height()))
    });
    let stroke = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(240, 162, 55));
    for (index, start) in corners.iter().enumerate() {
        for axis in [1, 2, 4] {
            if index & axis == 0 {
                if let (Some(a), Some(b)) = (*start, corners[index | axis]) {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orbit_and_grid_are_bounded_and_valid() {
        let mut orbit = Orbit::default();
        orbit.rotate(1e5, 1e5);
        orbit.zoom(1e5);
        orbit.pan(500.0, 100.0, 400.0);
        assert!(orbit.camera().view_projection(1.7).is_ok());
        assert_eq!(grid_instances().len(), 82);
        assert_eq!(provider().unwrap().info().role, SCENE_ROLE);
    }
}
