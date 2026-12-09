//! Declarative editor UI (schema revision 1). A plugin returns a [`Ui`] tree
//! from its `ui_panel` command; the editor draws it and sends each user
//! action to `ui_event` as `{panel, action, value}`. The same tree is plain
//! JSON, so agents can read panels and send the same events.
//!
//! Graph widgets are drawn and edited by the host. Their actions are
//! `"<graph id>:connect"`, `":disconnect"`, `":move"`, `":select"` and
//! `":delete"`; parse them with [`graph_action`].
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
    TextInput {
        text: String,
        value: String,
        action: String,
    },
    Select {
        text: String,
        value: String,
        options: Vec<String>,
        action: String,
    },
    Graph(Graph),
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
        }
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

    pub fn text_input(text: impl Into<String>, value: impl Into<String>, action: &str) -> Self {
        Self::TextInput {
            text: text.into(),
            value: value.into(),
            action: action.into(),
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
        }
    }

    pub fn graph(graph: Graph) -> Self {
        Self::Graph(graph)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
