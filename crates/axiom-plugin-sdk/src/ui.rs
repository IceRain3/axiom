//! Declarative editor UI (schema revision 1). A plugin returns a [`Ui`] tree
//! from its `ui_panel` command; the editor draws it and sends each user
//! action to `ui_event` as `{panel, action, value}`. The same tree is plain
//! JSON, so agents can read panels and send the same events.
//!
//! Graph widgets are drawn and edited by the host. Their actions are
//! `"<graph id>:connect"`, `":disconnect"`, `":move"`, `":select"` and
//! `":delete"`; parse them with [`graph_action`]. Trees ([`tree_action`])
//! and asset grids ([`assets_action`]) work the same way.
//!
//! Drag and drop: rows of trees and items of asset grids are draggable.
//! Dropping on the same widget is a `move`; dropping an item of another
//! widget of the same plugin is a `drop` when the target lists that widget
//! id in `accept`. Items with an `asset` path can also be dropped onto any
//! plugin's widget that accepts [`ASSET`] (Unity-style drag of project
//! files onto objects).
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ui {
    Column {
        children: Vec<Ui>,
    },
    Row {
        children: Vec<Ui>,
    },
    Heading {
        text: String,
    },
    Label {
        text: String,
    },
    Separator,
    Button {
        text: String,
        action: String,
        /// Drawn as pressed (toggle buttons, tabs).
        #[serde(default, skip_serializing_if = "is_false")]
        selected: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        disabled: bool,
        /// Shown when the pointer rests on the button.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        tooltip: String,
    },
    /// Small dimmed text (hints, status lines).
    Hint {
        text: String,
    },
    Checkbox {
        text: String,
        value: bool,
        action: String,
    },
    Slider {
        text: String,
        value: f64,
        min: f64,
        max: f64,
        action: String,
    },
    /// Single-line text. Sent when the field loses focus, or on every
    /// change when `live` (search fields). `hint` is shown while empty.
    TextInput {
        text: String,
        value: String,
        action: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        hint: String,
        #[serde(default, skip_serializing_if = "is_false")]
        live: bool,
    },
    /// Multi-line text; sent when the field loses focus. `code` uses a
    /// monospace font and keeps tabs.
    TextArea {
        text: String,
        value: String,
        #[serde(default = "default_rows")]
        rows: u32,
        #[serde(default)]
        code: bool,
        action: String,
        /// Shown but not editable; no events.
        #[serde(default, skip_serializing_if = "is_false")]
        read_only: bool,
    },
    /// RGBA colour (0..1, unmultiplied); sent on change as [r, g, b, a].
    Color {
        text: String,
        value: [f32; 4],
        action: String,
    },
    /// Draggable number field without a fixed range (positions, sizes).
    Number {
        text: String,
        value: f64,
        #[serde(default = "default_speed")]
        speed: f64,
        action: String,
        /// The selected objects differ: shown as "—" until edited.
        #[serde(default, skip_serializing_if = "is_false")]
        mixed: bool,
    },
    Select {
        text: String,
        value: String,
        options: Vec<String>,
        action: String,
        /// After `options`, the host offers the objects of the scene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        objects: Option<SceneObjects>,
        /// Told when the mouse rests on it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        tooltip: String,
    },
    Graph(Graph),
    Tree(Tree),
    /// Two panes side by side with a draggable divider; fills the height
    /// available to it. The host remembers the divider per `id`.
    Split {
        id: String,
        left: Box<Ui>,
        right: Box<Ui>,
        /// Initial width of the left pane in points.
        #[serde(default = "default_split")]
        width: f32,
    },
    /// Grid or list of files and folders with icons and image previews,
    /// selection, inline rename, drag and drop and a context menu.
    Assets(Assets),
    /// Clickable path; sends `action` with the clicked item id.
    Breadcrumbs {
        items: Vec<Crumb>,
        action: String,
    },
    /// Drop-down button; each entry sends its `action` with no value.
    /// `search` adds a filter field; `wide` makes the button full width
    /// (Unity's Add Component).
    Menu {
        text: String,
        items: Vec<MenuItem>,
        #[serde(default, skip_serializing_if = "is_false")]
        search: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        wide: bool,
        /// Categories, in order, shown as Unity's Add Component pages
        /// (also when empty). Items name theirs in `MenuItem::group`;
        /// plugins add items with menu entries in `"Компонент/<group>"`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        groups: Vec<String>,
    },
    /// A collapsible component block with a header bar: fold arrow, icon,
    /// title and a "⋮" menu whose entries send their `action`. The host
    /// remembers the open state per `id`; `open` is the initial state.
    Component {
        id: String,
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        icon: String,
        #[serde(default = "yes")]
        open: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        menu: Vec<MenuItem>,
        children: Vec<Ui>,
        /// A checkbox in the header (Unity's component enabled box): its
        /// state and the action sent with the new state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<(bool, String)>,
    },
    /// A labelled inspector row: the label column on the left, the value
    /// widgets filling the rest (their own labels are not shown).
    Property {
        text: String,
        children: Vec<Ui>,
    },
    /// Number fields with coloured X/Y/Z(/W) labels in one row. Each edit
    /// sends `action` with `{"axis": index, "value": number}`.
    Vector {
        values: Vec<f64>,
        speed: f64,
        action: String,
        /// Per axis: the selected objects differ ("—" until edited).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mixed: Vec<bool>,
        /// Axis letters in place of X/Y/Z/W (one or two characters each).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<String>,
    },
    /// Where the host inserts its own content: `inspector.components` is
    /// the component sections of the selected object (the Inspector).
    Slot {
        name: String,
    },
    /// A small icon of a kind (see [`AssetItem::icon`]; also transform,
    /// collider, camera, object).
    Icon {
        kind: String,
    },
    /// Preview of an image file of the project (path relative to the
    /// asset root), at most `size` points on its longer side.
    Image {
        path: String,
        #[serde(default = "default_image")]
        size: f32,
    },
    /// A line chart of `values` (oldest first, at most 1024) between `min`
    /// and `max` with a dashed line at `marker` (e.g. a frame budget).
    Plot {
        values: Vec<f32>,
        min: f32,
        max: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<f32>,
        #[serde(default = "default_plot")]
        height: f32,
    },
    /// Rows of keys over time (see [`Timeline`]).
    Timeline(Timeline),
}

