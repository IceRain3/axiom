//! Dock placement belongs to the UI host, never to the tool providers.
use super::Canvas;
use crate::shell::ProjectSession;
use crate::system_explorer::ExplorerView;
use crate::system_hierarchy::HierarchyView;
use crate::system_inspector::InspectorView;
use egui_dock::{DockArea, DockState, NodeIndex, Style, TabViewer};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EditorTab {
    Scene,
    Hierarchy,
    Inspector,
    Explorer,
}

impl EditorTab {
    fn title(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Hierarchy => "Hierarchy",
            Self::Inspector => "Inspector",
            Self::Explorer => "Project",
        }
    }
}

pub(super) struct Workspace {
    dock: DockState<EditorTab>,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut dock = DockState::new(vec![EditorTab::Scene]);
        let tree = dock.main_surface_mut();
        let [workspace, _] = tree.split_right(NodeIndex::root(), 0.78, vec![EditorTab::Inspector]);
        let [upper, _] = tree.split_below(workspace, 0.73, vec![EditorTab::Explorer]);
        tree.split_left(upper, 0.25, vec![EditorTab::Hierarchy]);
        Self { dock }
    }
}

impl Workspace {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        canvas: &mut Canvas,
        hierarchy: &mut Option<Box<dyn HierarchyView>>,
        inspector: &mut Option<Box<dyn InspectorView>>,
        explorer: &mut Option<Box<dyn ExplorerView>>,
    ) {
        let mut viewer = Viewer {
            session,
            canvas,
            hierarchy,
            inspector,
            explorer,
            scene_visible: false,
        };
        let mut style = Style::from_egui(ui.style());
        // A transparent scene tab exposes the native GPU render beneath egui.
        // Every other tab must cover the scene with an opaque tool background.
        style.tab.tab_body.bg_fill = ui.visuals().window_fill();
        style.tab.tab_body.corner_radius = egui::CornerRadius::ZERO;
        DockArea::new(&mut self.dock)
            .id(egui::Id::new("axiom_workspace"))
            .style(style)
            .show_close_buttons(false)
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_add_buttons(false)
            .show_tab_name_on_hover(false)
            .show_secondary_button_hint(false)
            .window_bounds(ui.available_rect_before_wrap())
            .show_inside(ui, &mut viewer);
        if !viewer.scene_visible {
            if let Canvas::Scene(view) = viewer.canvas {
                view.hidden(viewer.session);
            }
        }
    }
}

struct Viewer<'a> {
    session: &'a mut ProjectSession,
    canvas: &'a mut Canvas,
    hierarchy: &'a mut Option<Box<dyn HierarchyView>>,
    inspector: &'a mut Option<Box<dyn InspectorView>>,
    explorer: &'a mut Option<Box<dyn ExplorerView>>,
    scene_visible: bool,
}

impl TabViewer for Viewer<'_> {
    type Tab = EditorTab;

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::new(*tab)
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        match tab {
            EditorTab::Scene => {
                self.scene_visible = true;
                if let Canvas::Scene(view) = &mut *self.canvas {
                    view.ui(ui, self.session);
                } else {
                    ui.label("Scene View недоступен.");
                }
            }
            EditorTab::Hierarchy => {
                if let Some(view) = self.hierarchy {
                    view.ui(ui, self.session);
                }
            }
            EditorTab::Inspector => {
                if let Some(view) = self.inspector {
                    view.ui(ui, self.session);
                }
            }
            EditorTab::Explorer => {
                if let Some(view) = self.explorer {
                    view.ui(ui, self.session);
                }
            }
        }
    }

    fn closeable(&mut self, _: &mut Self::Tab) -> bool {
        false
    }

    fn allowed_in_windows(&self, tab: &mut Self::Tab) -> bool {
        // Scene uses the main native window's GPU surface.
        *tab != EditorTab::Scene
    }

    fn clear_background(&self, tab: &Self::Tab) -> bool {
        *tab != EditorTab::Scene || !matches!(&*self.canvas, Canvas::Scene(_))
    }

    fn scroll_bars(&self, _: &Self::Tab) -> [bool; 2] {
        // Each provider owns its own scrolling content.
        [false, false]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_dock::SurfaceIndex;

    #[test]
    fn default_workspace_has_one_of_each_required_tab() {
        let workspace = Workspace::default();
        for tab in [
            EditorTab::Scene,
            EditorTab::Hierarchy,
            EditorTab::Inspector,
            EditorTab::Explorer,
        ] {
            let (surface, _, _) = workspace.dock.find_tab(&tab).unwrap();
            assert_eq!(surface, SurfaceIndex::main());
            assert_eq!(
                workspace
                    .dock
                    .iter_all_tabs()
                    .filter(|(_, other)| **other == tab)
                    .count(),
                1
            );
        }
        assert_eq!(workspace.dock.iter_all_tabs().count(), 4);
    }

    #[test]
    fn tools_can_be_undocked_and_returned_without_duplication() {
        let mut workspace = Workspace::default();
        let (surface, node, tab) = workspace.dock.find_tab(&EditorTab::Inspector).unwrap();
        let tool = workspace.dock.remove_tab((surface, node, tab)).unwrap();
        let floating = workspace.dock.add_window(vec![tool]);
        assert_ne!(floating, SurfaceIndex::main());
        assert_eq!(workspace.dock.find_tab(&tool).unwrap().0, floating);
        let (surface, node, tab) = workspace.dock.find_tab(&tool).unwrap();
        let tool = workspace.dock.remove_tab((surface, node, tab)).unwrap();
        workspace.dock.push_to_first_leaf(tool);
        assert_eq!(
            workspace.dock.find_tab(&tool).unwrap().0,
            SurfaceIndex::main()
        );
        assert_eq!(workspace.dock.iter_all_tabs().count(), 4);
    }
}
