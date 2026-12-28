//! Dock placement belongs to the UI host, never to the tool providers.
use super::Canvas;
use crate::i18n::t;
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
    /// A WASM plugin's extension panel (see `wasm_panels::panel_tab_id`).
    Panel(u16),
}

impl EditorTab {
    pub(super) fn title(self) -> String {
        let title = match self {
            Self::Scene => "Scene",
            Self::Hierarchy => "Hierarchy",
            Self::Inspector => "Inspector",
            Self::Explorer => "Project",
            Self::Game => "Game",
            Self::Console => "Console",
            Self::Panel(id) => return crate::wasm_panels::panel_tab_title(id),
        };
        t(title)
    }
}

/// Draw one tab's content; the same code runs docked and in an OS window.
pub(super) fn tab_ui(
    tab: EditorTab,
    ui: &mut egui::Ui,
    session: &mut ProjectSession,
    canvas: &mut Canvas<'_>,
) {
    match tab {
        EditorTab::Scene => match canvas.view.as_deref_mut() {
            Some(view) => view.ui(ui, session, canvas.textures),
            None => {
                ui.label(t("Окно «Сцена» недоступно."));
            }
        },
        EditorTab::Game => match canvas.view.as_deref_mut() {
            Some(view) => view.game_ui(ui, session, canvas.textures),
            None => {
                ui.label(t("Окно «Игра» недоступно."));
            }
        },
        EditorTab::Hierarchy => crate::wasm_panels::hierarchy_tab(ui),
        EditorTab::Inspector => crate::wasm_panels::inspector_tab(ui),
        EditorTab::Explorer => crate::wasm_panels::explorer_tab(ui),
        EditorTab::Console => crate::wasm_panels::console_tab(ui),
        EditorTab::Panel(id) => crate::wasm_panels::panel_tab(ui, id),
    }
}

pub(super) struct Workspace {
    dock: DockState<EditorTab>,
    dragged: Option<EditorTab>,
    pending: Vec<(EditorTab, Option<egui::Pos2>)>,
    release_hint: Option<egui::Pos2>,
    /// Tabs living in their own OS windows.
    detached: std::collections::BTreeSet<EditorTab>,
    /// A detached tab to bring to the front (Window menu, Play).
    raise: Option<EditorTab>,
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
            detached: Default::default(),
            raise: None,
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
    /// Show `tab`: activate it in its group, bring its OS window to the
    /// front, or dock it again if it was missing.
    pub(super) fn focus(&mut self, tab: EditorTab) {
        if self.detached.contains(&tab) {
            self.raise = Some(tab);
            return;
        }
        if self.dock.find_tab(&tab).is_none() {
            self.attach(tab, None);
        }
        if let Some(location) = self.dock.find_tab(&tab) {
            self.dock.set_active_tab(location);
        }
    }

