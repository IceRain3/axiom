//! Live appearance controls; validate candidates before replacing host state.
use super::Desktop;
use axiom_assets::{MaterialSettings, PbrMaterial};
use axiom_render::lighting::{Lighting, LocalLight, SpotCone, MAX_LOCAL_LIGHTS};
use egui::{Context, Ui};
use std::path::Path;

fn rgb(ui: &mut Ui, color: &mut [f32; 3], max: f32) {
    for (name, value) in ["R", "G", "B"].into_iter().zip(color) {
        ui.add(egui::Slider::new(value, 0.0..=max).text(name));
    }
}

fn xyz(ui: &mut Ui, vector: &mut [f32; 3], max: f32) {
    ui.horizontal(|ui| {
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(vector) {
            ui.add(
                egui::DragValue::new(value)
                    .speed(0.05)
                    .range(-max..=max)
                    .prefix(axis),
            );
        }
    });
}

fn default_cone() -> SpotCone {
    SpotCone {
        direction: [0.0, -1.0, 0.0],
        inner_degrees: 15.0,
        outer_degrees: 30.0,
    }
}

fn material_ui(ui: &mut Ui, value: &mut MaterialSettings, has_normal: bool) {
    ui.label("Base color (linear RGB)");
    let mut color = [value.tint[0], value.tint[1], value.tint[2]];
    rgb(ui, &mut color, 1.0);
    value.tint[..3].copy_from_slice(&color);
    let mut pbr = value.pbr.is_some();
    if ui.checkbox(&mut pbr, "PBR material").changed() {
        value.pbr = pbr.then_some(PbrMaterial {
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
        });
    }
    if let Some(pbr) = &mut value.pbr {
        ui.add(egui::Slider::new(&mut pbr.metallic, 0.0..=1.0).text("Metallic"));
        ui.add(egui::Slider::new(&mut pbr.roughness, 0.045..=1.0).text("Roughness"));
        ui.label("Emission (linear RGB)");
        rgb(ui, &mut pbr.emissive, 16.0);
    }
    if has_normal {
        ui.add(egui::Slider::new(&mut value.normal_strength, 0.0..=2.0).text("Normal strength"));
        ui.checkbox(&mut value.normal_flip_y, "Flip normal Y");
    } else {
        ui.label("No normal texture");
    }
}

