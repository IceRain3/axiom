//! Replaceable Inspector panel backed by the authoritative project selection.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use crate::system_camera::CameraDriver;
use crate::system_colliders::ColliderDriver;
use crate::system_scripts::ScriptDriver;
use crate::system_materials::MaterialDriver;
use axiom_core::{Plugin, PluginContext, Provider, Requirement, Result};

pub const INSPECTOR_ROLE: &str = "inspector";
pub const INSPECTOR_REVISION: u32 = 2;
pub static INSPECTOR_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

pub trait InspectorView {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession);
    fn set_camera_driver(&mut self, _driver: CameraDriver) {}
    fn set_collider_driver(&mut self, _driver: ColliderDriver) {}
    fn set_script_driver(&mut self, _driver: ScriptDriver) {}
    fn set_material_driver(&mut self, _driver: MaterialDriver) {}
}

#[derive(Clone, Copy)]
pub struct InspectorDriver {
    pub create: fn() -> Box<dyn InspectorView>,
}

pub struct SystemInspector;
impl Plugin for SystemInspector {
    fn name(&self) -> &'static str {
        INSPECTOR_ROLE
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(InspectorDriver {
            create: || Box::new(Inspector::default()),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemInspector,
        INSPECTOR_REVISION,
        "system_inspector",
        6,
        &INSPECTOR_REQUIREMENTS,
    )
}

#[derive(Default)]
struct Inspector {
    key: Option<(u64, u32)>,
    name: String,
    committed_name: String,
    error: String,
    camera: Option<CameraDriver>,
    collider: Option<ColliderDriver>,
    scripts: Option<ScriptDriver>,
    materials: Option<MaterialDriver>,
}

fn vector(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3], speed: f64) -> bool {
    ui.label(label);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let width = ((ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0).max(38.0);
        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(values.iter_mut()) {
            changed |= ui
                .add_sized(
                    [width, 20.0],
                    egui::DragValue::new(value).speed(speed).prefix(axis),
                )
                .changed();
        }
    });
    changed
}

impl Inspector {
    /// The only component-add entry point. Provider hooks contribute menu
    /// entries, never separate add controls in their component inspectors.
    fn add_component(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) {
        ui.separator();
        ui.vertical_centered(|ui| {
            ui.menu_button("Add Component", |ui| {
                ui.set_min_width(180.0);
                if let Some(driver) = self.collider {
                    match (driver.add_menu)(ui, session, id) {
                        Ok(true) => {
                            self.error.clear();
                            ui.ctx().request_repaint();
                            return;
                        }
                        Ok(false) => {}
                        Err(error) => {
                            self.error = error.to_string();
                            ui.ctx().request_repaint();
                            return;
                        }
                    }
                }
                if let Some(driver) = self.scripts {
                    if self.collider.is_some() {
                        ui.separator();
                    }
                    match (driver.add_menu)(ui, session, id) {
                        Ok(true) => {
                            self.error.clear();
                            ui.ctx().request_repaint();
                        }
                        Ok(false) => {}
                        Err(error) => {
                            self.error = error.to_string();
                            ui.ctx().request_repaint();
                        }
                    }
                }
                if self.collider.is_none() && self.scripts.is_none() {
                    ui.label("No component providers available");
                }
            });
        });
    }
}

impl InspectorView for Inspector {
    fn set_camera_driver(&mut self, driver: CameraDriver) {
        self.camera = Some(driver);
    }

    fn set_collider_driver(&mut self, driver: ColliderDriver) {
        self.collider = Some(driver);
    }

    fn set_script_driver(&mut self, driver: ScriptDriver) {
        self.scripts = Some(driver);
    }

    fn set_material_driver(&mut self, driver: MaterialDriver) {
        self.materials = Some(driver);
    }

    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession) {
        let node = session
            .selected()
            .and_then(|id| {
                session
                    .project()
                    .scene
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
            })
            .cloned();
        let Some(node) = node else {
            self.key = None;
            self.error.clear();
            if let Some(file) = session.selected_file() {
                ui.strong(
                    file.relative_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                );
                ui.label(file.relative_path.display().to_string());
                ui.label(format!("{} bytes", file.size));
                let path = file.relative_path.clone();
                if let Some(driver) = self.scripts {
                    if let Err(error) = (driver.inspect_file)(ui, session, &path) {
                        ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                    }
                }
            }
            ui.separator();
            ui.vertical_centered(|ui| {
                ui.add_enabled(false, egui::Button::new("Add Component"))
                    .on_disabled_hover_text("Select a scene object to add a component");
            });
            return;
        };
        let key = (session.document_generation(), node.id);
        if self.key != Some(key) || self.committed_name != node.name {
            self.key = Some(key);
            self.name = node.name.clone();
            self.committed_name = node.name.clone();
            self.error.clear();
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .id_salt(("node_name", key))
                        .desired_width(f32::INFINITY),
                );
                let commit_name = response.lost_focus()
                    || (response.has_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                let mut transform = node.transform;
                let mut changed = false;
                egui::CollapsingHeader::new("Transform")
                    .default_open(true)
                    .show(ui, |ui| {
                        changed |= vector(ui, "Position", &mut transform.translation, 0.05);
                        let mut degrees = transform.rotation.map(f32::to_degrees);
                        if vector(ui, "Rotation", &mut degrees, 0.5) {
                            transform.rotation = degrees.map(f32::to_radians);
                            changed = true;
                        }
                        ui.label("Scale");
                        changed |= ui
                            .add_sized(
                                [ui.available_width(), 20.0],
                                egui::DragValue::new(&mut transform.scale)
                                    .speed(0.01)
                                    .range(0.001..=1000.0),
                            )
                            .changed();
                    });
                if changed || (commit_name && self.name != node.name) {
                    let name = if commit_name {
                        self.name.clone()
                    } else {
                        node.name.clone()
                    };
                    match session.edit_node(node.id, name.clone(), transform) {
                        Ok(()) => {
                            self.committed_name = name;
                            self.error.clear();
                            ui.ctx().request_repaint();
                        }
                        Err(error) => {
                            self.error = error.to_string();
                            if commit_name {
                                self.name = node.name.clone();
                            }
                        }
                    }
                }
                if let Some(driver) = self.camera {
                    if let Err(error) = (driver.inspect)(ui, session, node.id) {
                        self.error = error.to_string();
                    }
                }
                if let Some(asset) = &node.asset {
                    ui.separator();
                    egui::CollapsingHeader::new("Mesh")
                        .default_open(true)
                        .show(ui, |ui| {
                            let name = axiom_assets::builtin::Primitive::from_path(
                                std::path::Path::new(asset),
                            )
                            .map_or_else(|| asset.as_str(), |primitive| primitive.name());
                            ui.label(name);
                        });
                }
                if let Some(driver) = self.materials {
                    if let Err(error) = (driver.inspect)(ui, session, node.id) {
                        self.error = error.to_string();
                    }
                }
                if let Some(driver) = self.collider {
                    if let Err(error) = (driver.inspect)(ui, session, node.id) {
                        self.error = error.to_string();
                    }
                }
                if let Some(driver) = self.scripts {
                    if let Err(error) = (driver.inspect)(ui, session, node.id) {
                        self.error = error.to_string();
                    }
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
                self.add_component(ui, session, node.id);
            });
    }
}
