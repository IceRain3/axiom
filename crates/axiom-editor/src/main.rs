#![forbid(unsafe_code)]

use axiom_animation::{Clip, Player};
use axiom_assets::{catalog::Catalog, Asset, AssetStore, MaterialSettings, MAX_ASSETS};
mod animation_ui;
mod appearance_ui;
mod browser_ui;
mod control;
use axiom_core::{Error, Result};
use axiom_editor::{
    appearance::Appearance,
    hierarchy_rows,
    live::Visual,
    project::{Project, View},
    viewport::{adjust, project, Bounds, Mode, Ray},
    Editor,
};
use axiom_game::{Game, Input, Rules, FIXED_DT};
use axiom_render::{
    environment::EnvironmentSettings,
    gpu3d::Renderer3d,
    lighting::LightRig,
    postprocess::PostSettings,
    scene3d::{Camera3d, Instance3d},
};
use axiom_scene::{Node, Scene};
use egui::{Color32, Context, Pos2, Rect};
use glam::{Mat4, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

struct Batch {
    asset: Arc<Asset>,
    settings: MaterialSettings,
    handle: u32,
    bounds: Bounds,
    instances: Vec<Instance3d>,
}

struct GizmoHandle {
    axis: usize,
    start: Pos2,
    end: Pos2,
    units_per_point: f32,
}

struct GizmoDrag {
    node: Node,
    mode: Mode,
    axis: usize,
    start: Pos2,
    direction: egui::Vec2,
    units_per_point: f32,
    candidate: Option<Node>,
}

struct Desktop {
    editor: Editor,
    control: Option<control::Control>,
    rules: Option<Rules>,
    play: Option<Game>,
    play_last: Instant,
    play_accumulator: f64,
    show_performance: bool,
    culling: bool,
    shadows: bool,
    light_rig: LightRig,
    show_appearance: bool,
    appearance_asset: Option<String>,
    appearance_path: String,
    post: PostSettings,
    environment: EnvironmentSettings,
    normal_mapping: bool,
    local_enabled: bool,
    frame_ms: f64,
    last_frame: Instant,
    ui_ms: f64,
    extraction_ms: f64,
    simulation_ms: f64,
    cube_instances: Vec<Instance3d>,
    mode: Mode,
    drag: Option<GizmoDrag>,
    preview: Option<Scene>,
    animation: Option<Player>,
    animation_pose: Option<Scene>,
    animation_last: Instant,
    show_animation: bool,
    assets: BTreeMap<String, Batch>,
    asset_root: PathBuf,
    asset_store: AssetStore,
    catalog: Catalog,
    show_browser: bool,
    asset_search: String,
    browser_selection: Option<String>,
    selected: Option<u32>,
    collapsed: BTreeSet<u32>,
    draft: Option<Node>,
    parent_choices: bool,
    asset_choices: bool,
    status: String,
    save_path: String,
    project_path: String,
    angle: f32,
    elevation: f32,
    distance: f32,
    viewport: Rect,
    context: Context,
    input: Option<egui_winit::State>,
    painter: Option<egui_wgpu::Renderer>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer3d>,
    error: Option<Error>,
}

impl Desktop {
    fn new(root: &Path, path: &Path, rules: Option<Rules>) -> Result<Self> {
        Self::from_scene(root, Scene::load(path)?, rules, &[])
    }

    fn from_scene(
        root: &Path,
        scene: Scene,
        rules: Option<Rules>,
        extra_assets: &[String],
    ) -> Result<Self> {
        let paths: BTreeSet<_> = scene
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.asset.as_ref())
            .chain(extra_assets.iter())
            .cloned()
            .collect();
        if paths.len() > MAX_ASSETS {
            return Err(Error("too many scene assets".into()));
        }
        let mut store = AssetStore::default();
        let mut assets = BTreeMap::new();
        for path in paths {
            let id = store.load(root, Path::new(&path))?;
            let asset = store.get(id)?;
            let bounds =
                Bounds::from_positions(asset.mesh.vertices.iter().map(|vertex| vertex.position))
                    .ok_or_else(|| Error("asset has no valid bounds".into()))?;
            assets.insert(
                path,
                Batch {
                    settings: MaterialSettings::from_manifest(&asset.material),
                    asset,
                    handle: 0,
                    bounds,
                    instances: Vec::new(),
                },
            );
        }
        let context = Context::default();
        context.set_visuals(egui::Visuals::dark());
        Ok(Self {
            editor: Editor::new(scene),
            control: None,
            rules,
            play: None,
            play_last: Instant::now(),
            play_accumulator: 0.0,
            show_performance: false,
            culling: true,
            shadows: false,
            light_rig: LightRig::default(),
            show_appearance: false,
            appearance_asset: None,
            appearance_path: "appearance.json".into(),
            post: PostSettings::default(),
            environment: EnvironmentSettings::default(),
            normal_mapping: true,
            local_enabled: true,
            frame_ms: 0.0,
            last_frame: Instant::now(),
            ui_ms: 0.0,
            extraction_ms: 0.0,
            simulation_ms: 0.0,
            cube_instances: Vec::new(),
            mode: Mode::Move,
            drag: None,
            preview: None,
            animation: None,
            animation_pose: None,
            animation_last: Instant::now(),
            show_animation: false,
            assets,
            asset_root: root
                .canonicalize()
                .map_err(|error| Error(error.to_string()))?,
            asset_store: store,
            catalog: Catalog::default(),
            show_browser: false,
            asset_search: String::new(),
            browser_selection: None,
            selected: None,
            collapsed: BTreeSet::new(),
            draft: None,
            parent_choices: false,
            asset_choices: false,
            status: "Scene loaded".into(),
            save_path: "edited-scene.json".into(),
            project_path: "edited.ascene".into(),
            angle: 0.7,
            elevation: 0.48,
            distance: 19.0,
            viewport: Rect::NOTHING,
            context,
            input: None,
            painter: None,
            window: None,
            renderer: None,
            error: None,
        })
    }

    fn select(&mut self, id: Option<u32>) {
        self.drag = None;
        self.preview = None;
        self.parent_choices = false;
        self.asset_choices = false;
        self.draft = id.and_then(|id| {
            self.editor
                .scene()
                .document()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .cloned()
        });
        self.selected = self.draft.as_ref().map(|node| node.id);
        if let Some(path) = self.draft.as_ref().and_then(|node| node.asset.as_ref()) {
            self.appearance_asset = Some(path.clone());
        }
        let mut parent = self.draft.as_ref().and_then(|node| node.parent);
        while let Some(id) = parent {
            self.collapsed.remove(&id);
            parent = self
                .editor
                .scene()
                .document()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .and_then(|node| node.parent);
        }
    }

    fn refresh_catalog(&mut self) -> Result<()> {
        self.catalog = Catalog::scan(&self.asset_root)?;
        Ok(())
    }

    fn load_browser_asset(&mut self, path: &str) -> Result<()> {
        if self.assets.contains_key(path) {
            return Ok(());
        }
        if self.assets.len() >= MAX_ASSETS {
            return Err(Error("asset limit reached; reopen a smaller scene".into()));
        }
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Error("renderer not ready".into()))?;
        let id = self.asset_store.load(&self.asset_root, Path::new(path))?;
        let asset = self.asset_store.get(id)?;
        let bounds =
            Bounds::from_positions(asset.mesh.vertices.iter().map(|vertex| vertex.position))
                .ok_or_else(|| Error("asset has no valid bounds".into()))?;
        let handle = renderer.upload_asset(&asset)?;
        self.assets.insert(
            path.to_owned(),
            Batch {
                settings: MaterialSettings::from_manifest(&asset.material),
                asset,
                handle,
                bounds,
                instances: Vec::new(),
            },
        );
        Ok(())
    }

    fn visual(&self) -> Visual {
        Visual {
            materials: self
                .assets
                .iter()
                .map(|(path, batch)| (path.clone(), batch.settings))
                .collect(),
            lighting: self.light_rig.clone(),
            post: self.post,
            environment: self.environment,
            shadows: self.shadows,
            local_enabled: self.local_enabled,
            normal_mapping: self.normal_mapping,
        }
    }

    fn apply_visual(&mut self, visual: &Visual) {
        for (path, settings) in &visual.materials {
            if let Some(batch) = self.assets.get_mut(path) {
                batch.settings = *settings;
            }
        }
        self.light_rig = visual.lighting.clone();
        self.post = visual.post;
        self.environment = visual.environment;
        self.shadows = visual.shadows;
        self.local_enabled = visual.local_enabled;
        self.normal_mapping = visual.normal_mapping;
    }

    fn project(&self) -> Project {
        Project {
            version: 1,
            scene: self.editor.scene().document().clone(),
            high_id: self.editor.high_id(),
            empty_nodes: Default::default(),
            cameras: Default::default(),
            scripts: Default::default(),
            surfaces: Default::default(),
            visual: self.visual(),
            view: View {
                angle: self.angle,
                elevation: self.elevation,
                distance: self.distance,
                culling: self.culling,
            },
            rules: self.rules.clone(),
            animation: self.animation.as_ref().map(|player| player.clip().clone()),
            plugin_data: Default::default(),
        }
    }

    fn save_project(&self, path: &Path) -> Result<()> {
        self.project().save_new(path, &self.appearance_assets())
    }

    fn open_project(root: &Path, project: Project) -> Result<Self> {
        if !project.surfaces.is_empty() || !project.scripts.is_empty() {
            return Err(Error(
                "open component-based materials and scripts in the main editor".into(),
            ));
        }
        if !project.empty_nodes.is_empty() {
            return Err(Error(
                "explicit empty objects require the current authoring editor".into(),
            ));
        }
        let scene = project.validated_scene()?;
        let paths: Vec<_> = project.visual.materials.keys().cloned().collect();
        let mut desktop = Self::from_scene(root, scene, project.rules, &paths)?;
        project.visual.validate(&desktop.appearance_assets())?;
        desktop.apply_visual(&project.visual);
        desktop.editor = Editor::with_high_id(
            Scene::new(desktop.editor.scene().document().clone())?,
            project.high_id,
        )?;
        desktop.angle = project.view.angle;
        desktop.elevation = project.view.elevation;
        desktop.distance = project.view.distance;
        desktop.culling = project.view.culling;
        if let Some(clip) = project.animation {
            desktop.animation = Some(Player::new(clip, desktop.editor.scene())?);
            desktop.show_animation = true;
        }
        desktop.status = "Project loaded".into();
        Ok(desktop)
    }

    fn appearance_assets(&self) -> BTreeMap<String, bool> {
        self.assets
            .iter()
            .map(|(path, batch)| (path.clone(), batch.asset.normal_texture.is_some()))
            .collect()
    }

    fn appearance(&self) -> Appearance {
        let referenced: BTreeSet<_> = self
            .editor
            .scene()
            .document()
            .nodes
            .iter()
            .filter_map(|node| node.asset.as_deref())
            .collect();
        Appearance {
            version: 1,
            materials: self
                .assets
                .iter()
                .filter(|(path, _)| referenced.contains(path.as_str()))
                .map(|(path, batch)| (path.clone(), batch.settings))
                .collect(),
            lighting: self.light_rig.clone(),
        }
    }

    fn load_appearance(&mut self, path: &Path) -> Result<()> {
        let appearance = Appearance::load(path, &self.appearance_assets())?;
        for (path, settings) in appearance.materials {
            if let Some(batch) = self.assets.get_mut(&path) {
                batch.settings = settings;
            }
        }
        self.light_rig = appearance.lighting;
        Ok(())
    }

    fn report(&mut self, result: Result<()>, success: &str) {
        self.status = match result {
            Ok(()) => success.into(),
            Err(error) => error.to_string(),
        };
    }

    fn add(&mut self, asset: Option<String>) {
        match self.editor.add(self.selected, asset) {
            Ok(id) => {
                self.select(Some(id));
                self.status = "Node added".into();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn camera(&self) -> Camera3d {
        if self.play.is_some() {
            Camera3d {
                eye: [10.0, 17.0, 19.0],
                target: [0.0; 3],
                fov_degrees: 44.0,
            }
        } else {
            Camera3d {
                eye: [
                    self.angle.cos() * self.elevation.cos() * self.distance,
                    self.elevation.sin() * self.distance,
                    self.angle.sin() * self.elevation.cos() * self.distance,
                ],
                ..Camera3d::default()
            }
        }
    }

    fn toggle_play(&mut self) {
        self.drag = None;
        self.preview = None;
        if self.play.take().is_some() {
            self.select(self.selected);
            self.status = "Play stopped; authoring scene unchanged".into();
        } else if let Some(rules) = &self.rules {
            match Game::new(self.editor.scene(), rules) {
                Ok(game) => {
                    self.play = Some(game);
                    self.play_last = Instant::now();
                    self.play_accumulator = 0.0;
                    self.status = "Play mode: WASD to move".into();
                }
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    fn tick_play(&mut self, ctx: &Context) {
        let Some(game) = &mut self.play else {
            return;
        };
        let now = Instant::now();
        let elapsed = now.duration_since(self.play_last).as_secs_f64().min(0.1);
        self.play_last = now;
        let input = ctx.input(|i| {
            if !i.focused {
                Input::default()
            } else {
                Input {
                    left: i.key_down(egui::Key::A),
                    right: i.key_down(egui::Key::D),
                    forward: i.key_down(egui::Key::W),
                    backward: i.key_down(egui::Key::S),
                }
            }
        });
        self.play_accumulator += elapsed;
        while self.play_accumulator >= FIXED_DT {
            if let Err(error) = game.step(input) {
                self.status = error.to_string();
                self.play = None;
                return;
            }
            self.play_accumulator -= FIXED_DT;
        }
    }

    fn proxy_matrix(&self, id: u32, matrix: Mat4) -> Option<Mat4> {
        let spec = self
            .rules
            .as_ref()?
            .bodies
            .iter()
            .find(|spec| spec.node == id)?;
        Some(Mat4::from_scale_rotation_translation(
            Vec3::from_array(spec.half_extents) * 2.0,
            glam::Quat::IDENTITY,
            matrix.w_axis.truncate(),
        ))
    }

    fn pick(&self, rect: Rect, point: Pos2) -> Option<u32> {
        let vp = self
            .camera()
            .view_projection(rect.width() / rect.height())
            .ok()?;
        let uv = Vec2::new(
            (point.x - rect.min.x) / rect.width(),
            (point.y - rect.min.y) / rect.height(),
        );
        let ray = Ray::from_viewport(vp, uv)?;
        ray.pick(self.editor.scene().iter().filter_map(|(node, matrix)| {
            if let Some(path) = &node.asset {
                Some((node.id, *matrix, self.assets.get(path)?.bounds))
            } else {
                Some((node.id, self.proxy_matrix(node.id, *matrix)?, Bounds::CUBE))
            }
        }))
    }

    fn handles(&self, rect: Rect) -> Vec<GizmoHandle> {
        let Some(node) = self.selected.and_then(|id| {
            self.editor
                .scene()
                .document()
                .nodes
                .iter()
                .find(|node| node.id == id)
        }) else {
            return Vec::new();
        };
        let Ok(matrix) = self.editor.scene().world_matrix(node.id) else {
            return Vec::new();
        };
        let parent = node
            .parent
            .and_then(|id| self.editor.scene().world_matrix(id).ok())
            .unwrap_or(Mat4::IDENTITY);
        let Ok(vp) = self.camera().view_projection(rect.width() / rect.height()) else {
            return Vec::new();
        };
        let screen = |p: Vec3| {
            project(vp, p)
                .map(|uv| rect.min + egui::vec2(uv.x * rect.width(), uv.y * rect.height()))
        };
        let origin = matrix.w_axis.truncate();
        let Some(start) = screen(origin) else {
            return Vec::new();
        };
        let mut handles = Vec::new();
        for (axis, basis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
            let Some(point) = screen(origin + parent.transform_vector3(basis)) else {
                continue;
            };
            let delta = point - start;
            let length = delta.length();
            if length >= 2.0 {
                handles.push(GizmoHandle {
                    axis,
                    start,
                    end: start + delta / length * 64.0,
                    units_per_point: 1.0 / length,
                });
            }
        }
        handles
    }

    fn preview_drag(&mut self, point: Pos2) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        let distance = (point - drag.start).dot(drag.direction);
        let delta = if drag.mode == Mode::Move {
            distance * drag.units_per_point
        } else {
            distance * 0.01
        };
        let mut node = drag.node.clone();
        node.transform = adjust(node.transform, drag.mode, drag.axis, delta);
        let mut document = self.editor.scene().document().clone();
        if let Some(target) = document
            .nodes
            .iter_mut()
            .find(|target| target.id == node.id)
        {
            *target = node.clone();
            if let Ok(scene) = Scene::new(document) {
                self.preview = Some(scene);
                drag.candidate = Some(node);
                return;
            }
        }
        self.preview = None;
        drag.candidate = None;
    }

    fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        self.viewport = rect;
        if self.play.is_some() {
            ui.painter().text(
                rect.left_top() + egui::vec2(12.0, 12.0),
                egui::Align2::LEFT_TOP,
                "PLAY MODE / WASD",
                egui::FontId::proportional(14.0),
                Color32::LIGHT_GRAY,
            );
            return;
        }
        if self.animation_pose.is_some() {
            if response.dragged() {
                let delta = ui.input(|i| i.pointer.delta());
                self.angle = (self.angle - delta.x * 0.008).rem_euclid(std::f32::consts::TAU);
                self.elevation = (self.elevation + delta.y * 0.006).clamp(0.08, 1.45);
            }
            if response.hovered() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                self.distance = (self.distance * (-scroll * 0.003).exp()).clamp(2.0, 100.0);
            }
            ui.painter().text(
                rect.left_top() + egui::vec2(12.0, 12.0),
                egui::Align2::LEFT_TOP,
                "ANIMATION PREVIEW / Drag: orbit / Scroll: zoom",
                egui::FontId::proportional(14.0),
                Color32::LIGHT_GRAY,
            );
            return;
        }
        let handles = self.handles(rect);
        if response.drag_started() {
            let start = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos());
            if let Some(start) = start {
                if let Some(handle) = handles
                    .iter()
                    .filter(|h| h.end.distance(start) <= 14.0)
                    .min_by(|a, b| a.end.distance(start).total_cmp(&b.end.distance(start)))
                {
                    if let Some(node) = self
                        .editor
                        .scene()
                        .document()
                        .nodes
                        .iter()
                        .find(|node| Some(node.id) == self.selected)
                    {
                        self.drag = Some(GizmoDrag {
                            node: node.clone(),
                            mode: self.mode,
                            axis: handle.axis,
                            start,
                            direction: (handle.end - handle.start).normalized(),
                            units_per_point: handle.units_per_point,
                            candidate: None,
                        });
                    }
                }
            }
        }
        if response.dragged() {
            if self.drag.is_some() {
                if let Some(point) = response.interact_pointer_pos() {
                    self.preview_drag(point);
                }
            } else {
                let delta = ui.input(|i| i.pointer.delta());
                self.angle = (self.angle - delta.x * 0.008).rem_euclid(std::f32::consts::TAU);
                self.elevation = (self.elevation + delta.y * 0.006).clamp(0.08, 1.45);
            }
        }
        if response.drag_stopped() {
            if let Some(drag) = self.drag.take() {
                self.preview = None;
                if let Some(node) = drag.candidate {
                    let result = self.editor.edit(node);
                    self.report(result, "Transform applied");
                    self.select(self.selected);
                }
            }
        }
        if response.clicked() {
            if let Some(point) = response.interact_pointer_pos() {
                let selected = self.pick(rect, point);
                self.select(selected);
            }
        }
        if response.hovered() && self.drag.is_none() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            self.distance = (self.distance * (-scroll * 0.003).exp()).clamp(2.0, 100.0);
        }
        let colors = [
            Color32::from_rgb(240, 85, 85),
            Color32::from_rgb(95, 220, 110),
            Color32::from_rgb(90, 150, 255),
        ];
        for handle in self.handles(rect) {
            let color = colors[handle.axis];
            let painter = ui.painter();
            painter.line_segment(
                [handle.start, handle.end],
                egui::Stroke::new(2.5_f32, color),
            );
            painter.circle_filled(handle.end, 6.0, color);
            painter.text(
                handle.end + egui::vec2(8.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                ["X", "Y", "Z"][handle.axis],
                egui::FontId::proportional(13.0),
                color,
            );
        }
        ui.painter().text(
            rect.left_top() + egui::vec2(12.0, 12.0),
            egui::Align2::LEFT_TOP,
            "Click: select / Drag: orbit / Drag axis: transform / Scroll: zoom",
            egui::FontId::proportional(13.0),
            Color32::LIGHT_GRAY,
        );
    }

    fn ui(&mut self, ctx: &Context) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("AXIOM");
                ui.label(concat!("EDITOR  /  ", env!("CARGO_PKG_VERSION")));
                ui.separator();
                ui.checkbox(&mut self.show_performance, "Stats");
                ui.checkbox(&mut self.show_appearance, "Appearance");
                if self.animation.is_some() {
                    ui.checkbox(&mut self.show_animation, "Animation");
                }
                if ui
                    .checkbox(&mut self.show_browser, "Asset Browser")
                    .changed()
                    && self.show_browser
                {
                    let result = self.refresh_catalog();
                    self.report(result, "Asset catalog refreshed");
                }
                ui.checkbox(&mut self.shadows, "Shadows");
                ui.checkbox(&mut self.normal_mapping, "Normal maps");
                ui.checkbox(&mut self.environment.enabled, "IBL");
                if self.environment.enabled {
                    ui.add(
                        egui::DragValue::new(&mut self.environment.intensity)
                            .speed(0.05)
                            .range(0.0..=4.0)
                            .prefix("IBL "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.environment.rotation_degrees)
                            .speed(1.0)
                            .range(-360.0..=360.0)
                            .suffix("°"),
                    );
                }
                ui.checkbox(&mut self.post.enabled, "HDR");
                if self.post.enabled {
                    ui.checkbox(&mut self.post.bloom, "Bloom");
                    ui.add(
                        egui::DragValue::new(&mut self.post.exposure_ev)
                            .speed(0.1)
                            .range(-4.0..=4.0)
                            .prefix("EV "),
                    );
                }
                if !self.light_rig.local.is_empty() {
                    ui.checkbox(&mut self.local_enabled, "Local lights");
                }
                let playing = self.play.is_some();
                if ui
                    .add_enabled(
                        self.animation_pose.is_none() && (playing || self.rules.is_some()),
                        egui::Button::new(if playing { "Stop" } else { "Play" }),
                    )
                    .clicked()
                {
                    self.toggle_play();
                }
                if let Some(game) = &self.play {
                    ui.label(format!(
                        "{}/{}  {}",
                        game.score(),
                        game.target(),
                        if game.won() { "YOU WIN!" } else { "WASD" }
                    ));
                    if let Some(event) = game.events().last() {
                        ui.label(format!("Event: {} @ tick {}", event.rule, event.tick));
                    }
                }
                ui.add_enabled_ui(self.play.is_none() && self.animation_pose.is_none(), |ui| {
                    ui.selectable_value(&mut self.mode, Mode::Move, "Move");
                    ui.selectable_value(&mut self.mode, Mode::Rotate, "Rotate");
                    ui.selectable_value(&mut self.mode, Mode::Scale, "Scale");
                    if ui
                        .add_enabled(self.editor.can_undo(), egui::Button::new("Undo"))
                        .clicked()
                    {
                        let result = self.editor.undo();
                        self.report(result, "Undo");
                        self.select(self.selected);
                    }
                    if ui
                        .add_enabled(self.editor.can_redo(), egui::Button::new("Redo"))
                        .clicked()
                    {
                        let result = self.editor.redo();
                        self.report(result, "Redo");
                        self.select(self.selected);
                    }
                    if ui.button("Add empty").clicked() {
                        self.add(None);
                    }
                    if ui.button("Reset camera").clicked() {
                        self.angle = 0.7;
                        self.elevation = 0.48;
                        self.distance = 19.0;
                    }
                    ui.separator();
                    ui.label(if self.editor.dirty() {
                        "Scene changed"
                    } else {
                        "Scene baseline"
                    });
                });
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.status);
                ui.separator();
                ui.label("Save as:");
                ui.text_edit_singleline(&mut self.save_path);
                if ui
                    .add_enabled(
                        self.play.is_none() && self.animation_pose.is_none(),
                        egui::Button::new("Save new file"),
                    )
                    .clicked()
                {
                    let result = self.editor.save_as(Path::new(&self.save_path));
                    self.report(result, "Scene saved");
                }
                ui.separator();
                ui.label("Project:");
                ui.text_edit_singleline(&mut self.project_path);
                if ui
                    .add_enabled(
                        self.play.is_none() && self.animation_pose.is_none() && self.drag.is_none(),
                        egui::Button::new("Save new project"),
                    )
                    .clicked()
                {
                    let result = self.save_project(Path::new(&self.project_path));
                    self.report(result, "Project snapshot saved");
                }
            });
        });

        egui::SidePanel::left("hierarchy")
            .default_width(220.0)
            .show(ctx, |ui| {
                ui.heading("Hierarchy");
                if self.play.is_some() || self.animation_pose.is_some() {
                    ui.disable();
                }
                ui.label(format!(
                    "{} nodes",
                    self.editor.scene().document().nodes.len()
                ));
                let mut selected = self.selected;
                egui::ScrollArea::vertical()
                    .id_salt("hierarchy_nodes")
                    .max_height(ui.available_height() * 0.67)
                    .show(ui, |ui| {
                        let rows = hierarchy_rows(self.editor.scene(), &self.collapsed);
                        let mut toggle = None;
                        for row in rows {
                            let node = row.node;
                            ui.push_id(node.id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(row.depth as f32 * 13.0);
                                    if row.has_children {
                                        let arrow = if self.collapsed.contains(&node.id) {
                                            "▶"
                                        } else {
                                            "▼"
                                        };
                                        if ui.small_button(arrow).clicked() {
                                            toggle = Some(node.id);
                                        }
                                    } else {
                                        ui.add_space(19.0);
                                    }
                                    let marker = if node.asset.is_some() { "◇" } else { "○" };
                                    if ui
                                        .selectable_label(
                                            selected == Some(node.id),
                                            format!("{marker} {}", node.name),
                                        )
                                        .clicked()
                                    {
                                        selected = Some(node.id);
                                    }
                                })
                            });
                        }
                        if let Some(id) = toggle {
                            if !self.collapsed.remove(&id) {
                                self.collapsed.insert(id);
                            }
                        }
                    });
                if selected != self.selected {
                    self.select(selected);
                }
                ui.separator();
                ui.heading("Assets");
                let mut add = None;
                egui::ScrollArea::vertical()
                    .id_salt("loaded_assets")
                    .show(ui, |ui| {
                        for (path, batch) in &self.assets {
                            ui.label(path);
                            ui.small(format!("{} triangles", batch.asset.mesh.indices.len() / 3));
                            if ui.small_button(format!("Add {path}")).clicked() {
                                add = Some(path.clone());
                            }
                        }
                    });
                if let Some(asset) = add {
                    self.add(Some(asset));
                }
            });

        egui::SidePanel::right("inspector")
            .default_width(270.0)
            .show(ctx, |ui| {
                if self.show_performance {
                    ui.heading("Performance");
                    ui.checkbox(&mut self.culling, "Frustum culling");
                    if let Some(renderer) = &self.renderer {
                        let stats = renderer.stats();
                        ui.label(format!(
                            "Frame: {:.2} ms ({:.0} FPS)",
                            self.frame_ms,
                            if self.frame_ms > 0.0 {
                                1000.0 / self.frame_ms
                            } else {
                                0.0
                            }
                        ));
                        ui.label(format!("UI + sim: {:.2} ms", self.ui_ms));
                        ui.label(format!("Simulation: {:.2} ms", self.simulation_ms));
                        ui.label(format!("Extraction: {:.2} ms", self.extraction_ms));
                        ui.label(format!("Acquire: {:.2} ms", stats.acquire_ms));
                        ui.label(format!("Cull + pack: {:.2} ms", stats.cull_ms));
                        ui.label(format!("Encode/submit: {:.2} ms", stats.encode_submit_ms));
                        ui.label(format!(
                            "GPU opaque: {}",
                            stats
                                .gpu_pass_ms
                                .map_or("n/a".into(), |ms| format!("{ms:.3} ms"))
                        ));
                        ui.label(format!("Visible: {}/{}", stats.visible, stats.submitted));
                        ui.label(format!(
                            "Draws: {} | upload: {} B",
                            stats.draw_calls, stats.uploaded_bytes
                        ));
                        ui.label(format!(
                            "Shadow draws: {} | upload: {} B",
                            stats.shadow_draw_calls, stats.shadow_uploaded_bytes
                        ));
                    }
                    ui.separator();
                }
                ui.heading("Inspector");
                if self.play.is_some() || self.animation_pose.is_some() {
                    ui.disable();
                }
                let Some(mut node) = self.draft.clone() else {
                    ui.label("Select a node in the hierarchy.");
                    return;
                };
                ui.label(format!("Node #{}", node.id));
                ui.label("Name");
                ui.text_edit_singleline(&mut node.name);
                ui.label("Local translation");
                for (axis, value) in ["X", "Y", "Z"]
                    .into_iter()
                    .zip(&mut node.transform.translation)
                {
                    ui.add(
                        egui::DragValue::new(value)
                            .speed(0.05)
                            .prefix(format!("{axis}: ")),
                    );
                }
                ui.label("Local rotation (radians)");
                for (axis, value) in ["X", "Y", "Z"]
                    .into_iter()
                    .zip(&mut node.transform.rotation)
                {
                    ui.add(
                        egui::DragValue::new(value)
                            .speed(0.02)
                            .prefix(format!("{axis}: ")),
                    );
                }
                ui.label("Uniform scale");
                ui.add(
                    egui::DragValue::new(&mut node.transform.scale)
                        .speed(0.02)
                        .range(0.001..=1000.0),
                );
                ui.separator();
                let parent_label = node.parent.map_or("Root".into(), |id| format!("#{id}"));
                if ui.button(format!("Parent: {parent_label}")).clicked() {
                    self.parent_choices = !self.parent_choices;
                    self.asset_choices = false;
                }
                if self.parent_choices {
                    egui::ScrollArea::vertical()
                        .id_salt(("parent_choices", node.id))
                        .max_height(140.0)
                        .show(ui, |ui| {
                            if ui.selectable_label(node.parent.is_none(), "Root").clicked() {
                                node.parent = None;
                                self.parent_choices = false;
                            }
                            for candidate in &self.editor.scene().document().nodes {
                                if candidate.id == node.id {
                                    break;
                                }
                                if ui
                                    .selectable_label(
                                        node.parent == Some(candidate.id),
                                        format!("{} #{}", candidate.name, candidate.id),
                                    )
                                    .clicked()
                                {
                                    node.parent = Some(candidate.id);
                                    self.parent_choices = false;
                                }
                            }
                        });
                }
                let asset_label = node.asset.as_deref().unwrap_or("Empty");
                if ui.button(format!("Asset: {asset_label}")).clicked() {
                    self.asset_choices = !self.asset_choices;
                    self.parent_choices = false;
                }
                if self.asset_choices {
                    egui::ScrollArea::vertical()
                        .id_salt(("asset_choices", node.id))
                        .max_height(120.0)
                        .show(ui, |ui| {
                            if ui.selectable_label(node.asset.is_none(), "Empty").clicked() {
                                node.asset = None;
                                self.asset_choices = false;
                            }
                            for path in self.assets.keys() {
                                if ui
                                    .selectable_label(node.asset.as_ref() == Some(path), path)
                                    .clicked()
                                {
                                    node.asset = Some(path.clone());
                                    self.asset_choices = false;
                                }
                            }
                        });
                }
                if let Ok(matrix) = self.editor.scene().world_matrix(node.id) {
                    let p = matrix.w_axis;
                    ui.label(format!("World: {:.2}, {:.2}, {:.2}", p.x, p.y, p.z));
                }
                ui.separator();
                if ui.button("Apply changes").clicked() {
                    let result = self.editor.edit(node.clone());
                    self.report(result, "Node updated");
                }
                self.draft = Some(node.clone());
                if ui.button("Revert draft").clicked() {
                    self.select(self.selected);
                }
                if ui.button("Delete leaf").clicked() {
                    let result = self.editor.delete_leaf(node.id);
                    if result.is_ok() {
                        self.select(None);
                    }
                    self.report(result, "Node deleted");
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| self.viewport_ui(ui));
        self.appearance_ui(ctx);
        self.browser_ui(ctx);
        self.animation_ui(ctx);
        let simulation_start = Instant::now();
        self.tick_play(ctx);
        self.simulation_ms = simulation_start.elapsed().as_secs_f64() * 1000.0;
    }

    fn draw(&mut self) -> Result<()> {
        let window = self.window.as_ref().unwrap().clone();
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let frame_start = Instant::now();
        self.frame_ms = frame_start.duration_since(self.last_frame).as_secs_f64() * 1000.0;
        self.last_frame = frame_start;
        let raw = self.input.as_mut().unwrap().take_egui_input(&window);
        let context = self.context.clone();
        let output = context.run(raw, |ctx| self.ui(ctx));
        self.input
            .as_mut()
            .unwrap()
            .handle_platform_output(&window, output.platform_output);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        self.ui_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        let camera = self.camera();
        let renderer = self.renderer.as_mut().unwrap();
        renderer.set_culling(self.culling);
        renderer.set_post_settings(self.post)?;
        renderer.set_environment(self.environment)?;
        renderer.set_normal_mapping(self.normal_mapping);
        renderer.set_lighting(self.light_rig.directional)?;
        renderer.set_local_lights(if self.local_enabled {
            &self.light_rig.local
        } else {
            &[]
        })?;
        renderer.set_shadows(axiom_render::shadows::ShadowSettings {
            enabled: self.shadows,
            ..Default::default()
        })?;
        let painter = self.painter.as_mut().unwrap();
        let [width, height] = renderer.size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: output.pixels_per_point,
        };
        let pixel =
            |v: f32, max: u32| (v * output.pixels_per_point).round().clamp(0.0, max as f32) as u32;
        let x = pixel(self.viewport.min.x, width).min(width - 1);
        let y = pixel(self.viewport.min.y, height).min(height - 1);
        let right = pixel(self.viewport.max.x, width).max(x + 1);
        let bottom = pixel(self.viewport.max.y, height).max(y + 1);
        for (id, delta) in &output.textures_delta.set {
            painter.update_texture(renderer.device(), renderer.queue(), *id, delta);
        }
        let extract_start = Instant::now();
        for batch in self.assets.values_mut() {
            renderer.set_material(batch.handle, batch.settings)?;
            batch.instances.clear();
        }
        self.cube_instances.clear();
        if let Some(game) = &self.play {
            for object in game.render_objects() {
                let mut color = object.tint;
                let instance = if let Some(path) = object.asset {
                    let batch = self
                        .assets
                        .get_mut(path)
                        .ok_or_else(|| Error("missing game asset".into()))?;
                    for (value, tint) in color.iter_mut().zip(batch.settings.tint) {
                        *value *= tint;
                    }
                    batch.instances.push(Instance3d {
                        model: object.matrix.to_cols_array_2d(),
                        color,
                    });
                    None
                } else {
                    Some(Instance3d {
                        model: object.matrix.to_cols_array_2d(),
                        color,
                    })
                };
                if let Some(instance) = instance {
                    self.cube_instances.push(instance);
                }
            }
        } else {
            let scene = self
                .animation_pose
                .as_ref()
                .or(self.preview.as_ref())
                .unwrap_or(self.editor.scene());
            for (node, matrix) in scene.iter() {
                let selected = self.selected == Some(node.id);
                if let Some(path) = &node.asset {
                    let batch = self
                        .assets
                        .get_mut(path)
                        .ok_or_else(|| Error("missing scene asset".into()))?;
                    let color =
                        if selected && !self.show_appearance && self.animation_pose.is_none() {
                            [1.0, 0.9, 0.35, 1.0]
                        } else {
                            batch.settings.tint
                        };
                    batch.instances.push(Instance3d {
                        model: matrix.to_cols_array_2d(),
                        color,
                    });
                } else if let Some(spec) = self
                    .rules
                    .as_ref()
                    .and_then(|rules| rules.bodies.iter().find(|spec| spec.node == node.id))
                {
                    let model = Mat4::from_scale_rotation_translation(
                        Vec3::from_array(spec.half_extents) * 2.0,
                        glam::Quat::IDENTITY,
                        matrix.w_axis.truncate(),
                    );
                    let color = if selected {
                        [1.0, 0.9, 0.35, 1.0]
                    } else if spec.dynamic {
                        [0.08, 0.65, 0.9, 1.0]
                    } else {
                        [0.15, 0.2, 0.28, 1.0]
                    };
                    self.cube_instances.push(Instance3d {
                        model: model.to_cols_array_2d(),
                        color,
                    });
                }
            }
        }
        let mut batches: Vec<_> = self
            .assets
            .values()
            .map(|batch| (batch.handle, batch.instances.as_slice()))
            .collect();
        batches.push((0, self.cube_instances.as_slice()));
        self.extraction_ms = extract_start.elapsed().as_secs_f64() * 1000.0;
        renderer.render_with_overlay(
            &batches,
            &camera,
            [x, y, right - x, bottom - y],
            |device, queue, encoder, view| {
                let extra = painter.update_buffers(device, queue, encoder, &jobs, &screen);
                queue.submit(extra);
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Axiom editor UI"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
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
                painter.render(&mut pass.forget_lifetime(), &jobs, &screen);
            },
        )?;
        for id in &output.textures_delta.free {
            painter.free_texture(id);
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
                            .with_title("Axiom Editor")
                            .with_inner_size(LogicalSize::new(1440.0, 900.0))
                            .with_min_inner_size(LogicalSize::new(800.0, 500.0)),
                    )
                    .map_err(|error| Error(error.to_string()))?,
            );
            let mut renderer = pollster::block_on(Renderer3d::new(window.clone()))?;
            for batch in self.assets.values_mut() {
                batch.handle = renderer.upload_asset(&batch.asset)?;
            }
            let input = egui_winit::State::new(
                self.context.clone(),
                egui::ViewportId::ROOT,
                window.as_ref(),
                Some(window.scale_factor() as f32),
                window.theme(),
                None,
            );
            let painter = egui_wgpu::Renderer::new(
                renderer.device(),
                renderer.surface_format(),
                None,
                1,
                false,
            );
            Ok((window, renderer, input, painter))
        })();
        match result {
            Ok((window, renderer, input, painter)) => {
                eprintln!("GPU: {}", renderer.adapter_name());
                self.renderer = Some(renderer);
                self.input = Some(input);
                self.painter = Some(painter);
                window.request_redraw();
                self.window = Some(window);
                self.service_control();
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
        self.service_control();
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
        let _ = self
            .input
            .as_mut()
            .unwrap()
            .on_window_event(&window, &event);
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                self.drag = None;
                self.preview = None;
            }
            WindowEvent::Resized(size) => self
                .renderer
                .as_mut()
                .unwrap()
                .resize(size.width, size.height),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error);
                    event_loop.exit();
                    return;
                }
            }
            _ => {}
        }
        if window.inner_size().width > 0 && window.inner_size().height > 0 {
            window.request_redraw();
        }
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut control_stdio = false;
    let mut hdr = false;
    let mut ibl = false;
    while let Some(arg) = args.last() {
        if arg == "--control-stdio" {
            control_stdio = true;
        } else if arg == "--hdr" {
            hdr = true;
        } else if arg == "--ibl" {
            ibl = true;
            hdr = true;
        } else {
            break;
        }
        args.pop();
    }
    let project_output = if args.len() >= 2 && args[args.len() - 2] == "--project-output" {
        let path = args.pop().expect("project output path");
        args.pop();
        Some(path)
    } else {
        None
    };
    let project_desktop = if let [root, flag, path] = args.as_slice() {
        if flag == "--project" {
            if hdr || ibl {
                return Err("project already contains HDR and IBL settings".into());
            }
            Some(Desktop::open_project(
                Path::new(root),
                Project::load(Path::new(path))?,
            )?)
        } else {
            None
        }
    } else {
        None
    };
    let mut desktop = if let Some(desktop) = project_desktop {
        desktop
    } else {
        let animation = if args.len() >= 2 && args[args.len() - 2] == "--animation" {
            let path = args.pop().expect("animation path");
            args.pop();
            Some(Clip::load(Path::new(&path))?)
        } else {
            None
        };
        let appearance = if args.len() >= 2 && args[args.len() - 2] == "--appearance" {
            let path = args.pop().expect("appearance path");
            args.pop();
            Some(path)
        } else {
            None
        };
        let light_rig = if args.len() >= 2 && args[args.len() - 2] == "--lights" {
            let path = args.pop().expect("lighting path");
            args.pop();
            LightRig::load(Path::new(&path))?
        } else {
            LightRig::default()
        };
        let (root, path, rules) =
        match args.as_slice() {
            [] => (
                Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
                Path::new(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/scenes/demo.json"
                )),
                None,
            ),
            [root, path] => (Path::new(root), Path::new(path), None),
            [root, path, rules] => (
                Path::new(root),
                Path::new(path),
                Some(Rules::load(Path::new(rules))?),
            ),
            _ => return Err(
                "usage: axiom-editor [asset-root scene.json [rules.json]] [--lights lights.json] [--appearance appearance.json] [--animation clip.json] [--hdr] [--ibl] [--control-stdio]; or axiom-editor <asset-root> --project <file> [--project-output <new-file>] [--control-stdio]"
                    .into(),
            ),
        };
        let mut desktop = Desktop::new(root, path, rules)?;
        desktop.light_rig = light_rig;
        if let Some(path) = appearance {
            desktop.load_appearance(Path::new(&path))?;
        }
        if let Some(clip) = animation {
            desktop.animation = Some(Player::new(clip, desktop.editor.scene())?);
            desktop.show_animation = true;
        }
        desktop.post.enabled = hdr;
        desktop.post.bloom = !ibl;
        desktop.environment.enabled = ibl;
        desktop
    };
    let event_loop = EventLoop::new()?;
    if control_stdio {
        desktop.control = Some(control::Control::start(event_loop.create_proxy())?);
        eprintln!("Live control enabled (trusted stdin / stdout JSONL)");
    }
    event_loop.run_app(&mut desktop)?;
    if let Some(error) = desktop.error.take() {
        return Err(error.into());
    }
    if let Some(path) = project_output {
        desktop.save_project(Path::new(&path))?;
        eprintln!("Project snapshot saved: {}", Path::new(&path).display());
    } else if desktop.editor.dirty() {
        eprintln!("Standalone scene has changes; source file was not modified. Project snapshots are saved separately.");
    }
    Ok(())
}
