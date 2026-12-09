//! Editor host for WASM plugin panels. Panels are declarative UI trees
//! (`axiom_plugin_sdk::ui::Ui`) fetched from `<ns>.ui_panel` before each
//! frame; user actions are queued during the frame and sent to
//! `<ns>.ui_event` afterwards, the same commands an agent would use.
//! Graphs and trees are drawn and edited here; plugins only own the model.
//!
//! Editor tool roles ([`TOOL_ROLES`]) can be provided by a WASM plugin
//! instead of the built-in native view: the editor passes the role's
//! context (from a native read command) to `ui_panel` and draws the result
//! in the tool's own tab.
use crate::shell::ProjectSession;
use crate::system_hierarchy::HierarchyView;
use axiom_core::Engine;
use axiom_plugin_sdk::ui::{Edge, Graph, GraphAction, Tree, TreeAction, Ui};
use axiom_wasm::{PluginStatus, State, WasmHost};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

const NODE_WIDTH: f32 = 160.0;
const HEADER: f32 = 24.0;
const PIN_ROW: f32 = 20.0;
const PIN_RADIUS: f32 = 5.0;
const MAX_DEPTH: usize = 32;
const MAX_CHILDREN: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PanelKey {
    pub namespace: String,
    pub id: String,
}

struct OpenPanel {
    title: String,
    tree: std::result::Result<Ui, String>,
}

type Event = (PanelKey, String, Value);

/// An editor tool role that a WASM plugin may provide.
pub(crate) struct ToolRole {
    /// Role name in the plugin manifest and contract.
    pub role: &'static str,
    /// Panel id passed to `ui_panel` / `ui_event`.
    pub panel: &'static str,
    /// Native read command whose result is passed as `context`.
    pub context: &'static str,
    pub title: &'static str,
}

pub(crate) const HIERARCHY_TOOL: &str = "hierarchy_view";

pub(crate) const TOOL_ROLES: [ToolRole; 1] = [ToolRole {
    role: HIERARCHY_TOOL,
    panel: "hierarchy",
    context: "project_session.nodes",
    title: "Иерархия",
}];

/// Trees of active tool providers and their queued events, shared with the
/// tool views drawn inside the dock.
#[derive(Default)]
pub(crate) struct ToolState {
    trees: BTreeMap<&'static str, (String, std::result::Result<Ui, String>)>,
    events: Vec<Event>,
}

type SharedTools = Rc<RefCell<ToolState>>;

#[derive(Default)]
pub(crate) struct WasmPanels {
    plugins: Vec<PluginStatus>,
    available: Vec<(PanelKey, String)>,
    open: BTreeMap<PanelKey, OpenPanel>,
    events: Vec<Event>,
    reload_requested: bool,
    tools: SharedTools,
    /// Message for the editor status bar.
    pub status: Option<String>,
}

/// The Hierarchy tab: a WASM `hierarchy_view` provider when one is active,
/// otherwise the built-in native view.
struct SwitchingHierarchy {
    native: Box<dyn HierarchyView>,
    tools: SharedTools,
}

impl HierarchyView for SwitchingHierarchy {
    fn ui(&mut self, ui: &mut egui::Ui, session: &mut ProjectSession) {
        if !self.tools.borrow().trees.contains_key(HIERARCHY_TOOL) {
            self.native.ui(ui, session);
            return;
        }
        let mut tools = self.tools.borrow_mut();
        let ToolState { trees, events } = &mut *tools;
        let Some((provider, tree)) = trees.get(HIERARCHY_TOOL) else {
            return;
        };
        let key = PanelKey {
            namespace: HIERARCHY_TOOL.into(),
            id: "hierarchy".into(),
        };
        egui::ScrollArea::both()
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .show(ui, |ui| match tree {
                Ok(tree) => render(ui, tree, &key, events, 0),
                Err(error) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        format!("Плагин иерархии {provider}: {error}"),
                    );
                }
            });
    }
}

impl WasmPanels {
    /// Wrap the native hierarchy so a WASM provider can replace it.
    pub fn wrap_hierarchy(&self, native: Box<dyn HierarchyView>) -> Box<dyn HierarchyView> {
        Box::new(SwitchingHierarchy {
            native,
            tools: self.tools.clone(),
        })
    }