    /// Extension panel tabs present, docked or in their own windows.
    pub(super) fn panel_tabs(&self) -> Vec<u16> {
        self.dock
            .iter_all_tabs()
            .map(|(_, tab)| *tab)
            .chain(self.detached.iter().copied())
            .filter_map(|tab| match tab {
                EditorTab::Panel(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// Remove a docked tab (extension panels can be closed).
    pub(super) fn close(&mut self, tab: EditorTab) {
        if let Some(location) = self.dock.find_tab(&tab) {
            self.dock.remove_tab(location);
        }
    }

    /// Show a window panel in its own OS window (raised if already open).
    pub(super) fn open_window(&mut self, tab: EditorTab) {
        if self.detached.contains(&tab) {
            self.raise = Some(tab);
            return;
        }
        self.close(tab);
        self.detached.insert(tab);
        self.pending.push((tab, None));
    }

    /// A window panel's window was closed: the panel is no longer open.
    pub(super) fn forget(&mut self, tab: EditorTab) {
        self.detached.remove(&tab);
        self.pending.retain(|(pending, _)| *pending != tab);
    }

    pub(super) fn take_raise(&mut self) -> Option<EditorTab> {
        self.raise.take()
    }

    fn detach(&mut self, tab: EditorTab, position: Option<egui::Pos2>) {
        if let Some(location) = self.dock.find_tab(&tab) {
            if self.dock.remove_tab(location).is_some() {
                self.detached.insert(tab);
                self.pending.push((tab, position));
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
        self.detached.remove(&tab);
        if self.dock.find_tab(&tab).is_some() {
            return;
        }
        if self.dock.main_surface().iter().all(|node| !node.is_leaf()) {
            // Every tab was in its own window: this one starts a new layout.
            self.dock.push_to_first_leaf(tab);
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
        // The time line needs width: it opens beside the Console. A graph
        // needs height too: beside the Scene.
        let wide = crate::wasm_panels::animation_tab().map(EditorTab::Panel);
        let large = crate::wasm_panels::controller_tab().map(EditorTab::Panel);
        let beside = if wide == Some(tab) {
            EditorTab::Console
        } else if large == Some(tab) {
            EditorTab::Scene
        } else {
            EditorTab::Inspector
        };
        // Extension panels (Lighting) open as a tab beside the Inspector,
        // like Unity, so the Scene keeps its size.
        let beside_inspector = matches!(tab, EditorTab::Panel(_))
            .then(|| self.dock.find_main_surface_tab(&beside))
            .flatten()
            .map(|(node, _)| (node, None));
        let (node, split) = target.or(beside_inspector).unwrap_or_else(|| {
            // Next to the Scene (or Game) tab, else beside the first group.
            let anchor = [EditorTab::Scene, EditorTab::Game]
                .iter()
                .find_map(|anchor| self.dock.find_main_surface_tab(anchor))
                .map(|(node, _)| node)
                .or_else(|| {
                    self.dock
                        .main_surface()
                        .iter()
                        .position(|node| node.is_leaf())
                        .map(NodeIndex)
                })
                .expect("a docked group");
            let split = match tab {
                EditorTab::Scene | EditorTab::Game => None,
                EditorTab::Hierarchy => Some(Split::Left),
                EditorTab::Inspector => Some(Split::Right),
                _ => Some(Split::Below),
            };
            (anchor, split)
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
        canvas: &mut Canvas<'_>,
    ) {
        self.dock.translations.tab_context_menu.eject_button = t("Открыть в отдельном окне");
        let bounds = ui.available_rect_before_wrap();
        let release_hint = self.release_hint.take();
        let pointer = release_hint.or_else(|| ui.input(|input| input.pointer.interact_pos()));
        let released = release_hint.is_some() || ui.input(|input| input.pointer.primary_released());
        // egui_dock drags a tab under its own widget id; remember which tab
        // it is so releasing it outside the editor opens it in a window.
        let dock_id = egui::Id::new("axiom_workspace");
        for (node, leaf) in self.dock.main_surface().iter().enumerate() {
            for (index, tab) in leaf.tabs().unwrap_or_default().iter().enumerate() {
                let id = dock_id
                    .with((SurfaceIndex::main(), "surface"))
                    .with((NodeIndex(node), "node"))
                    .with((index, "tab"));
                if ui.ctx().is_being_dragged(id) {
                    self.dragged = Some(*tab);
                }
            }
        }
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
            dragged: &mut self.dragged,
            grouped,
            split: None,
        };
        let mut style = Style::from_egui(ui.style());
        style.tab.tab_body.bg_fill = ui.visuals().window_fill();
        style.tab.tab_body.corner_radius = egui::CornerRadius::ZERO;
        style.separator.extra = 48.0;
        style.separator.width = 3.0;
        style.separator.extra_interact_width = 8.0;
        style.overlay.overlay_type = OverlayType::HighlightedAreas;
        DockArea::new(&mut self.dock)
            .id(dock_id)
            .style(style)
            .show_close_buttons(false)
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_add_buttons(false)
            .show_tab_name_on_hover(false)
            .show_secondary_button_hint(false)
            .window_bounds(bounds)
            .show_inside(ui, &mut viewer);
        let split = viewer.split;
        if let Some((tab, split)) = split {
            self.split_group(tab, split);
            ui.ctx().request_repaint();
        }
        if released {
            if let Some(tab) = self.dragged.take() {
                let screen = ui.ctx().screen_rect();
                if pointer.is_some_and(|point| !screen.contains(point)) {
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

struct Viewer<'a, 'b> {
    session: &'a mut ProjectSession,
    canvas: &'a mut Canvas<'b>,
    dragged: &'a mut Option<EditorTab>,
    grouped: Vec<EditorTab>,
    split: Option<(EditorTab, Split)>,
}

impl TabViewer for Viewer<'_, '_> {
    type Tab = EditorTab;

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        tab.title().into()
    }

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::new(*tab)
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Self::Tab) {
        tab_ui(*tab, ui, self.session, self.canvas);
    }

    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        if response.drag_started() || response.dragged() {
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
                if ui.button(t(title)).clicked() {
                    self.split = Some((*tab, split));
                    ui.close_menu();
                }
            }
            ui.separator();
        }
    }

    fn closeable(&mut self, tab: &mut Self::Tab) -> bool {
        // Core tools stay; extension panels reopen from the Window menu.
        matches!(tab, EditorTab::Panel(_))
    }

    fn allowed_in_windows(&self, _: &mut Self::Tab) -> bool {
        // Scene and Game are textures, so every tab can live in an OS window.
        true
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
    fn every_tab_can_live_in_a_window_and_come_back() {
        let mut workspace = Workspace::default();
        let all = [
            EditorTab::Scene,
            EditorTab::Game,
            EditorTab::Hierarchy,
            EditorTab::Inspector,
            EditorTab::Explorer,
            EditorTab::Console,
        ];
        for tab in all {
            workspace.detach(tab, None);
            assert!(workspace.dock.find_tab(&tab).is_none(), "{tab:?}");
        }
        assert_eq!(workspace.take_pending().len(), all.len());
        // Focusing a detached tab raises its window instead of duplicating it.
        workspace.focus(EditorTab::Game);
        assert_eq!(workspace.take_raise(), Some(EditorTab::Game));
        assert_eq!(workspace.dock.iter_all_tabs().count(), 0);
        // Docking back into an empty editor starts a new layout.
        for tab in all {
            workspace.attach(tab, None);
        }
        assert_eq!(workspace.dock.iter_all_tabs().count(), all.len());
        workspace.focus(EditorTab::Console);
        assert_eq!(workspace.take_raise(), None);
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
