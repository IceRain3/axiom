//! Dock placement belongs to the UI host, never to the tool providers.
use super::Canvas;
use crate::shell::ProjectSession;
use egui_dock::{
    DockArea, DockState, NodeIndex, OverlayType, Split, Style, SurfaceIndex, TabInsert, TabViewer,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum EditorTab {
    Scene,
    Hierarchy,
    Inspector,
    Explorer,
    Game,
    Console,
}

impl EditorTab {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Hierarchy => "Hierarchy",
            Self::Inspector => "Inspector",
            Self::Explorer => "Project",
            Self::Game => "Game",
            Self::Console => "Console",
        }
    }
}

pub(super) struct Workspace {
    dock: DockState<EditorTab>,
    dragged: Option<EditorTab>,
    pending: Vec<(EditorTab, Option<egui::Pos2>)>,
    release_hint: Option<egui::Pos2>,
}

impl Default for Workspace {
    fn default() -> Self {
        // Unity's default: Scene and Game share a group, Project and
        // Console share the bottom one.
        let mut dock = DockState::new(vec![EditorTab::Scene, EditorTab::Game]);
        let tree = dock.main_surface_mut();
        let [workspace, _] = tree.split_right(NodeIndex::root(), 0.78, vec![EditorTab::Inspector]);
        let [upper, _] = tree.split_below(
            workspace,
            0.73,
            vec![EditorTab::Explorer, EditorTab::Console],
        );
        tree.split_left(upper, 0.25, vec![EditorTab::Hierarchy]);
        Self {
            dock,
            dragged: None,
            pending: Vec::new(),
            release_hint: None,
        }
    }
}

fn drop_split(rect: egui::Rect, point: egui::Pos2) -> Option<Split> {
    let x = (point.x - rect.center().x) / rect.width().max(1.0);
    let y = (point.y - rect.center().y) / rect.height().max(1.0);
    if x.abs().max(y.abs()) < 0.25 {
        None
    } else if x.abs() >= y.abs() {
        Some(if x < 0.0 { Split::Left } else { Split::Right })
    } else {
        Some(if y < 0.0 { Split::Above } else { Split::Below })
    }
}

impl Workspace {
    /// Show `tab` (adding it next to the Scene tab if it was missing).
    pub(super) fn focus(&mut self, tab: EditorTab) {
        if self.dock.find_tab(&tab).is_none() {
            if let Some((node, _)) = self.dock.find_main_surface_tab(&EditorTab::Scene) {
                self.dock.main_surface_mut()[node].append_tab(tab);
            }
        }
        if let Some(location) = self.dock.find_tab(&tab) {
            self.dock.set_active_tab(location);
        }
    }

    fn detach(&mut self, tab: EditorTab, position: Option<egui::Pos2>) {
        if !matches!(tab, EditorTab::Scene | EditorTab::Game) {
            if let Some(location) = self.dock.find_tab(&tab) {
                if self.dock.remove_tab(location).is_some() {
                    self.pending.push((tab, position));
                }
            }
        }
    }

    pub(super) fn note_release(&mut self, point: egui::Pos2) {
        self.release_hint = Some(point);
    }

    pub(super) fn take_pending(&mut self) -> Vec<(EditorTab, Option<egui::Pos2>)> {
        std::mem::take(&mut self.pending)
    }

    pub(super) fn attach(&mut self, tab: EditorTab, point: Option<egui::Pos2>) {
        if self.dock.find_tab(&tab).is_some() {
            return;
        }
        let target = point.and_then(|point| {
            self.dock
                .main_surface()
                .iter()
                .enumerate()
                .find_map(|(index, node)| {
                    let rect = node.rect()?;
                    (node.is_leaf() && rect.contains(point))
                        .then(|| (NodeIndex(index), drop_split(rect, point)))
                })
        });
        let (node, split) = target.unwrap_or_else(|| {
            let (node, _) = self
                .dock
                .find_main_surface_tab(&EditorTab::Scene)
                .expect("required scene tab");
            let split = match tab {
                EditorTab::Hierarchy => Split::Left,
                EditorTab::Inspector => Split::Right,
                _ => Split::Below,
            };
            (node, Some(split))
        });
        let tree = self.dock.main_surface_mut();
        if let Some(split) = split {
            tree.split_tabs(node, split, 0.5, vec![tab]);
        } else {
            tree[node].append_tab(tab);
        }
    }