    /// Read plugin status and render trees of open panels. Read commands
    /// cannot change engine state, so this is safe before every frame.
    pub fn refresh(&mut self, engine: &Engine) {
        let Some(host) = engine.services().get::<WasmHost>() else {
            self.plugins.clear();
            self.available.clear();
            self.tools.borrow_mut().trees.clear();
            return;
        };
        self.plugins = host.status();
        self.available = host
            .panels()
            .into_iter()
            .map(|(namespace, panel)| {
                (
                    PanelKey {
                        namespace,
                        id: panel.id,
                    },
                    panel.title,
                )
            })
            .filter(|(key, _)| !TOOL_ROLES.iter().any(|tool| tool.role == key.namespace))
            .collect();
        let mut tools = self.tools.borrow_mut();
        tools.trees.clear();
        for tool in &TOOL_ROLES {
            let Some(provider) = self.plugins.iter().find(|plugin| {
                plugin.state == State::Active && plugin.role.as_deref() == Some(tool.role)
            }) else {
                continue;
            };
            let context = engine
                .observe(tool.context, json!({}))
                .unwrap_or(Value::Null);
            let tree = engine
                .observe(
                    &format!("{}.ui_panel", tool.role),
                    json!({"panel": tool.panel, "context": context}),
                )
                .map_err(|error| error.0)
                .and_then(|value| {
                    serde_json::from_value::<Ui>(value)
                        .map_err(|error| format!("invalid UI tree: {error}"))
                });
            tools.trees.insert(tool.role, (provider.id.clone(), tree));
        }
        drop(tools);
        for (key, panel) in &mut self.open {
            panel.tree = axiom_wasm::panel(engine, &key.namespace, &key.id)
                .map_err(|error| error.0)
                .and_then(|value| {
                    serde_json::from_value::<Ui>(value)
                        .map_err(|error| format!("invalid UI tree: {error}"))
                });
        }
    }

    /// The "Плагины" menu: open panels, hot reload, plugin status.
    pub fn menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Плагины", |ui| {
            if self.available.is_empty() {
                ui.label("Нет панелей WASM-плагинов");
            }
            for (key, title) in &self.available {
                let mut open = self.open.contains_key(key);
                if ui.checkbox(&mut open, title).changed() {
                    if open {
                        self.open.insert(
                            key.clone(),
                            OpenPanel {
                                title: title.clone(),
                                tree: Err("загрузка…".into()),
                            },
                        );
                    } else {
                        self.open.remove(key);
                    }
                }
            }
            ui.separator();
            {
                let tools = self.tools.borrow();
                for tool in &TOOL_ROLES {
                    let provider = tools
                        .trees
                        .get(tool.role)
                        .map_or("встроенная".to_string(), |(id, _)| {
                            format!("WASM {id}")
                        });
                    ui.label(format!("{}: {provider}", tool.title));
                }
            }
            ui.separator();
            if ui.button("Перезагрузить изменённые").clicked() {
                self.reload_requested = true;
                ui.close_menu();
            }
            ui.separator();
            if self.plugins.is_empty() {
                ui.weak("Папка plugins пуста или не найдена");
            }
            for plugin in &self.plugins {
                let state = match plugin.state {
                    State::Active => "активен",
                    State::Faulted => "сбой",
                    State::Skipped => "пропущен",
                };
                let label = ui.label(format!("{} {} — {state}", plugin.id, plugin.version));
                if let Some(reason) = &plugin.reason {
                    label.on_hover_text(reason);
                }
            }
        });
    }

    /// Floating windows for open panels.
    pub fn windows(&mut self, ctx: &egui::Context) {
        let events = &mut self.events;
        let mut closed = Vec::new();
        for (key, panel) in &self.open {
            let mut open = true;
            egui::Window::new(&panel.title)
                .id(egui::Id::new(("wasm_panel", &key.namespace, &key.id)))
                .open(&mut open)
                .default_size([460.0, 520.0])
                .resizable(true)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .drag_to_scroll(false)
                        .auto_shrink([false, false])
                        .show(ui, |ui| match &panel.tree {
                            Ok(tree) => render(ui, tree, key, events, 0),
                            Err(error) => {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                            }
                        });
                });
            if !open {
                closed.push(key.clone());
            }
        }
        for key in closed {
            self.open.remove(&key);
        }
    }

    /// Send queued actions to the plugins. Returns true if anything ran.
    pub fn apply(&mut self, engine: &mut Engine) -> bool {
        let mut ran = false;
        if std::mem::take(&mut self.reload_requested) {
            ran = true;
            self.status = Some(match engine.invoke("wasm.reload_changed", json!({})) {
                Ok(result) => {
                    let count = |key: &str| result[key].as_array().map_or(0, Vec::len);
                    let mut text = format!(
                        "Плагины: перезагружено {}, без изменений {}, ошибок {}",
                        count("reloaded"),
                        result["unchanged"],
                        count("failed")
                    );
                    if let Some(failure) = result["failed"].get(0) {
                        text.push_str(&format!(
                            " — {}: {}",
                            failure["id"].as_str().unwrap_or("?"),
                            failure["error"].as_str().unwrap_or("?")
                        ));
                    }
                    text
                }
                Err(error) => format!("Ошибка перезагрузки плагинов: {error}"),
            });
        }
        let tool_events = std::mem::take(&mut self.tools.borrow_mut().events);
        let events = std::mem::take(&mut self.events);
        for (key, action, value) in events.into_iter().chain(tool_events) {
            ran = true;
            if let Err(error) =
                axiom_wasm::panel_event(engine, &key.namespace, &key.id, &action, value)
            {
                self.status = Some(format!("{}: {error}", key.namespace));
            }
        }
        ran
    }
}