/// A row of a [`Timeline`]: something with keys.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineRow {
    pub id: String,
    pub label: String,
    /// Seconds, in order.
    pub times: Vec<f32>,
}

/// A host-drawn time line with rows of keys. A click or a drag on the ruler
/// sends `"<id>:seek"`, keys are picked with a click (Ctrl: one more) or a
/// frame around them and dragged, Delete deletes them; parse the events with
/// [`timeline_action`]. The Ctrl+wheel zooms, the wheel scrolls.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub id: String,
    pub rows: Vec<TimelineRow>,
    pub time: f32,
    pub duration: f32,
    /// Frames a second: times sent fall on them.
    pub rate: f32,
    /// Picked keys: row and time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<(String, f32)>,
    #[serde(default = "default_plot")]
    pub height: f32,
}

/// What a person did on a [`Timeline`].
#[derive(Debug, Clone, PartialEq)]
pub enum TimelineAction {
    Seek(f32),
    /// These keys are picked now.
    Select(Vec<(String, f32)>),
    /// Move the picked keys by so many seconds.
    Move(f32),
    Delete,
}

impl TimelineAction {
    /// The `(action, value)` pair the editor sends for this edit.
    pub fn to_event(&self, timeline: &str) -> (String, Value) {
        let (kind, value) = match self {
            Self::Seek(time) => ("seek", serde_json::json!(time)),
            Self::Select(keys) => ("select", serde_json::json!(keys)),
            Self::Move(by) => ("move", serde_json::json!(by)),
            Self::Delete => ("delete", Value::Null),
        };
        (format!("{timeline}:{kind}"), value)
    }
}

/// Parse a time line event: its id and what was done.
pub fn timeline_action(action: &str, value: &Value) -> Option<(String, TimelineAction)> {
    let (id, kind) = action.split_once(':')?;
    let number = || value.as_f64().map(|value| value as f32);
    let parsed = match kind {
        "seek" => TimelineAction::Seek(number()?),
        "select" => TimelineAction::Select(serde_json::from_value(value.clone()).ok()?),
        "move" => TimelineAction::Move(number()?),
        "delete" => TimelineAction::Delete,
        _ => return None,
    };
    Some((id.to_owned(), parsed))
}

fn default_plot() -> f32 {
    80.0
}

/// Accept value for project file drops from any plugin (see module docs).
pub const ASSET: &str = "asset";

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_split() -> f32 {
    200.0
}

fn default_image() -> f32 {
    160.0
}

fn default_tile() -> f32 {
    72.0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crumb {
    pub id: String,
    pub label: String,
}

impl Crumb {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetView {
    #[default]
    Grid,
    List,
}

/// A host-drawn asset browser. Events are `"<id>:select"`, `":open"`
/// (double click or Enter), `":menu"`, `":move"` (an item dropped on a
/// folder item), `":drop"` (see module docs), `":delete"` (Delete key),
/// `":rename"`, `":rename_cancel"` (inline rename; F2 starts it) and
/// `":duplicate"` (Ctrl+D). Parse them with [`assets_action`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assets {
    pub id: String,
    pub items: Vec<AssetItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
    #[serde(default)]
    pub view: AssetView,
    /// Grid tile size in points.
    #[serde(default = "default_tile")]
    pub size: f32,
    /// Context menu entries; also shown on the empty area with no item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<MenuItem>,
    /// Text shown when there are no items.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty: String,
    /// Status line under the items.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub footer: String,
    /// Start inline rename of this item (e.g. right after creating it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renaming: Option<String>,
    /// The project folder shown here: files dropped from outside of the
    /// editor are copied into it, or into the folder item under the pointer
    /// (its id is its path). The editor does that itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Widget ids of this plugin (or [`ASSET`]) whose items may be dropped
    /// onto folder items.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetItem {
    pub id: String,
    pub label: String,
    /// Icon kind: folder, scene, script, image, model, audio, shader,
    /// material, data, text or file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Secondary text (type, size) shown in the list view and tooltip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Project image drawn instead of the icon (path under the asset root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Project file path carried when the item is dragged to other plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Accepts dropped items (`move` / `drop` events).
    #[serde(default, skip_serializing_if = "is_false")]
    pub folder: bool,
    #[serde(default = "yes")]
    pub draggable: bool,
}

impl AssetItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>, icon: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: icon.into(),
            draggable: true,
            ..Self::default()
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn preview(mut self, path: impl Into<String>) -> Self {
        self.preview = Some(path.into());
        self
    }

    pub fn asset(mut self, path: impl Into<String>) -> Self {
        self.asset = Some(path.into());
        self
    }

    pub fn folder(mut self) -> Self {
        self.folder = true;
        self
    }
}