    fn split_group(&mut self, tab: EditorTab, split: Split) {
        if let Some((surface, node, index)) = self.dock.find_tab(&tab) {
            if self.dock[surface][node].tabs_count() > 1 {
                self.dock.move_tab(
                    (surface, node, index),
                    (surface, node, TabInsert::Split(split)),
                );
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        canvas: &mut Canvas,
    ) {
        let bounds = ui.available_rect_before_wrap();
        let release_hint = self.release_hint.take();
        let pointer = release_hint.or_else(|| ui.input(|input| input.pointer.interact_pos()));
        let released = release_hint.is_some() || ui.input(|input| input.pointer.primary_released());
        let grouped: Vec<_> = self
            .dock
            .iter_all_tabs()
            .filter_map(|((surface, node), tab)| {
                (self.dock[surface][node].tabs_count() > 1).then_some(*tab)
            })
            .collect();
        let mut viewer = Viewer {
            session,
            canvas,
            scene_visible: false,
            dragged: &mut self.dragged,
            grouped,
            split: None,
        };
        let mut style = Style::from_egui(ui.style());
        // A transparent scene tab exposes the native GPU render beneath egui.
        // Every other tab must cover the scene with an opaque tool background.
        style.tab.tab_body.bg_fill = ui.visuals().window_fill();
        style.tab.tab_body.corner_radius = egui::CornerRadius::ZERO;
        style.separator.extra = 48.0;
        style.separator.width = 3.0;
        style.separator.extra_interact_width = 8.0;
        style.overlay.overlay_type = OverlayType::HighlightedAreas;
        DockArea::new(&mut self.dock)
            .id(egui::Id::new("axiom_workspace"))
            .style(style)
            .show_close_buttons(false)
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_add_buttons(false)
            .show_tab_name_on_hover(false)
            .show_secondary_button_hint(false)
            .window_bounds(bounds)
            .show_inside(ui, &mut viewer);
        if !viewer.scene_visible {
            if let Canvas::Scene(view) = &mut *viewer.canvas {
                view.hidden(viewer.session);
            }
        }
        let split = viewer.split;
        if let Some((tab, split)) = split {
            self.split_group(tab, split);
            ui.ctx().request_repaint();
        }
        if released {
            if let Some(tab) = self.dragged.take() {
                if pointer.is_some_and(|point| !bounds.contains(point)) {
                    self.detach(tab, pointer);
                }
            }
        }
        if !ui.input(|input| input.pointer.primary_down()) {
            self.dragged = None;
        }
        // egui_dock's floating surfaces are only intermediate drop targets.
        // Transfer their tools to real OS windows before the next frame.
        let floating: Vec<_> = self
            .dock
            .iter_all_tabs()
            .filter_map(|((surface, _), tab)| (surface != SurfaceIndex::main()).then_some(*tab))
            .collect();
        for tab in floating {
            self.detach(tab, pointer);
        }
        if !self.pending.is_empty() {
            ui.ctx().request_repaint();
        }
    }
}

struct Viewer<'a> {
    session: &'a mut ProjectSession,
    canvas: &'a mut Canvas,
    scene_visible: bool,
    dragged: &'a mut Option<EditorTab>,
    grouped: Vec<EditorTab>,
    split: Option<(EditorTab, Split)>,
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
            EditorTab::Game => {
                self.scene_visible = true;
                if let Canvas::Scene(view) = &mut *self.canvas {
                    view.game_ui(ui, self.session);
                } else {
                    ui.label("Game view недоступен.");
                }
            }
            EditorTab::Hierarchy => crate::wasm_panels::hierarchy_tab(ui),
            EditorTab::Inspector => crate::wasm_panels::inspector_tab(ui),
            EditorTab::Explorer => crate::wasm_panels::explorer_tab(ui),
            EditorTab::Console => crate::wasm_panels::console_tab(ui),
        }
    }

    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        if !matches!(tab, EditorTab::Scene | EditorTab::Game)
            && (response.drag_started() || response.dragged())
        {
            *self.dragged = Some(*tab);
        }
    }

    fn context_menu(
        &mut self,
        ui: &mut egui::Ui,
        tab: &mut Self::Tab,
        _: SurfaceIndex,
        _: NodeIndex,
    ) {
        if self.grouped.contains(tab) {
            for (title, split) in [
                ("Разделить слева", Split::Left),
                ("Разделить справа", Split::Right),
                ("Разделить сверху", Split::Above),
                ("Разделить снизу", Split::Below),
            ] {
                if ui.button(title).clicked() {
                    self.split = Some((*tab, split));
                    ui.close_menu();
                }
            }
            ui.separator();
        }
    }

    fn closeable(&mut self, _: &mut Self::Tab) -> bool {
        false
    }

    fn allowed_in_windows(&self, tab: &mut Self::Tab) -> bool {
        // Scene and Game use the main native window's GPU surface.
        !matches!(tab, EditorTab::Scene | EditorTab::Game)
    }

    fn clear_background(&self, tab: &Self::Tab) -> bool {
        !matches!(tab, EditorTab::Scene | EditorTab::Game)
            || !matches!(&*self.canvas, Canvas::Scene(_))
    }

    fn scroll_bars(&self, _: &Self::Tab) -> [bool; 2] {
        // Each provider owns its own scrolling content.
        [false, false]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_workspace_has_one_of_each_required_tab() {
        let workspace = Workspace::default();
        for tab in [
            EditorTab::Scene,
            EditorTab::Game,
            EditorTab::Hierarchy,
            EditorTab::Inspector,
            EditorTab::Explorer,
            EditorTab::Console,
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
        assert_eq!(workspace.dock.iter_all_tabs().count(), 6);
    }

    #[test]
    fn tools_can_be_undocked_and_returned_without_duplication() {
        let mut workspace = Workspace::default();
        let tab = EditorTab::Inspector;
        workspace.detach(tab, None);
        assert!(workspace.dock.find_tab(&tab).is_none());
        assert_eq!(workspace.take_pending(), vec![(tab, None)]);
        workspace.attach(tab, None);
        workspace.attach(tab, None);
        assert_eq!(
            workspace.dock.find_tab(&tab).unwrap().0,
            SurfaceIndex::main()
        );
        assert_eq!(workspace.dock.iter_all_tabs().count(), 6);
    }

    #[test]
    fn grouped_tabs_can_be_split_again() {
        let mut workspace = Workspace::default();
        let tab = EditorTab::Inspector;
        let source = workspace.dock.find_tab(&tab).unwrap();
        let (surface, target, _) = workspace.dock.find_tab(&EditorTab::Scene).unwrap();
        workspace
            .dock
            .move_tab(source, (surface, target, TabInsert::Append));
        workspace.split_group(tab, Split::Right);
        let (_, tool, _) = workspace.dock.find_tab(&tab).unwrap();
        let (_, scene, _) = workspace.dock.find_tab(&EditorTab::Scene).unwrap();
        assert_ne!(tool, scene);
        assert_eq!(workspace.dock.iter_all_tabs().count(), 6);
    }
}