/// Plugin data blocks for saving with the project.
pub(crate) fn export_data(engine: &Engine) -> Option<BTreeMap<String, Value>> {
    engine
        .observe("wasm.data_export", json!({}))
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
}

/// Hand a project's plugin data to the engine and restart plugins so they
/// re-read it in their start hooks.
pub(crate) fn import_data(engine: &mut Engine, data: &BTreeMap<String, Value>) -> Option<String> {
    let host = engine.services().get::<WasmHost>()?.clone();
    if let Err(error) = engine.invoke("wasm.data_import", json!(data)) {
        return Some(format!("Данные плагинов не загружены: {error}"));
    }
    let mut failures = Vec::new();
    for id in host.ids() {
        if let Err(error) = engine.invoke("wasm.restart", json!({"id": id})) {
            failures.push(format!("{id}: {error}"));
        }
    }
    (!failures.is_empty()).then(|| format!("Перезапуск плагинов: {}", failures.join("; ")))
}

fn push(events: &mut Vec<Event>, key: &PanelKey, action: &str, value: Value) {
    events.push((key.clone(), action.to_owned(), value));
}

fn render(ui: &mut egui::Ui, tree: &Ui, key: &PanelKey, events: &mut Vec<Event>, depth: usize) {
    if depth > MAX_DEPTH {
        ui.colored_label(ui.visuals().error_fg_color, "UI tree is too deep");
        return;
    }
    match tree {
        Ui::Column { children } => {
            ui.vertical(|ui| {
                for child in children.iter().take(MAX_CHILDREN) {
                    render(ui, child, key, events, depth + 1);
                }
            });
        }
        Ui::Row { children } => {
            ui.horizontal_wrapped(|ui| {
                for child in children.iter().take(MAX_CHILDREN) {
                    render(ui, child, key, events, depth + 1);
                }
            });
        }
        Ui::Heading { text } => {
            ui.heading(text);
        }
        Ui::Label { text } => {
            ui.label(text);
        }
        Ui::Separator => {
            ui.separator();
        }
        Ui::Button { text, action } => {
            if ui.button(text).clicked() {
                push(events, key, action, Value::Null);
            }
        }
        Ui::Checkbox {
            text,
            value,
            action,
        } => {
            let mut checked = *value;
            if ui.checkbox(&mut checked, text).changed() {
                push(events, key, action, json!(checked));
            }
        }
        Ui::Slider {
            text,
            value,
            min,
            max,
            action,
        } => {
            if !(min.is_finite() && max.is_finite() && min <= max && value.is_finite()) {
                ui.colored_label(ui.visuals().error_fg_color, "invalid slider range");
                return;
            }
            let mut current = *value;
            if ui
                .add(egui::Slider::new(&mut current, *min..=*max).text(text))
                .changed()
            {
                push(events, key, action, json!(current));
            }
        }
        Ui::TextInput {
            text,
            value,
            action,
        } => {
            let id = ui.id().with(("wasm_text", action));
            let mut buffer = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| value.clone());
            let response = ui
                .horizontal(|ui| {
                    ui.label(text);
                    ui.text_edit_singleline(&mut buffer)
                })
                .inner;
            if response.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, buffer));
            } else {
                if response.lost_focus() && &buffer != value {
                    push(events, key, action, json!(buffer));
                }
                ui.data_mut(|data| data.remove::<String>(id));
            }
        }
        Ui::Select {
            text,
            value,
            options,
            action,
        } => {
            ui.horizontal(|ui| {
                ui.label(text);
                egui::ComboBox::from_id_salt(ui.id().with(("wasm_select", action)))
                    .selected_text(value)
                    .show_ui(ui, |ui| {
                        for option in options.iter().take(MAX_CHILDREN) {
                            if ui.selectable_label(option == value, option).clicked()
                                && option != value
                            {
                                push(events, key, action, json!(option));
                            }
                        }
                    });
            });
        }
        Ui::Graph(graph) => graph_widget(ui, graph, key, events),
        Ui::Tree(tree) => tree_widget(ui, tree, key, events),
    }
}