/// An interaction with a host-drawn asset browser.
#[derive(Debug, Clone, PartialEq)]
pub enum AssetsAction {
    Select(Option<String>),
    Open(String),
    Menu {
        action: String,
        id: Option<String>,
    },
    /// Own item `id` dropped on folder item `to`.
    Move {
        id: String,
        to: String,
    },
    /// `item` of widget `source` (or an [`ASSET`] path) dropped on `to`.
    Drop {
        to: String,
        source: String,
        item: String,
    },
    Delete(String),
    Rename {
        id: String,
        name: String,
    },
    RenameCancel(String),
    Duplicate(String),
}

impl AssetsAction {
    pub fn to_event(&self, assets: &str) -> (String, Value) {
        use serde_json::json;
        let (kind, value) = match self {
            Self::Select(id) => ("select", json!({ "id": id })),
            Self::Open(id) => ("open", json!({ "id": id })),
            Self::Menu { action, id } => ("menu", json!({"action": action, "id": id})),
            Self::Move { id, to } => ("move", json!({"id": id, "to": to})),
            Self::Drop { to, source, item } => {
                ("drop", json!({"to": to, "source": source, "item": item}))
            }
            Self::Delete(id) => ("delete", json!({ "id": id })),
            Self::Rename { id, name } => ("rename", json!({"id": id, "name": name})),
            Self::RenameCancel(id) => ("rename_cancel", json!({ "id": id })),
            Self::Duplicate(id) => ("duplicate", json!({ "id": id })),
        };
        (format!("{assets}:{kind}"), value)
    }
}

/// Parse an asset browser event: `(widget id, action)`.
pub fn assets_action(action: &str, value: &Value) -> Option<(String, AssetsAction)> {
    let (assets, kind) = action.split_once(':')?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let parsed = match kind {
        "select" => AssetsAction::Select(text("id")),
        "open" => AssetsAction::Open(text("id")?),
        "menu" => AssetsAction::Menu {
            action: text("action")?,
            id: text("id"),
        },
        "move" => AssetsAction::Move {
            id: text("id")?,
            to: text("to")?,
        },
        "drop" => AssetsAction::Drop {
            to: text("to")?,
            source: text("source")?,
            item: text("item")?,
        },
        "delete" => AssetsAction::Delete(text("id")?),
        "rename" => AssetsAction::Rename {
            id: text("id")?,
            name: text("name")?,
        },
        "rename_cancel" => AssetsAction::RenameCancel(text("id")?),
        "duplicate" => AssetsAction::Duplicate(text("id")?),
        _ => return None,
    };
    Some((assets.to_owned(), parsed))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub id: String,
    pub nodes: Vec<GraphNode>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
    /// Canvas height in points.
    #[serde(default = "default_height")]
    pub height: f32,
}

fn default_rows() -> u32 {
    8
}

fn default_speed() -> f64 {
    0.1
}

fn default_height() -> f32 {
    320.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Header colour as RGB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
}

impl GraphNode {
    pub fn new(id: &str, title: &str, x: f32, y: f32) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            x,
            y,
            ..Self::default()
        }
    }

    pub fn inputs(mut self, pins: &[&str]) -> Self {
        self.inputs = pins.iter().map(|pin| pin.to_string()).collect();
        self
    }

    pub fn outputs(mut self, pins: &[&str]) -> Self {
        self.outputs = pins.iter().map(|pin| pin.to_string()).collect();
        self
    }

    pub fn subtitle(mut self, text: &str) -> Self {
        self.subtitle = text.into();
        self
    }

    pub fn color(mut self, rgb: [u8; 3]) -> Self {
        self.color = Some(rgb);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub from_pin: String,
    pub to: String,
    pub to_pin: String,
}

impl Ui {
    pub fn column(children: impl IntoIterator<Item = Ui>) -> Self {
        Self::Column {
            children: children.into_iter().collect(),
        }
    }

    pub fn row(children: impl IntoIterator<Item = Ui>) -> Self {
        Self::Row {
            children: children.into_iter().collect(),
        }
    }

    pub fn heading(text: impl Into<String>) -> Self {
        Self::Heading { text: text.into() }
    }

    pub fn separator() -> Self {
        Self::Separator
    }

    pub fn label(text: impl Into<String>) -> Self {
        Self::Label { text: text.into() }
    }

    pub fn button(text: impl Into<String>, action: &str) -> Self {
        Self::Button {
            text: text.into(),
            action: action.into(),
            selected: false,
            disabled: false,
            tooltip: String::new(),
        }
    }

    pub fn hint(text: impl Into<String>) -> Self {
        Self::Hint { text: text.into() }
    }

    pub fn split(id: &str, width: f32, left: Ui, right: Ui) -> Self {
        Self::Split {
            id: id.into(),
            left: Box::new(left),
            right: Box::new(right),
            width,
        }
    }

    pub fn assets(assets: Assets) -> Self {
        Self::Assets(assets)
    }

