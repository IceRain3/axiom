#![forbid(unsafe_code)]

use axiom_assets::{Asset, AssetStore};
use axiom_core::{Error, Result};
use axiom_editor::{hierarchy_rows, Editor};
use axiom_render::{
    gpu3d::Renderer3d,
    scene3d::{Camera3d, Instance3d},
};
use axiom_scene::{Node, Scene};
use egui::{Color32, Context, Rect};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

struct Batch {
    asset: Arc<Asset>,
    handle: u32,
    instances: Vec<Instance3d>,
}

struct Desktop {
    editor: Editor,
    assets: BTreeMap<String, Batch>,
    selected: Option<u32>,
    collapsed: BTreeSet<u32>,
    draft: Option<Node>,
    parent_choices: bool,
    asset_choices: bool,
    status: String,
    save_path: String,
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
    fn new(root: &Path, path: &Path) -> Result<Self> {
        let scene = Scene::load(path)?;
        let mut store = AssetStore::default();
        let mut assets = BTreeMap::new();
        for (node, _) in scene.iter() {
            if let Some(path) = &node.asset {
                if !assets.contains_key(path) {
                    let id = store.load(root, Path::new(path))?;
                    assets.insert(
                        path.clone(),
                        Batch {
                            asset: store.get(id)?,
                            handle: 0,
                            instances: Vec::new(),
                        },
                    );
                }
            }
        }
        if assets.len() > 16 {
            return Err(Error("too many scene assets".into()));
        }
        let context = Context::default();
        context.set_visuals(egui::Visuals::dark());
        Ok(Self {
            editor: Editor::new(scene),
            assets,
            selected: None,
            collapsed: BTreeSet::new(),
            draft: None,
            parent_choices: false,
            asset_choices: false,
            status: "Scene loaded".into(),
            save_path: "edited-scene.json".into(),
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

    fn ui(&mut self, ctx: &Context) {
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("AXIOM");
                ui.label(concat!("EDITOR  /  ", env!("CARGO_PKG_VERSION")));
                ui.separator();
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
                    "Unsaved changes"
                } else {
                    "Saved state"
                });
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&self.status);
                ui.separator();
                ui.label("Save as:");
                ui.text_edit_singleline(&mut self.save_path);
                if ui.button("Save new file").clicked() {
                    let result = self.editor.save_as(Path::new(&self.save_path));
                    self.report(result, "Scene saved");
                }
            });
        });

        egui::SidePanel::left("hierarchy")
            .default_width(220.0)
            .show(ctx, |ui| {
                ui.heading("Hierarchy");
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
                ui.heading("Inspector");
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
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::drag());
                self.viewport = rect;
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
                    "PERSPECTIVE  /  Drag: orbit · Scroll: zoom",
                    egui::FontId::proportional(13.0),
                    Color32::LIGHT_GRAY,
                );
            });
    }

    fn draw(&mut self) -> Result<()> {
        let window = self.window.as_ref().unwrap().clone();
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let raw = self.input.as_mut().unwrap().take_egui_input(&window);
        let context = self.context.clone();
        let output = context.run(raw, |ctx| self.ui(ctx));
        self.input
            .as_mut()
            .unwrap()
            .handle_platform_output(&window, output.platform_output);
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        let renderer = self.renderer.as_mut().unwrap();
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
        for batch in self.assets.values_mut() {
            batch.instances.clear();
        }
        for (node, matrix) in self.editor.scene().iter() {
            if let Some(path) = &node.asset {
                let batch = self
                    .assets
                    .get_mut(path)
                    .ok_or_else(|| Error("missing scene asset".into()))?;
                let color = if self.selected == Some(node.id) {
                    [1.0, 0.9, 0.35, 1.0]
                } else {
                    batch.asset.material.tint
                };
                batch.instances.push(Instance3d {
                    model: matrix.to_cols_array_2d(),
                    color,
                });
            }
        }
        let batches: Vec<_> = self
            .assets
            .values()
            .map(|batch| (batch.handle, batch.instances.as_slice()))
            .collect();
        let camera = Camera3d {
            eye: [
                self.angle.cos() * self.elevation.cos() * self.distance,
                self.elevation.sin() * self.distance,
                self.angle.sin() * self.elevation.cos() * self.distance,
            ],
            ..Camera3d::default()
        };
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
        let _ = self
            .input
            .as_mut()
            .unwrap()
            .on_window_event(&window, &event);
        match event {
            WindowEvent::CloseRequested => {
                if self.editor.dirty() {
                    eprintln!("Closing editor with unsaved changes; source file was not modified.");
                }
                event_loop.exit();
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
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let (root, path) = match args.as_slice() {
        [] => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            Path::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/scenes/demo.json"
            )),
        ),
        [root, path] => (Path::new(root), Path::new(path)),
        _ => return Err("usage: axiom-editor [asset-root scene.json]".into()),
    };
    let mut desktop = Desktop::new(root, path)?;
    EventLoop::new()?.run_app(&mut desktop)?;
    if let Some(error) = desktop.error {
        return Err(error.into());
    }
    Ok(())
}
