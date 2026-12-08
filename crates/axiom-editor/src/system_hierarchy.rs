//! Native hierarchy panel; consumes the authoritative project session.
use crate::hierarchy_rows;
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Plugin, PluginContext, Provider, Requirement, Result};
use axiom_scene::Scene;
use std::collections::BTreeSet;

pub const HIERARCHY_ROLE: &str = "hierarchy";
pub const HIERARCHY_REVISION: u32 = 1;
pub static HIERARCHY_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

pub trait HierarchyView {
    fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession);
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
        2,
        &HIERARCHY_REQUIREMENTS,
    )
}

#[derive(Default)]
struct Hierarchy {
    scene: Option<Scene>,
    revision: Option<u64>,
    generation: Option<u64>,
    collapsed: BTreeSet<u32>,
    last_selection: Option<u32>,
}

impl Hierarchy {
    fn sync(&mut self, session: &ProjectSession) {
        if self.generation != Some(session.document_generation()) {
            self.generation = Some(session.document_generation());
            self.collapsed.clear();
            self.last_selection = None;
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
            // Expand ancestors of a node selected in another tool.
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
}

impl HierarchyView for Hierarchy {
    fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        self.sync(session);
        self.reveal_selection(session);
        egui::SidePanel::left("scene_hierarchy")
            .resizable(true)
            .default_width(230.0)
            .width_range(140.0..=420.0)
            .show(ctx, |ui| {
                ui.strong("Hierarchy");
                ui.separator();
                let background = ui.interact(
                    ui.max_rect(),
                    ui.id().with("hierarchy_context"),
                    egui::Sense::click(),
                );
                let Some(scene) = &self.scene else {
                    return;
                };
                let rows = hierarchy_rows(scene, &self.collapsed);
                let mut toggle = None;
                let mut selection = None;
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in rows {
                            let node = row.node;
                            ui.push_id(node.id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(row.depth as f32 * 14.0);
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
                                    let response = ui.selectable_label(
                                        session.selected() == Some(node.id),
                                        &node.name,
                                    );
                                    if response.clicked() {
                                        selection = Some(node.id);
                                    }
                                    crate::object_catalog::context_menu(
                                        &response,
                                        session,
                                        Some(node.id),
                                    );
                                });
                            });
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
            });
    }
}