    pub fn breadcrumbs(items: impl IntoIterator<Item = Crumb>, action: &str) -> Self {
        Self::Breadcrumbs {
            items: items.into_iter().collect(),
            action: action.into(),
        }
    }

    pub fn menu(text: impl Into<String>, items: impl IntoIterator<Item = MenuItem>) -> Self {
        Self::Menu {
            text: text.into(),
            items: items.into_iter().collect(),
            search: false,
            wide: false,
            groups: Vec::new(),
        }
    }

    /// A full-width menu with a search field (Add Component).
    pub fn search_menu(text: impl Into<String>, items: impl IntoIterator<Item = MenuItem>) -> Self {
        Self::Menu {
            text: text.into(),
            items: items.into_iter().collect(),
            search: true,
            wide: true,
            groups: Vec::new(),
        }
    }

    /// Unity's Add Component: a full-width menu with search whose items
    /// are sorted into `groups` (pages listed in this order).
    pub fn component_menu(
        text: impl Into<String>,
        groups: impl IntoIterator<Item = impl Into<String>>,
        items: impl IntoIterator<Item = MenuItem>,
    ) -> Self {
        Self::Menu {
            text: text.into(),
            items: items.into_iter().collect(),
            search: true,
            wide: true,
            groups: groups.into_iter().map(Into::into).collect(),
        }
    }

    pub fn component(
        id: &str,
        title: impl Into<String>,
        icon: &str,
        menu: impl IntoIterator<Item = MenuItem>,
        children: impl IntoIterator<Item = Ui>,
    ) -> Self {
        Self::Component {
            id: id.into(),
            title: title.into(),
            icon: icon.into(),
            open: true,
            menu: menu.into_iter().collect(),
            children: children.into_iter().collect(),
            enabled: None,
        }
    }

    /// Show an enabled checkbox in the component's header; clicking it
    /// sends `action` with the new state. No effect on other widgets.
    pub fn enabled(mut self, on: bool, action: &str) -> Self {
        if let Self::Component { enabled, .. } = &mut self {
            *enabled = Some((on, action.into()));
        }
        self
    }

    /// Start a component collapsed; no effect on other widgets.
    pub fn collapsed(mut self) -> Self {
        if let Self::Component { open, .. } = &mut self {
            *open = false;
        }
        self
    }

    pub fn property(text: impl Into<String>, children: impl IntoIterator<Item = Ui>) -> Self {
        Self::Property {
            text: text.into(),
            children: children.into_iter().collect(),
        }
    }

    pub fn vector(values: impl IntoIterator<Item = f64>, speed: f64, action: &str) -> Self {
        Self::Vector {
            values: values.into_iter().collect(),
            speed,
            action: action.into(),
            mixed: Vec::new(),
            labels: Vec::new(),
        }
    }

