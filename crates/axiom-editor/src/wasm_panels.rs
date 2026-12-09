//! Editor host for WASM plugin panels. Panels are declarative UI trees
//! (`axiom_plugin_sdk::ui::Ui`) fetched from `<ns>.ui_panel` before each
//! frame; user actions are queued during the frame and sent to
//! `<ns>.ui_event` afterwards, the same commands an agent would use.
//! Graphs are drawn and edited here; plugins only own the model.
use axiom_core::Engine;
use axiom_plugin_sdk::ui::{Edge, Graph, GraphAction, Ui};
use axiom_wasm::{PluginStatus, State, WasmHost};
use serde_json::{json, Value};
use std::collections::BTreeMap;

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

#[derive(Default)]
pub(crate) struct WasmPanels {
    plugins: Vec<PluginStatus>,
    available: Vec<(PanelKey, String)>,
    open: BTreeMap<PanelKey, OpenPanel>,
    events: Vec<Event>,
    reload_requested: bool,
    /// Message for the editor status bar.
    pub status: Option<String>,
}

impl WasmPanels {
    /// Read plugin status and render trees of open panels. Read commands
    /// cannot change engine state, so this is safe before every frame.
    pub fn refresh(&mut self, engine: &Engine) {
        let Some(host) = engine.services().get::<WasmHost>() else {
            self.plugins.clear();
            self.available.clear();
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
            .collect();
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
        for (key, action, value) in std::mem::take(&mut self.events) {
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
