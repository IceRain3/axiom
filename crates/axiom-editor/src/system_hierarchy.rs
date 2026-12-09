//! Native, draggable object hierarchy backed by the authoritative ProjectSession.
use crate::hierarchy_rows;
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Plugin, PluginContext, Provider, Requirement, Result};
use axiom_scene::Scene;
use std::collections::BTreeSet;
use std::sync::Arc;

pub const HIERARCHY_ROLE: &str = "hierarchy";
pub const HIERARCHY_REVISION: u32 = 2;
pub static HIERARCHY_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

pub trait HierarchyView {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession);
}

#[derive(Clone, Copy)]
pub struct HierarchyDriver {
    pub create: fn() -> Box<dyn HierarchyView>,
}

pub struct SystemHierarchy;
impl Plugin for SystemHierarchy {
    fn name(&self) -> &'static str {
        HIERARCHY_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(HierarchyDriver {
            create: || Box::new(Hierarchy::default()),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemHierarchy,
        HIERARCHY_REVISION,
        "system_hierarchy",
        4,
        &HIERARCHY_REQUIREMENTS,
    )
}

/// Drag data is tied to the document and exact revision it originated from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HierarchyDrag {
    id: u32,
    generation: u64,
    revision: u64,
}

#[derive(Default)]
struct Hierarchy {
    scene: Option<Scene>,
    revision: Option<u64>,
    generation: Option<u64>,
    collapsed: BTreeSet<u32>,
    last_selection: Option<u32>,
    error: String,
}

impl Hierarchy {
    fn sync(&mut self, session: &ProjectSession) {
        if self.generation != Some(session.document_generation()) {
            self.generation = Some(session.document_generation());
            self.collapsed.clear();
            self.last_selection = None;
            self.error.clear();
        }
        if self.revision != Some(session.revision()) {
            self.scene = Scene::new(session.project().scene.clone()).ok();
            self.revision = Some(session.revision());
            self.collapsed.retain(|id| {
                session
                    .project()
                    .scene
                    .nodes
                    .iter()
                    .any(|node| node.id == *id)
            });
        }
    }

    fn reveal_selection(&mut self, session: &ProjectSession) {
        let mut selected = session.selected();
        if selected != self.last_selection {
            self.last_selection = selected;
            while let Some(id) = selected {
                selected = session
                    .project()
                    .scene
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
                    .and_then(|node| node.parent);
                if let Some(parent) = selected {
                    self.collapsed.remove(&parent);
                }
            }
        }
    }

    fn apply_drop(
        &mut self,
        session: &mut ProjectSession,
        payload: HierarchyDrag,
        parent: Option<u32>,
    ) {
        match session.reparent_object(payload.id, parent, payload.generation, payload.revision) {
            Ok(()) => {
                if let Some(parent) = parent {
                    self.collapsed.remove(&parent);
                }
                self.last_selection = Some(payload.id);
                self.error.clear();
            }
            Err(error) => self.error = error.to_string(),
        }
    }
}

impl HierarchyView for Hierarchy {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession) {
        self.sync(session);
        self.reveal_selection(session);
        let background = ui.interact(
            ui.max_rect(),
            ui.id().with("hierarchy_context"),
            egui::Sense::click(),
        );
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        let Some(scene) = &self.scene else {
            return;
        };
        let rows = hierarchy_rows(scene, &self.collapsed);
        let mut toggle = None;
        let mut selection = None;
        let mut dropped: Option<(HierarchyDrag, Option<u32>)> = None;

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let (_, root_drop) = ui.dnd_drop_zone::<HierarchyDrag, _>(
                    egui::Frame::group(ui.style()).inner_margin(egui::Margin::same(3.0)),
                    |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label("Scene  ·  Drop here to unparent");
                    },
                );
                if let Some(payload) = root_drop {
                    dropped = Some((*payload, None));
                }

                for row in rows {
                    let node = row.node;
                    let id = node.id;
                    let payload = HierarchyDrag {
                        id,
                        generation: session.document_generation(),
                        revision: session.revision(),
                    };
                    let (_, row_drop) = ui.dnd_drop_zone::<HierarchyDrag, _>(
                        egui::Frame::default().inner_margin(egui::Margin::same(1.0)),
                        |ui| {
                            ui.dnd_drag_source(
                                ui.id().with(("hierarchy_node_drag", id)),
                                payload,
                                |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add_space(row.depth as f32 * 14.0);
                                        if row.has_children {
                                            let arrow = if self.collapsed.contains(&id) {
                                                "▶"
                                            } else {
                                                "▼"
                                            };
                                            if ui.small_button(arrow).clicked() {
                                                toggle = Some(id);
                                            }
                                        } else {
                                            ui.add_space(19.0);
                                        }
                                        let label = if session
                                            .project()
                                            .cameras
                                            .components
                                            .contains_key(&id)
                                        {
                                            format!("Camera · {}", node.name)
                                        } else {
                                            node.name.clone()
                                        };
                                        let response = ui.add_sized(
                                            [ui.available_width(), 22.0],
                                            egui::Button::new(label)
                                                .selected(session.selected() == Some(id))
                                                .frame(false),
                                        );
                                        if response.clicked() {
                                            response.request_focus();
                                            selection = Some(id);
                                        }
                                        crate::object_catalog::context_menu(
                                            &response,
                                            session,
                                            Some(id),
                                        );
                                        if session.selected() == Some(id) {
                                            crate::object_catalog::delete_key(&response, session);
                                        }
                                    });
                                },
                            );
                        },
                    );
                    if let Some(payload) = row_drop {
                        dropped = Some((*payload, Some(id)));
                    }
                }
            });

        crate::object_catalog::context_menu(&background, session, None);
        if let Some(id) = toggle {
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            ui.ctx().request_repaint();
        }
        if let Some(id) = selection {
            if session.select(Some(id)).is_ok() {
                self.last_selection = Some(id);
                ui.ctx().request_repaint();
            }
        }
        if let Some((payload, parent)) = dropped {
            self.apply_drop(session, payload, parent);
            ui.ctx().request_repaint();
        }
    }
}