    /// Axis letters of a vector in place of X/Y/Z/W; no effect on other
    /// widgets.
    pub fn axis_labels<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        if let Self::Vector { labels, .. } = &mut self {
            *labels = names.into_iter().map(Into::into).collect();
        }
        self
    }

    /// Mark a number, or the axes of a vector, as differing between the
    /// selected objects; no effect on other widgets.
    pub fn mixed(mut self, flags: impl IntoIterator<Item = bool>) -> Self {
        let flags: Vec<bool> = flags.into_iter().collect();
        match &mut self {
            Self::Number { mixed, .. } => *mixed = flags.iter().any(|flag| *flag),
            Self::Vector { mixed, .. } => {
                *mixed = if flags.iter().any(|flag| *flag) {
                    flags
                } else {
                    Vec::new()
                }
            }
            _ => {}
        }
        self
    }

    pub fn slot(name: &str) -> Self {
        Self::Slot { name: name.into() }
    }

    pub fn icon(kind: &str) -> Self {
        Self::Icon { kind: kind.into() }
    }

    pub fn image(path: impl Into<String>, size: f32) -> Self {
        Self::Image {
            path: path.into(),
            size,
        }
    }

    /// Mark a button as pressed; no effect on other widgets.
    pub fn selected(mut self, on: bool) -> Self {
        if let Self::Button { selected, .. } = &mut self {
            *selected = on;
        }
        self
    }

    /// Disable a button; no effect on other widgets.
    pub fn disabled(mut self, off: bool) -> Self {
        if let Self::Button { disabled, .. } = &mut self {
            *disabled = off;
        }
        self
    }

    /// Placeholder of a text input or tooltip of a button or a select; no effect on
    /// other widgets.
    pub fn with_hint(mut self, text: impl Into<String>) -> Self {
        match &mut self {
            Self::TextInput { hint, .. } => *hint = text.into(),
            Self::Button { tooltip, .. } | Self::Select { tooltip, .. } => *tooltip = text.into(),
            _ => {}
        }
        self
    }

    /// Send a text input on every change; no effect on other widgets.
    pub fn live(mut self) -> Self {
        if let Self::TextInput { live, .. } = &mut self {
            *live = true;
        }
        self
    }

    /// Make a text area read-only; no effect on other widgets.
    pub fn read_only(mut self) -> Self {
        if let Self::TextArea { read_only, .. } = &mut self {
            *read_only = true;
        }
        self
    }

    pub fn checkbox(text: impl Into<String>, value: bool, action: &str) -> Self {
        Self::Checkbox {
            text: text.into(),
            value,
            action: action.into(),
        }
    }

    pub fn slider(text: impl Into<String>, value: f64, min: f64, max: f64, action: &str) -> Self {
        Self::Slider {
            text: text.into(),
            value,
            min,
            max,
            action: action.into(),
        }
    }

    pub fn text_area(
        text: impl Into<String>,
        value: impl Into<String>,
        rows: u32,
        code: bool,
        action: &str,
    ) -> Self {
        Self::TextArea {
            text: text.into(),
            value: value.into(),
            rows,
            code,
            action: action.into(),
            read_only: false,
        }
    }

    pub fn color(text: impl Into<String>, value: [f32; 4], action: &str) -> Self {
        Self::Color {
            text: text.into(),
            value,
            action: action.into(),
        }
    }

    pub fn number(text: impl Into<String>, value: f64, speed: f64, action: &str) -> Self {
        Self::Number {
            text: text.into(),
            value,
            speed,
            action: action.into(),
            mixed: false,
        }
    }

    pub fn text_input(text: impl Into<String>, value: impl Into<String>, action: &str) -> Self {
        Self::TextInput {
            text: text.into(),
            value: value.into(),
            action: action.into(),
            hint: String::new(),
            live: false,
        }
    }

    pub fn select(
        text: impl Into<String>,
        value: impl Into<String>,
        options: impl IntoIterator<Item = String>,
        action: &str,
    ) -> Self {
        Self::Select {
            text: text.into(),
            value: value.into(),
            options: options.into_iter().collect(),
            action: action.into(),
            objects: None,
            tooltip: String::new(),
        }
    }

    /// Let a select offer every object of the scene but `except`, however
    /// many there are: the host lists and searches them itself. A chosen
    /// one is sent as `"Name (id)"`, and `value` is written so too. No
    /// effect on other widgets.
    pub fn of_objects(mut self, except: Option<u64>) -> Self {
        if let Self::Select { objects, .. } = &mut self {
            let except = except.and_then(|id| u32::try_from(id).ok());
            *objects = Some(SceneObjects {
                except,
                under: None,
            });
        }
        self
    }

    /// Like [`Ui::of_objects`], only the children of `under` at any depth.
    pub fn of_children(mut self, under: u64) -> Self {
        if let Self::Select { objects, .. } = &mut self {
            *objects = Some(SceneObjects {
                except: None,
                under: u32::try_from(under).ok(),
            });
        }
        self
    }

    pub fn timeline(timeline: Timeline) -> Self {
        Self::Timeline(timeline)
    }

    /// A line chart (see [`Ui::Plot`]).
    pub fn plot(values: impl IntoIterator<Item = f32>, min: f32, max: f32, height: f32) -> Self {
        Self::Plot {
            values: values.into_iter().collect(),
            min,
            max,
            marker: None,
            height,
        }
    }

    /// The dashed reference line of a plot; no effect on other widgets.
    pub fn marker(mut self, value: f32) -> Self {
        if let Self::Plot { marker, .. } = &mut self {
            *marker = Some(value);
        }
        self
    }

    pub fn graph(graph: Graph) -> Self {
        Self::Graph(graph)
    }

    pub fn tree(tree: Tree) -> Self {
        Self::Tree(tree)
    }
}

/// An edit requested on a host-drawn graph.
#[derive(Debug, Clone, PartialEq)]
pub enum GraphAction {
    Connect(Edge),
    Disconnect(Edge),
    Move { id: String, x: f32, y: f32 },
    Select(Option<String>),
    Delete(String),
}

impl GraphAction {
    /// The `(action, value)` pair the editor sends for this edit.
    pub fn to_event(&self, graph: &str) -> (String, Value) {
        let (kind, value) = match self {
            Self::Connect(edge) => ("connect", serde_json::to_value(edge).unwrap_or_default()),
            Self::Disconnect(edge) => {
                ("disconnect", serde_json::to_value(edge).unwrap_or_default())
            }
            Self::Move { id, x, y } => ("move", serde_json::json!({"id": id, "x": x, "y": y})),
            Self::Select(id) => ("select", serde_json::json!({ "id": id })),
            Self::Delete(id) => ("delete", serde_json::json!({ "id": id })),
        };
        (format!("{graph}:{kind}"), value)
    }
}

/// Parse a graph event: returns `(graph id, action)` for `"<graph>:<kind>"`.
pub fn graph_action(action: &str, value: &Value) -> Option<(String, GraphAction)> {
    let (graph, kind) = action.split_once(':')?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let parsed = match kind {
        "connect" => GraphAction::Connect(serde_json::from_value(value.clone()).ok()?),
        "disconnect" => GraphAction::Disconnect(serde_json::from_value(value.clone()).ok()?),
        "move" => GraphAction::Move {
            id: text("id")?,
            x: value.get("x")?.as_f64()? as f32,
            y: value.get("y")?.as_f64()? as f32,
        },
        "select" => GraphAction::Select(text("id")),
        "delete" => GraphAction::Delete(text("id")?),
        _ => return None,
    };
    Some((graph.to_owned(), parsed))
}

