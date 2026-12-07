//! Explicit host-side resource discovery and on-demand GPU upload.
use super::Desktop;
use axiom_assets::MAX_ASSETS;
use egui::Context;

impl Desktop {
    pub(super) fn browser_ui(&mut self, ctx: &Context) {
        if !self.show_browser {
            return;
        }
        let mut open = self.show_browser;
        egui::Window::new("Asset Browser")
            .open(&mut open)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.play.is_none() && self.animation_pose.is_none(), |ui| {
                    ui.label(format!("{} manifests | {}/{} loaded", self.catalog.entries.len(), self.assets.len(), MAX_ASSETS));
                    if self.catalog.truncated {
                        ui.label("Scan limit reached; results may be incomplete.");
                    }
                    if self.catalog.unreadable > 0 {
                        ui.label(format!("Unreadable entries: {}", self.catalog.unreadable));
                    }
                    ui.horizontal(|ui| {
                        ui.label("Search");
                        ui.text_edit_singleline(&mut self.asset_search);
                        if ui.button("Refresh").clicked() {
                            let result = self.refresh_catalog();
                            self.report(result, "Asset catalog refreshed");
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("asset_catalog").max_height(280.0).show(ui, |ui| {
                        for entry in self.catalog.matching(&self.asset_search) {
                            let loaded = self.assets.contains_key(&entry.path);
                            let name = if loaded { format!("{} [loaded]", entry.path) } else { entry.path.clone() };
                            if ui.selectable_label(self.browser_selection.as_ref() == Some(&entry.path), name).clicked() {
                                self.browser_selection = Some(entry.path.clone());
                            }
                        }
                    });
                    let Some(path) = self.browser_selection.clone() else {
                        ui.label("Select a material manifest.");
                        return;
                    };
                    let Some(entry) = self.catalog.entries.iter().find(|entry| entry.path == path) else {
                        ui.label("Selected manifest is no longer in the catalog.");
                        return;
                    };
                    ui.separator();
                    ui.label(&path);
                    ui.label(format!("Mesh: {}", entry.manifest.mesh));
                    ui.label(format!("Texture: {}", entry.manifest.texture));
                    ui.label(if entry.manifest.pbr.is_some() { "PBR" } else { "Legacy material" });
                    if let Some(normal) = &entry.manifest.normal_map {
                        ui.label(format!("Normal: {}", normal.texture));
                    }
                    let loaded = self.assets.contains_key(&path);
                    let room = loaded || self.assets.len() < MAX_ASSETS;
                    if let Some(batch) = self.assets.get(&path) {
                        ui.label(format!("{} triangles | {} x {} texture", batch.asset.mesh.indices.len() / 3, batch.asset.texture.width, batch.asset.texture.height));
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!loaded && room, egui::Button::new("Load")).clicked() {
                            let result = self.load_browser_asset(&path);
                            self.report(result, "Asset loaded");
                        }
                        if ui.add_enabled(room, egui::Button::new("Add to scene")).clicked() {
                            match self.load_browser_asset(&path) {
                                Ok(()) => self.add(Some(path.clone())),
                                Err(error) => self.status = error.to_string(),
                            }
                        }
                    });
                    if self.assets.contains_key(&path) && ui.button("Edit material").clicked() {
                        self.appearance_asset = Some(path.clone());
                        self.show_appearance = true;
                    }
                    ui.label("Add uses the selected node as parent, or creates a root if none is selected.");
                    ui.label("Loaded resources remain cached for Undo/Redo until the editor closes.");
                });
            });
        self.show_browser = open;
    }
}