/// Drag payload of a host-drawn tree row.
#[derive(Clone)]
struct TreeDrag {
    tree: String,
    id: String,
}

fn tree_send(events: &mut Vec<Event>, key: &PanelKey, tree: &str, action: TreeAction) {
    let (name, value) = action.to_event(tree);
    push(events, key, &name, value);
}

fn tree_widget(ui: &mut egui::Ui, tree: &Tree, key: &PanelKey, events: &mut Vec<Event>) {
    let background = ui.interact(
        ui.max_rect(),
        ui.id().with(("wasm_tree_background", &tree.id)),
        egui::Sense::click(),
    );
    if let Some(root) = &tree.root {
        let (_, dropped) = ui.dnd_drop_zone::<TreeDrag, _>(
            egui::Frame::group(ui.style()).inner_margin(egui::Margin::same(3)),
            |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(root);
            },
        );
        if let Some(payload) = dropped {
            if payload.tree == tree.id {
                tree_send(
                    events,
                    key,
                    &tree.id,
                    TreeAction::Move {
                        id: payload.id.clone(),
                        parent: None,
                    },
                );
            }
        }
    }
    for row in tree.rows.iter().take(MAX_CHILDREN * 8) {
        let selected = tree.selected.as_deref() == Some(row.id.as_str());
        let (_, dropped) = ui.dnd_drop_zone::<TreeDrag, _>(
            egui::Frame::default().inner_margin(egui::Margin::same(1)),
            |ui| {
                let mut body = |ui: &mut egui::Ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add_space(row.depth.min(64) as f32 * 14.0);
                        if row.expandable {
                            let arrow = if row.expanded { "▼" } else { "▶" };
                            if ui.small_button(arrow).clicked() {
                                tree_send(
                                    events,
                                    key,
                                    &tree.id,
                                    TreeAction::Toggle(row.id.clone()),
                                );
                            }
                        } else {
                            ui.add_space(19.0);
                        }
                        let response = ui.add_sized(
                            [ui.available_width(), 22.0],
                            egui::Button::new(&row.label)
                                .selected(selected)
                                .frame(false),
                        );
                        if response.clicked() {
                            response.request_focus();
                            tree_send(
                                events,
                                key,
                                &tree.id,
                                TreeAction::Select(Some(row.id.clone())),
                            );
                        }
                        if !tree.menu.is_empty() {
                            response.context_menu(|ui| {
                                for item in &tree.menu {
                                    if ui.button(&item.label).clicked() {
                                        tree_send(
                                            events,
                                            key,
                                            &tree.id,
                                            TreeAction::Menu {
                                                action: item.action.clone(),
                                                id: Some(row.id.clone()),
                                            },
                                        );
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                        if selected
                            && response.has_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Delete))
                        {
                            tree_send(events, key, &tree.id, TreeAction::Delete(row.id.clone()));
                        }
                    });
                };
                if row.draggable {
                    ui.dnd_drag_source(
                        ui.id().with(("wasm_tree_drag", &tree.id, &row.id)),
                        TreeDrag {
                            tree: tree.id.clone(),
                            id: row.id.clone(),
                        },
                        body,
                    );
                } else {
                    body(ui);
                }
            },
        );
        if let Some(payload) = dropped {
            if payload.tree == tree.id && payload.id != row.id {
                tree_send(
                    events,
                    key,
                    &tree.id,
                    TreeAction::Move {
                        id: payload.id.clone(),
                        parent: Some(row.id.clone()),
                    },
                );
            }
        }
    }
    if tree.menu.iter().any(|item| !item.item_only) {
        background.context_menu(|ui| {
            for item in tree.menu.iter().filter(|item| !item.item_only) {
                if ui.button(&item.label).clicked() {
                    tree_send(
                        events,
                        key,
                        &tree.id,
                        TreeAction::Menu {
                            action: item.action.clone(),
                            id: None,
                        },
                    );
                    ui.close_menu();
                }
            }
        });
    }
}