/// A host-drawn tree (hierarchy, outline, file list). With a `header` or
/// `filter` the tree fills its tab and only the rows scroll. The plugin supplies
/// visible rows in display order with their depth; the host draws rows,
/// expand arrows, selection, drag and drop and a context menu, and sends
/// `"<tree id>:select"`, `":toggle"`, `":move"`, `":menu"` and `":delete"`
/// events (parse them with [`tree_action`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tree {
    pub id: String,
    pub rows: Vec<TreeRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<String>,
    /// All rows of a multi-selection (`selected` is the primary). A tree
    /// that sets it opts in: Ctrl+click and Shift+click send `extend`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selection: Vec<String>,
    /// Label of a drop zone above the rows that moves an item to the root.
    /// Without it, items cannot be moved to the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Context menu entries; also shown on the empty area with no item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<MenuItem>,
    /// Widget ids of this plugin (or [`ASSET`]) whose items may be dropped
    /// onto rows or the root zone (`drop` events).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<String>,
    /// A header row above the rows (Unity's scene row: bold, with
    /// `header_icon` and a ⋮ menu of the empty-area `menu` entries). With
    /// `root` it is the root drop zone and shows `root` while an item is
    /// dragged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header_icon: String,
    /// A search field above the rows showing this text; edits send
    /// `filter` events (the plugin filters its rows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// F2 and a «Переименовать» menu entry edit a row's label in place
    /// (`rename` events).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rename: bool,
    /// Shown instead of rows when there are none (e.g. «Ничего не найдено»).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty: String,
    /// The rows are folders of the project, by path: files dropped on one
    /// from outside of the editor are copied into it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folders: bool,
    /// A double click on a row sends `open`. Without it, it folds and
    /// unfolds the row like its arrow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opens: bool,
    /// The rows are scene objects by id: the host shows the project's
    /// selection and changes it on clicks itself, without `select` and
    /// `extend` events and without rendering the panel again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub objects: bool,
    /// The host makes the rows itself: the objects of the open scene,
    /// children under their parents, or those whose names contain `filter`.
    /// `rows` stays empty, so a scene of any size costs the plugin nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneRows>,
}

/// Which objects of the scene a [`Ui::Select`] offers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneObjects {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub except: Option<u32>,
    /// Only objects below this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under: Option<u32>,
}

/// How the host lists the scene in a [`Tree`] (see [`Tree::scene`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneRows {
    /// Objects whose children are hidden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeRow {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub depth: u32,
    /// Shows an expand arrow.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expandable: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expanded: bool,
    /// Whether the row can be dragged onto another row or the root zone.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub draggable: bool,
    /// Icon kind drawn before the label (see [`AssetItem::icon`]; also
    /// camera and object).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Drawn in the accent colour (Unity's prefab instances are blue).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accent: bool,
    /// Drawn weakly (an object switched off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dim: bool,
}

fn yes() -> bool {
    true
}

impl TreeRow {
    pub fn new(id: impl Into<String>, label: impl Into<String>, depth: u32) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            depth,
            expandable: false,
            expanded: false,
            draggable: true,
            icon: String::new(),
            accent: false,
            dim: false,
        }
    }

    pub fn accent(mut self) -> Self {
        self.accent = true;
        self
    }

    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    pub fn expandable(mut self, expanded: bool) -> Self {
        self.expandable = true;
        self.expanded = expanded;
        self
    }

    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = icon.into();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub label: String,
    pub action: String,
    /// Only offered on an item (true) or also on the empty area (false).
    #[serde(default)]
    pub item_only: bool,
    /// The page of a component menu this item is on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Icon shown next to the item in a component menu (empty: none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// A heading the item is listed under on its component menu page
    /// (items are grouped by section, then sorted by label).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub section: String,
    /// A short note at the right of the item ("×2").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Shown but not choosable (the note or label says why).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    /// Ask for a name first: a component menu opens a page with a text
    /// field starting with this text, and the action gets the entered text
    /// as its value (Unity's New Script).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Place on its component menu page: lower first, then by section and
    /// name.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: u32,
    /// Where the item comes from: shown on hover and, in search results,
    /// at the right of the item.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// A star at the right of the item: whether it is lit and the action
    /// of clicking it, whose value is the new state. The menu stays open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star: Option<(bool, String)>,
    /// A setting of the menu itself: choosing it keeps the menu open, and
    /// search does not list it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub option: bool,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl MenuItem {
    pub fn new(label: impl Into<String>, action: &str, item_only: bool) -> Self {
        Self {
            label: label.into(),
            action: action.into(),
            item_only,
            group: String::new(),
            icon: String::new(),
            section: String::new(),
            note: String::new(),
            disabled: false,
            prompt: None,
            order: 0,
            hint: String::new(),
            star: None,
            option: false,
        }
    }

    /// List the item under a heading on its component menu page.
    pub fn section(mut self, section: &str) -> Self {
        self.section = section.into();
        self
    }

    /// A short note at the right of the item.
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    /// Show the item without letting it be chosen.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Ask for a name (starting with `text`) before running the action
    /// with it as the value.
    pub fn prompt(mut self, text: &str) -> Self {
        self.prompt = Some(text.into());
        self
    }

    /// Place on its component menu page (lower first).
    pub fn order(mut self, order: u32) -> Self {
        self.order = order;
        self
    }

    /// Where the item comes from (hover text, search results).
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// A star toggled by `action` (value: the new state).
    pub fn star(mut self, lit: bool, action: impl Into<String>) -> Self {
        self.star = Some((lit, action.into()));
        self
    }

    /// A setting of the menu itself, which stays open.
    pub fn option(mut self) -> Self {
        self.option = true;
        self
    }

    /// Put the item on a page of a component menu.
    pub fn group(mut self, group: &str) -> Self {
        self.group = group.into();
        self
    }

    /// Show an icon next to the item (Inspector component icon names).
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = icon.into();
        self
    }
}