impl Desktop {
    pub(super) fn appearance_ui(&mut self, ctx: &Context) {
        if !self.show_appearance {
            return;
        }
        let mut open = self.show_appearance;
        egui::Window::new("Appearance")
            .open(&mut open)
            .default_width(345.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.play.is_none() && self.animation_pose.is_none(), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(560.0)
                        .show(ui, |ui| {
                            ui.heading("Shared material");
                            ui.label("Edits affect every instance of the asset.");
                            if self.appearance_asset.is_none() {
                                self.appearance_asset = self.assets.keys().next().cloned();
                            }
                            egui::ScrollArea::vertical()
                                .id_salt("appearance_assets")
                                .max_height(100.0)
                                .show(ui, |ui| {
                                    for path in self.assets.keys() {
                                        if ui
                                            .selectable_label(
                                                self.appearance_asset.as_ref() == Some(path),
                                                path,
                                            )
                                            .clicked()
                                        {
                                            self.appearance_asset = Some(path.clone());
                                        }
                                    }
                                });
                            if let Some(batch) = self
                                .appearance_asset
                                .as_ref()
                                .and_then(|path| self.assets.get_mut(path))
                            {
                                let mut candidate = batch.settings;
                                let has_normal = batch.asset.normal_texture.is_some();
                                material_ui(ui, &mut candidate, has_normal);
                                if ui.button("Reset material to source").clicked() {
                                    candidate =
                                        MaterialSettings::from_manifest(&batch.asset.material);
                                }
                                if candidate != batch.settings {
                                    match candidate.validate(has_normal) {
                                        Ok(()) => batch.settings = candidate,
                                        Err(error) => self.status = error.to_string(),
                                    }
                                }
                            }
                            ui.separator();
                            ui.heading("Lighting");
                            let mut rig = self.light_rig.clone();
                            ui.collapsing("Directional light", |ui| {
                                ui.label("Direction toward light");
                                xyz(ui, &mut rig.directional.direction, 1e5);
                                ui.add(
                                    egui::Slider::new(&mut rig.directional.intensity, 0.0..=32.0)
                                        .text("Intensity"),
                                );
                                rgb(ui, &mut rig.directional.color, 1.0);
                                if ui.button("Reset directional").clicked() {
                                    rig.directional = Lighting::default();
                                }
                            });
                            ui.checkbox(&mut self.local_enabled, "Enable local lights");
                            let mut remove = None;
                            for (index, light) in rig.local.iter_mut().enumerate() {
                                ui.push_id(index, |ui| {
                                    let kind = if light.cone.is_some() {
                                        "Spot"
                                    } else {
                                        "Point"
                                    };
                                    ui.collapsing(format!("{kind} light {}", index + 1), |ui| {
                                        ui.label("World position");
                                        xyz(ui, &mut light.position, 1e5);
                                        rgb(ui, &mut light.color, 1.0);
                                        ui.add(
                                            egui::Slider::new(&mut light.intensity, 0.0..=128.0)
                                                .text("Intensity"),
                                        );
                                        ui.add(
                                            egui::Slider::new(&mut light.range, 0.1..=1000.0)
                                                .logarithmic(true)
                                                .text("Range"),
                                        );
                                        let mut spot = light.cone.is_some();
                                        if ui.checkbox(&mut spot, "Spot cone").changed() {
                                            light.cone = spot.then(default_cone);
                                        }
                                        if let Some(cone) = &mut light.cone {
                                            ui.label("Direction from source");
                                            xyz(ui, &mut cone.direction, 1e5);
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut cone.inner_degrees,
                                                    1.0..=(cone.outer_degrees - 1.0).min(85.0),
                                                )
                                                .text("Inner angle"),
                                            );
                                            ui.add(
                                                egui::Slider::new(
                                                    &mut cone.outer_degrees,
                                                    (cone.inner_degrees + 1.0)..=89.0,
                                                )
                                                .text("Outer angle"),
                                            );
                                        }
                                        if ui.button("Remove light").clicked() {
                                            remove = Some(index);
                                        }
                                    });
                                });
                            }
                            if let Some(index) = remove {
                                rig.local.remove(index);
                            }
                            ui.horizontal(|ui| {
                                let room = rig.local.len() < MAX_LOCAL_LIGHTS;
                                let point = ui
                                    .add_enabled(room, egui::Button::new("Add point"))
                                    .clicked();
                                let spot = ui
                                    .add_enabled(room, egui::Button::new("Add spot"))
                                    .clicked();
                                if point || spot {
                                    rig.local.push(LocalLight {
                                        position: [0.0, 4.0, 0.0],
                                        color: [1.0; 3],
                                        intensity: 30.0,
                                        range: 10.0,
                                        cone: spot.then(default_cone),
                                    });
                                    self.local_enabled = true;
                                }
                            });
                            if rig != self.light_rig {
                                match rig.validate() {
                                    Ok(()) => self.light_rig = rig,
                                    Err(error) => self.status = error.to_string(),
                                }
                            }
                            ui.separator();
                            ui.label(
                                "Save material values and lighting separately from the scene.",
                            );
                            ui.text_edit_singleline(&mut self.appearance_path);
                            if ui.button("Save new appearance").clicked() {
                                let result = self.appearance().save_new(
                                    Path::new(&self.appearance_path),
                                    &self.appearance_assets(),
                                );
                                self.report(result, "Appearance saved");
                            }
                            ui.label("Scene Undo/Redo does not include appearance.");
                        });
                });
            });
        self.show_appearance = open;
    }
}