/// Per-graph interaction state kept in egui memory.
#[derive(Clone, Default)]
struct GraphView {
    pan: egui::Vec2,
    drag: Option<(String, egui::Vec2)>,
    wire: Option<(String, String)>,
}

fn pin_y(rect: egui::Rect, index: usize) -> f32 {
    rect.top() + HEADER + PIN_ROW * (index as f32 + 0.5)
}

fn bezier(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, stroke: egui::Stroke) {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let points = [
        from,
        from + egui::vec2(dx, 0.0),
        to - egui::vec2(dx, 0.0),
        to,
    ];
    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
        points,
        false,
        egui::Color32::TRANSPARENT,
        stroke,
    ));
}

fn midpoint(from: egui::Pos2, to: egui::Pos2) -> egui::Pos2 {
    let dx = ((to.x - from.x).abs() * 0.5).max(40.0);
    let c1 = from + egui::vec2(dx, 0.0);
    let c2 = to - egui::vec2(dx, 0.0);
    egui::pos2(
        0.125 * from.x + 0.375 * c1.x + 0.375 * c2.x + 0.125 * to.x,
        0.125 * from.y + 0.375 * c1.y + 0.375 * c2.y + 0.125 * to.y,
    )
}

fn graph_widget(ui: &mut egui::Ui, graph: &Graph, key: &PanelKey, events: &mut Vec<Event>) {
    let id = ui.id().with(("wasm_graph", &graph.id));
    let mut view: GraphView = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    let send = |events: &mut Vec<Event>, action: GraphAction| {
        let (name, value) = action.to_event(&graph.id);
        push(events, key, &name, value);
    };
    let height = graph.height.clamp(120.0, 2000.0);
    let size = egui::vec2(ui.available_width().max(240.0), height);
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click_and_drag());
    let rect = response.rect;
    let painter = painter.with_clip_rect(rect);
    let visuals = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        view.pan += response.drag_delta();
    }
    let origin = rect.min + view.pan;
    let spacing = 24.0;
    let grid = visuals.weak_text_color().gamma_multiply(0.25);
    let start = egui::pos2(
        rect.left() + view.pan.x.rem_euclid(spacing),
        rect.top() + view.pan.y.rem_euclid(spacing),
    );
    let mut y = start.y;
    while y < rect.bottom() {
        let mut x = start.x;
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), 1.0, grid);
            x += spacing;
        }
        y += spacing;
    }

    let rects: BTreeMap<&str, egui::Rect> = graph
        .nodes
        .iter()
        .take(MAX_CHILDREN)
        .map(|node| {
            let mut min = origin + egui::vec2(node.x, node.y);
            if let Some((dragged, offset)) = &view.drag {
                if dragged == &node.id {
                    min += *offset;
                }
            }
            let rows = node.inputs.len().max(node.outputs.len()).max(1) as f32;
            let size = egui::vec2(NODE_WIDTH, HEADER + rows * PIN_ROW + 6.0);
            (node.id.as_str(), egui::Rect::from_min_size(min, size))
        })
        .collect();
    let output_pos = |node: &str, pin: &str| -> Option<egui::Pos2> {
        let found = graph.nodes.iter().find(|candidate| candidate.id == node)?;
        let index = found.outputs.iter().position(|name| name == pin)?;
        let rect = rects.get(node)?;
        Some(egui::pos2(rect.right(), pin_y(*rect, index)))
    };
    let input_pos = |node: &str, pin: &str| -> Option<egui::Pos2> {
        let found = graph.nodes.iter().find(|candidate| candidate.id == node)?;
        let index = found.inputs.iter().position(|name| name == pin)?;
        let rect = rects.get(node)?;
        Some(egui::pos2(rect.left(), pin_y(*rect, index)))
    };

    let edge_color = visuals.widgets.active.fg_stroke.color;
    for (index, edge) in graph.edges.iter().take(MAX_CHILDREN * 4).enumerate() {
        let (Some(from), Some(to)) = (
            output_pos(&edge.from, &edge.from_pin),
            input_pos(&edge.to, &edge.to_pin),
        ) else {
            continue;
        };
        bezier(&painter, from, to, egui::Stroke::new(2.0_f32, edge_color));
        let handle = midpoint(from, to);
        let handle_response = ui
            .interact(
                egui::Rect::from_center_size(handle, egui::vec2(12.0, 12.0)),
                id.with(("edge", index)),
                egui::Sense::click(),
            )
            .on_hover_text("Нажмите, чтобы удалить связь");
        let color = if handle_response.hovered() {
            visuals.error_fg_color
        } else {
            edge_color
        };
        painter.circle_filled(handle, 4.0, color);
        if handle_response.clicked() {
            send(events, GraphAction::Disconnect(edge.clone()));
        }
    }

    let text_color = visuals.strong_text_color();
    for node in graph.nodes.iter().take(MAX_CHILDREN) {
        let Some(&node_rect) = rects.get(node.id.as_str()) else {
            continue;
        };
        let node_response = ui.interact(
            node_rect,
            id.with(("node", &node.id)),
            egui::Sense::click_and_drag(),
        );
        if node_response.drag_started_by(egui::PointerButton::Primary) {
            view.drag = Some((node.id.clone(), egui::Vec2::ZERO));
        }
        if node_response.dragged_by(egui::PointerButton::Primary) {
            if let Some((dragged, offset)) = &mut view.drag {
                if dragged == &node.id {
                    *offset += node_response.drag_delta();
                }
            }
        }
        if node_response.drag_stopped() {
            if let Some((dragged, offset)) = view.drag.take() {
                if dragged == node.id && offset.length() > 0.5 {
                    send(
                        events,
                        GraphAction::Move {
                            id: node.id.clone(),
                            x: node.x + offset.x,
                            y: node.y + offset.y,
                        },
                    );
                }
            }
        }
        if node_response.clicked() {
            send(events, GraphAction::Select(Some(node.id.clone())));
        }
        node_response.context_menu(|ui| {
            if ui.button("Удалить узел").clicked() {
                send(events, GraphAction::Delete(node.id.clone()));
                ui.close_menu();
            }
        });

        let selected = graph.selected.as_deref() == Some(node.id.as_str());
        let header_color = node
            .color
            .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
            .unwrap_or(visuals.widgets.inactive.bg_fill);
        painter.rect_filled(node_rect, 6.0, visuals.window_fill);
        painter.rect_filled(
            egui::Rect::from_min_size(node_rect.min, egui::vec2(NODE_WIDTH, HEADER)),
            6.0,
            header_color,
        );
        let outline = if selected {
            egui::Stroke::new(2.0_f32, visuals.selection.stroke.color)
        } else {
            egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color)
        };
        painter.rect_stroke(node_rect, 6.0, outline, egui::StrokeKind::Inside);
        painter.text(
            node_rect.min + egui::vec2(8.0, HEADER * 0.5),
            egui::Align2::LEFT_CENTER,
            &node.title,
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );
        if !node.subtitle.is_empty() {
            painter.text(
                egui::pos2(node_rect.right() - 8.0, node_rect.top() + HEADER * 0.5),
                egui::Align2::RIGHT_CENTER,
                &node.subtitle,
                egui::FontId::proportional(11.0),
                egui::Color32::from_white_alpha(200),
            );
        }
        for (index, pin) in node.inputs.iter().enumerate() {
            let pos = egui::pos2(node_rect.left(), pin_y(node_rect, index));
            painter.circle_filled(pos, PIN_RADIUS, edge_color);
            painter.text(
                pos + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                pin,
                egui::FontId::proportional(12.0),
                text_color,
            );
        }
        for (index, pin) in node.outputs.iter().enumerate() {
            let pos = egui::pos2(node_rect.right(), pin_y(node_rect, index));
            painter.circle_filled(pos, PIN_RADIUS, edge_color);
            painter.text(
                pos - egui::vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                pin,
                egui::FontId::proportional(12.0),
                text_color,
            );
            let pin_response = ui
                .interact(
                    egui::Rect::from_center_size(pos, egui::vec2(16.0, 16.0)),
                    id.with(("out", &node.id, pin)),
                    egui::Sense::drag(),
                )
                .on_hover_text("Перетащите на вход другого узла");
            if pin_response.drag_started() {
                view.wire = Some((node.id.clone(), pin.clone()));
            }
        }
    }

    if let Some((from, pin)) = view.wire.clone() {
        let pointer = ui.input(|input| input.pointer.latest_pos());
        if let (Some(start), Some(pointer)) = (output_pos(&from, &pin), pointer) {
            bezier(
                &painter,
                start,
                pointer,
                egui::Stroke::new(2.0_f32, visuals.selection.stroke.color),
            );
        }
        if ui.input(|input| input.pointer.any_released()) {
            view.wire = None;
            if let Some(pointer) = pointer {
                let target = graph.nodes.iter().find_map(|node| {
                    node.inputs.iter().find_map(|input| {
                        let pos = input_pos(&node.id, input)?;
                        (pos.distance(pointer) < 12.0 && node.id != from).then(|| Edge {
                            from: from.clone(),
                            from_pin: pin.clone(),
                            to: node.id.clone(),
                            to_pin: input.clone(),
                        })
                    })
                });
                if let Some(edge) = target {
                    send(events, GraphAction::Connect(edge));
                }
            }
        }
    }

    if response.clicked() {
        send(events, GraphAction::Select(None));
    }
    let hovered = ui
        .input(|input| input.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    if hovered && !ui.ctx().wants_keyboard_input() {
        if let Some(selected) = &graph.selected {
            if ui.input(|input| input.key_pressed(egui::Key::Delete)) {
                send(events, GraphAction::Delete(selected.clone()));
            }
        }
    }
    ui.add_space(4.0);
    ui.weak(
        "ЛКМ — перетащить узел, от выхода к входу — связь, ПКМ/СКМ — сдвиг холста, Del — удалить",
    );
    ui.data_mut(|data| data.insert_temp(id, view));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::ui::GraphNode;

    fn key() -> PanelKey {
        PanelKey {
            namespace: "demo".into(),
            id: "main".into(),
        }
    }

    fn run(tree: &Ui, input: egui::RawInput) -> Vec<Event> {
        let ctx = egui::Context::default();
        let mut events = Vec::new();
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| render(ui, tree, &key(), &mut events, 0));
        });
        events
    }

    #[test]
    fn renders_every_widget_without_events() {
        let tree = Ui::column([
            Ui::heading("Title"),
            Ui::row([Ui::label("a"), Ui::separator(), Ui::button("Go", "go")]),
            Ui::checkbox("Loop", true, "loop"),
            Ui::slider("Speed", 1.0, 0.0, 2.0, "speed"),
            Ui::slider("Broken", 1.0, 2.0, 0.0, "broken"),
            Ui::text_input("Name", "x", "rename"),
            Ui::select("Mode", "a", ["a".to_string(), "b".to_string()], "mode"),
            Ui::tree(Tree {
                id: "nodes".into(),
                rows: vec![
                    axiom_plugin_sdk::ui::TreeRow::new("1", "Root", 0).expandable(true),
                    axiom_plugin_sdk::ui::TreeRow::new("2", "Child", 1),
                ],
                selected: Some("2".into()),
                root: Some("Scene".into()),
                menu: vec![axiom_plugin_sdk::ui::MenuItem::new("Add", "add", false)],
            }),
            Ui::graph(Graph {
                id: "g".into(),
                nodes: vec![
                    GraphNode::new("a", "A", 0.0, 0.0).outputs(&["out"]),
                    GraphNode::new("b", "B", 220.0, 0.0).inputs(&["in"]),
                ],
                edges: vec![Edge {
                    from: "a".into(),
                    from_pin: "out".into(),
                    to: "b".into(),
                    to_pin: "in".into(),
                }],
                selected: Some("a".into()),
                height: 240.0,
            }),
        ]);
        // Two frames: layout, then a frame with no input.
        assert!(run(&tree, egui::RawInput::default()).is_empty());
        assert!(run(&tree, egui::RawInput::default()).is_empty());
    }

    /// End-to-end with a real module: set AXIOM_TEST_HIERARCHY_PLUGIN to an
    /// installed `hierarchy_tree` directory (CI does after building it).
    #[test]
    fn wasm_hierarchy_replaces_native_view_and_edits_the_project() {
        let Some(source) = std::env::var_os("AXIOM_TEST_HIERARCHY_PLUGIN") else {
            eprintln!("skipped: AXIOM_TEST_HIERARCHY_PLUGIN not set");
            return;
        };
        let source = std::path::PathBuf::from(source);
        let root = std::env::temp_dir().join(format!("axiom-hierarchy-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plugin = root.join("plugins/hierarchy_tree");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        for file in ["axiom-plugin.json", "plugin.wasm"] {
            std::fs::copy(source.join(file), plugin.join(file)).unwrap();
        }
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../contracts/hierarchy_view.v1.json"),
            root.join("contracts/hierarchy_view.v1.json"),
        )
        .unwrap();
        axiom_wasm::approve(&root.join("plugins"), "hierarchy_tree").unwrap();
        let mut app = crate::shell::build_with_wasm_plugins(
            &root,
            Vec::new(),
            Vec::new(),
            None,
            Some(&root.join("plugins")),
        )
        .unwrap();
        let engine = app.engine_mut();
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        let car = session.add_cube().unwrap();
        let wheel = session.add_cube().unwrap();

        let mut panels = WasmPanels::default();
        panels.refresh(engine);
        assert!(
            panels.available.is_empty(),
            "tool panels are not floating windows"
        );
        {
            let tools = panels.tools.borrow();
            let (provider, tree) = tools
                .trees
                .get(HIERARCHY_TOOL)
                .expect("wasm provider active");
            assert_eq!(provider, "hierarchy_tree");
            let Ok(Ui::Column { children }) = tree else {
                panic!("unexpected tree {tree:?}")
            };
            let Ui::Tree(rows) = &children[0] else {
                panic!("first child must be the tree")
            };
            assert_eq!(rows.rows.len(), 2);
        }

        let (action, value) = TreeAction::Move {
            id: wheel.to_string(),
            parent: Some(car.to_string()),
        }
        .to_event("nodes");
        panels.tools.borrow_mut().events.push((
            PanelKey {
                namespace: HIERARCHY_TOOL.into(),
                id: "hierarchy".into(),
            },
            action,
            value,
        ));
        assert!(panels.apply(engine));
        assert_eq!(panels.status, None);
        let session = engine.services().get::<ProjectSession>().unwrap();
        let moved = session
            .project()
            .scene
            .nodes
            .iter()
            .find(|node| node.id == wheel)
            .unwrap();
        assert_eq!(moved.parent, Some(car));
        assert_eq!(session.selected(), Some(wheel));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deep_trees_are_cut_off() {
        let mut tree = Ui::label("leaf");
        for _ in 0..(MAX_DEPTH + 5) {
            tree = Ui::column([tree]);
        }
        assert!(run(&tree, egui::RawInput::default()).is_empty());
    }

    #[test]
    fn edge_midpoint_lies_between_pins() {
        let m = midpoint(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        assert!((m.x - 50.0).abs() < 1e-3 && (m.y - 25.0).abs() < 1e-3);
    }
}