/// An interaction with a host-drawn tree.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAction {
    Select(Option<String>),
    /// Ctrl+click (`range: false`, toggle) or Shift+click (`range: true`,
    /// from the primary to `id`) on a tree that shows a `selection`.
    Extend {
        id: String,
        range: bool,
    },
    Toggle(String),
    /// A double click on an item of a tree that `opens` them.
    Open(String),
    /// Drop `id` onto `parent` (None: the root zone).
    Move {
        id: String,
        parent: Option<String>,
    },
    /// Context menu entry on an item (or the empty area when None).
    Menu {
        action: String,
        id: Option<String>,
    },
    /// The Delete key on the selected item.
    Delete(String),
    /// `item` of widget `source` (or an [`ASSET`] path) dropped on row
    /// `id` (None: the root zone).
    Drop {
        id: Option<String>,
        source: String,
        item: String,
    },
    /// The search field changed.
    Filter(String),
    /// A row was renamed in place.
    Rename {
        id: String,
        name: String,
    },
}

impl TreeAction {
    pub fn to_event(&self, tree: &str) -> (String, Value) {
        use serde_json::json;
        let (kind, value) = match self {
            Self::Select(id) => ("select", json!({ "id": id })),
            Self::Toggle(id) => ("toggle", json!({ "id": id })),
            Self::Open(id) => ("open", json!({ "id": id })),
            Self::Extend { id, range } => ("extend", json!({ "id": id, "range": range })),
            Self::Move { id, parent } => ("move", json!({"id": id, "parent": parent})),
            Self::Menu { action, id } => ("menu", json!({"action": action, "id": id})),
            Self::Delete(id) => ("delete", json!({ "id": id })),
            Self::Drop { id, source, item } => {
                ("drop", json!({"id": id, "source": source, "item": item}))
            }
            Self::Filter(text) => ("filter", json!({ "text": text })),
            Self::Rename { id, name } => ("rename", json!({"id": id, "name": name})),
        };
        (format!("{tree}:{kind}"), value)
    }
}

/// Parse a tree event: returns `(tree id, action)` for `"<tree>:<kind>"`.
pub fn tree_action(action: &str, value: &Value) -> Option<(String, TreeAction)> {
    let (tree, kind) = action.split_once(':')?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let parsed = match kind {
        "select" => TreeAction::Select(text("id")),
        "toggle" => TreeAction::Toggle(text("id")?),
        "open" => TreeAction::Open(text("id")?),
        "extend" => TreeAction::Extend {
            id: text("id")?,
            range: value.get("range").and_then(Value::as_bool).unwrap_or(false),
        },
        "move" => TreeAction::Move {
            id: text("id")?,
            parent: text("parent"),
        },
        "menu" => TreeAction::Menu {
            action: text("action")?,
            id: text("id"),
        },
        "delete" => TreeAction::Delete(text("id")?),
        "drop" => TreeAction::Drop {
            id: text("id"),
            source: text("source")?,
            item: text("item")?,
        },
        "filter" => TreeAction::Filter(text("text")?),
        "rename" => TreeAction::Rename {
            id: text("id")?,
            name: text("name")?,
        },
        _ => return None,
    };
    Some((tree.to_owned(), parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inspector_widgets_round_trip() {
        let ui = Ui::column([
            Ui::row([Ui::icon("object"), Ui::text_input("", "Cube", "rename")]),
            Ui::component(
                "transform",
                "Transform",
                "transform",
                [MenuItem::new("Reset", "reset", false)],
                [
                    Ui::property("Position", [Ui::vector([1.0, 2.0, 3.0], 0.05, "position")]),
                    Ui::property("Scale", [Ui::number("", 1.0, 0.01, "scale")]),
                ],
            ),
            Ui::component("code", "Code", "script", [], [Ui::label("x")]).collapsed(),
            Ui::slot("inspector.components"),
            Ui::search_menu(
                "Add Component",
                [MenuItem::new("Box Collider", "box", false)],
            ),
        ]);
        let value = serde_json::to_value(&ui).unwrap();
        assert_eq!(value["children"][1]["open"], true);
        assert_eq!(value["children"][2]["open"], false);
        assert_eq!(value["children"][4]["search"], true);
        assert_eq!(serde_json::from_value::<Ui>(value).unwrap(), ui);
        let menu: Ui =
            serde_json::from_value(json!({"type":"menu","text":"m","items":[]})).unwrap();
        assert_eq!(menu, Ui::menu("m", []));
        let block: Ui =
            serde_json::from_value(json!({"type":"component","id":"a","title":"A","children":[]}))
                .unwrap();
        assert!(matches!(block, Ui::Component { open: true, .. }));
    }

    #[test]
    fn asset_browser_round_trips() {
        for action in [
            AssetsAction::Select(None),
            AssetsAction::Select(Some("a.png".into())),
            AssetsAction::Open("Scenes".into()),
            AssetsAction::Menu {
                action: "new_folder".into(),
                id: None,
            },
            AssetsAction::Move {
                id: "a.png".into(),
                to: "Textures".into(),
            },
            AssetsAction::Drop {
                to: "Textures".into(),
                source: "folders".into(),
                item: "Old".into(),
            },
            AssetsAction::Delete("a.png".into()),
            AssetsAction::Rename {
                id: "a.png".into(),
                name: "b".into(),
            },
            AssetsAction::RenameCancel("a.png".into()),
            AssetsAction::Duplicate("a.png".into()),
        ] {
            let (name, value) = action.to_event("files");
            assert_eq!(assets_action(&name, &value), Some(("files".into(), action)));
        }
        let ui = Ui::column([
            Ui::split(
                "split",
                180.0,
                Ui::hint("left"),
                Ui::assets(Assets {
                    id: "files".into(),
                    items: vec![
                        AssetItem::new("Textures", "Textures", "folder").folder(),
                        AssetItem::new("a.png", "a", "image")
                            .preview("a.png")
                            .asset("a.png")
                            .detail("PNG"),
                    ],
                    view: AssetView::List,
                    ..Assets::default()
                }),
            ),
            Ui::breadcrumbs([Crumb::new("", "Assets")], "go"),
            Ui::menu("Create", [MenuItem::new("Folder", "new_folder", false)]),
            Ui::image("a.png", 96.0),
            Ui::button("Grid", "grid").selected(true).disabled(true),
            Ui::text_input("", "", "search").with_hint("Search").live(),
            Ui::text_area("", "x", 2, true, "src").read_only(),
        ]);
        let value = serde_json::to_value(&ui).unwrap();
        assert_eq!(value["children"][0]["right"]["view"], "list");
        assert_eq!(value["children"][4]["selected"], true);
        assert_eq!(serde_json::from_value::<Ui>(value).unwrap(), ui);
        let item: AssetItem = serde_json::from_value(json!({"id":"a","label":"a"})).unwrap();
        assert!(item.draggable && !item.folder);
        let assets: Assets = serde_json::from_value(json!({"id":"f","items":[]})).unwrap();
        assert_eq!((assets.view, assets.size), (AssetView::Grid, 72.0));
    }

    #[test]
    fn ui_tree_is_tagged_json() {
        let tree = Ui::column([
            Ui::heading("States"),
            Ui::button("Add", "add"),
            Ui::graph(Graph {
                id: "g".into(),
                nodes: vec![GraphNode::new("a", "A", 0.0, 0.0).outputs(&["out"])],
                ..Graph::default()
            }),
        ]);
        let value = serde_json::to_value(&tree).unwrap();
        assert_eq!(value["type"], "column");
        assert_eq!(
            value["children"][1],
            json!({"type":"button","text":"Add","action":"add"})
        );
        assert_eq!(value["children"][2]["type"], "graph");
        assert_eq!(value["children"][2]["nodes"][0]["outputs"], json!(["out"]));
        let back: Ui = serde_json::from_value(value).unwrap();
        assert_eq!(back, tree);
        assert!(serde_json::from_value::<Ui>(json!({"type":"label"})).is_err());
    }

    #[test]
    fn graph_actions_round_trip() {
        let edge = Edge {
            from: "a".into(),
            from_pin: "out".into(),
            to: "b".into(),
            to_pin: "in".into(),
        };
        for action in [
            GraphAction::Connect(edge.clone()),
            GraphAction::Disconnect(edge),
            GraphAction::Move {
                id: "a".into(),
                x: 4.0,
                y: -2.5,
            },
            GraphAction::Select(None),
            GraphAction::Select(Some("b".into())),
            GraphAction::Delete("a".into()),
        ] {
            let (name, value) = action.to_event("states");
            assert_eq!(graph_action(&name, &value), Some(("states".into(), action)));
        }
        assert_eq!(graph_action("add", &json!({})), None);
    }

    #[test]
    fn tree_actions_round_trip_and_rows_default_to_draggable() {
        for action in [
            TreeAction::Select(None),
            TreeAction::Select(Some("3".into())),
            TreeAction::Toggle("3".into()),
            TreeAction::Extend {
                id: "3".into(),
                range: true,
            },
            TreeAction::Move {
                id: "3".into(),
                parent: None,
            },
            TreeAction::Move {
                id: "3".into(),
                parent: Some("1".into()),
            },
            TreeAction::Menu {
                action: "add".into(),
                id: None,
            },
            TreeAction::Delete("3".into()),
            TreeAction::Drop {
                id: Some("1".into()),
                source: ASSET.into(),
                item: "Scripts/a.rhai".into(),
            },
        ] {
            let (name, value) = action.to_event("nodes");
            assert_eq!(tree_action(&name, &value), Some(("nodes".into(), action)));
        }
        let row: TreeRow = serde_json::from_value(json!({"id":"1","label":"A"})).unwrap();
        assert!(row.draggable && !row.expandable);
        let tree = Ui::tree(Tree {
            id: "nodes".into(),
            rows: vec![TreeRow::new("1", "A", 0).expandable(true)],
            root: Some("Scene".into()),
            menu: vec![MenuItem::new("Delete", "delete", true)],
            ..Tree::default()
        });
        let value = serde_json::to_value(&tree).unwrap();
        assert_eq!(value["type"], "tree");
        assert_eq!(serde_json::from_value::<Ui>(value).unwrap(), tree);
    }
}
