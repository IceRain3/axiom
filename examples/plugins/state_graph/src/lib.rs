//! Example graph tool: a state machine edited through a host-drawn graph
//! panel or the same model through commands. Persisted as plugin data.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{graph_action, Graph, GraphAction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

const PANEL: &str = "states";
const GRAPH: &str = "machine";
const MAX_STATES: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct State {
    id: String,
    name: String,
    x: f32,
    y: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Transition {
    from: String,
    to: String,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Machine {
    states: Vec<State>,
    transitions: Vec<Transition>,
    entry: Option<String>,
    #[serde(default)]
    selected: Option<String>,
    next_id: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddState {
    name: String,
    #[serde(default)]
    x: Option<f32>,
    #[serde(default)]
    y: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: String,
    name: String,
}

impl Machine {
    fn state(&self, id: &str) -> PluginResult<&State> {
        self.states
            .iter()
            .find(|state| state.id == id)
            .ok_or_else(|| {
                PluginError::invalid(format!("no state {id}; list states with state_graph.graph"))
            })
    }

    fn add(&mut self, name: &str, x: Option<f32>, y: Option<f32>) -> PluginResult<String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 64 {
            return Err(PluginError::invalid("name must be 1-64 characters"));
        }
        if self.states.len() >= MAX_STATES {
            return Err(PluginError::invalid("too many states"));
        }
        self.next_id += 1;
        let id = format!("s{}", self.next_id);
        let index = self.states.len() as f32;
        self.states.push(State {
            id: id.clone(),
            name: name.into(),
            x: x.unwrap_or(40.0 + (index % 4.0) * 180.0),
            y: y.unwrap_or(40.0 + (index / 4.0).floor() * 110.0),
        });
        if self.entry.is_none() {
            self.entry = Some(id.clone());
        }
        Ok(id)
    }

    fn remove(&mut self, id: &str) -> PluginResult<()> {
        self.state(id)?;
        self.states.retain(|state| state.id != id);
        self.transitions.retain(|t| t.from != id && t.to != id);
        if self.entry.as_deref() == Some(id) {
            self.entry = self.states.first().map(|state| state.id.clone());
        }
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
        }
        Ok(())
    }

    fn connect(&mut self, from: &str, to: &str) -> PluginResult<bool> {
        self.state(from)?;
        self.state(to)?;
        if from == to {
            return Err(PluginError::invalid(
                "a state cannot transition to itself here",
            ));
        }
        let transition = Transition {
            from: from.into(),
            to: to.into(),
        };
        if self.transitions.contains(&transition) {
            return Ok(false);
        }
        self.transitions.push(transition);
        Ok(true)
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let Some(entry) = &self.entry else {
            if !self.states.is_empty() {
                problems.push("no entry state".into());
            }
            return problems;
        };
        let mut reached = BTreeSet::from([entry.clone()]);
        let mut queue = VecDeque::from([entry.clone()]);
        while let Some(current) = queue.pop_front() {
            for transition in self.transitions.iter().filter(|t| t.from == current) {
                if reached.insert(transition.to.clone()) {
                    queue.push_back(transition.to.clone());
                }
            }
        }
        for state in &self.states {
            if !reached.contains(&state.id) {
                problems.push(format!(
                    "{} ({}) is unreachable from the entry",
                    state.name, state.id
                ));
            }
        }
        problems
    }

    fn graph(&self) -> Graph {
        Graph {
            id: GRAPH.into(),
            nodes: self
                .states
                .iter()
                .map(|state| {
                    let entry = self.entry.as_deref() == Some(state.id.as_str());
                    let node = GraphNode::new(&state.id, &state.name, state.x, state.y)
                        .inputs(&["in"])
                        .outputs(&["out"]);
                    if entry {
                        node.subtitle("entry").color([60, 140, 90])
                    } else {
                        node.color([70, 90, 140])
                    }
                })
                .collect(),
            edges: self
                .transitions
                .iter()
                .map(|t| Edge {
                    from: t.from.clone(),
                    from_pin: "out".into(),
                    to: t.to.clone(),
                    to_pin: "in".into(),
                })
                .collect(),
            selected: self.selected.clone(),
            height: 360.0,
        }
    }

    fn panel(&self) -> Ui {
        let mut children = vec![
            Ui::heading("State machine"),
            Ui::row([
                Ui::button("Add state", "add_state"),
                Ui::label(format!(
                    "{} states, {} transitions",
                    self.states.len(),
                    self.transitions.len()
                )),
            ]),
            Ui::graph(self.graph()),
        ];
        if let Some(state) = self
            .selected
            .as_deref()
            .and_then(|id| self.states.iter().find(|state| state.id == id))
        {
            children.push(Ui::separator());
            children.push(Ui::text_input("Name", state.name.clone(), "rename"));
            children.push(Ui::row([
                Ui::button("Set as entry", "set_entry"),
                Ui::button("Delete state", "delete_selected"),
            ]));
        }
        let problems = self.problems();
        if !problems.is_empty() {
            children.push(Ui::separator());
            children.extend(problems.into_iter().map(|p| Ui::label(format!("⚠ {p}"))));
        }
        Ui::column(children)
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        if let Some((graph, action)) = graph_action(&event.action, &event.value) {
            if graph != GRAPH {
                return Err(PluginError::invalid(format!("no graph {graph}")));
            }
            return match action {
                GraphAction::Connect(edge) | GraphAction::Disconnect(edge)
                    if edge.from_pin != "out" || edge.to_pin != "in" =>
                {
                    Err(PluginError::invalid("connect an out pin to an in pin"))
                }
                GraphAction::Connect(edge) => self.connect(&edge.from, &edge.to).map(|_| ()),
                GraphAction::Disconnect(edge) => {
                    self.transitions
                        .retain(|t| t.from != edge.from || t.to != edge.to);
                    Ok(())
                }
                GraphAction::Move { id, x, y } => {
                    let state = self
                        .states
                        .iter_mut()
                        .find(|state| state.id == id)
                        .ok_or_else(|| PluginError::invalid(format!("no state {id}")))?;
                    state.x = x;
                    state.y = y;
                    Ok(())
                }
                GraphAction::Select(id) => {
                    self.selected = id;
                    Ok(())
                }
                GraphAction::Delete(id) => self.remove(&id),
            };
        }
        match event.action.as_str() {
            "add_state" => {
                let name = format!("State {}", self.next_id + 1);
                let id = self.add(&name, None, None)?;
                self.selected = Some(id);
                Ok(())
            }
            "rename" => {
                let id = self
                    .selected
                    .clone()
                    .ok_or_else(|| PluginError::invalid("nothing selected"))?;
                let name = event.value.as_str().unwrap_or_default().to_owned();
                self.rename(&id, &name)
            }
            "set_entry" => {
                let id = self
                    .selected
                    .clone()
                    .ok_or_else(|| PluginError::invalid("nothing selected"))?;
                self.entry = Some(id);
                Ok(())
            }
            "delete_selected" => {
                let id = self
                    .selected
                    .clone()
                    .ok_or_else(|| PluginError::invalid("nothing selected"))?;
                self.remove(&id)
            }
            other => Err(PluginError::invalid(format!("unknown action {other}"))),
        }
    }

    fn rename(&mut self, id: &str, name: &str) -> PluginResult<()> {
        if name.trim().is_empty() || name.len() > 64 {
            return Err(PluginError::invalid("name must be 1-64 characters"));
        }
        let state = self
            .states
            .iter_mut()
            .find(|state| state.id == id)
            .ok_or_else(|| PluginError::invalid(format!("no state {id}")))?;
        state.name = name.trim().into();
        Ok(())
    }

    fn persist(&self) -> PluginResult<()> {
        let mut stored = self.clone();
        stored.selected = None;
        host::data::set(
            &serde_json::to_value(&stored).map_err(|e| PluginError::invalid(e.to_string()))?,
        )
    }
}

impl Plugin for Machine {
    fn describe() -> Description {
        let id = json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false});
        let pair = json!({"type":"object","properties":{"from":{"type":"string"},"to":{"type":"string"}},"required":["from","to"],"additionalProperties":false});
        Description::new()
            .command(Command::read("graph").describe("States (id, name, position), transitions and the entry state."))
            .command(Command::read("validate").describe("Problems such as states unreachable from the entry."))
            .command(
                Command::write("add_state")
                    .describe("Add a state; returns its id. The first state becomes the entry.")
                    .input(json!({"type":"object","properties":{"name":{"type":"string"},"x":{"type":"number"},"y":{"type":"number"}},"required":["name"],"additionalProperties":false})),
            )
            .command(Command::write("remove_state").describe("Remove a state and its transitions.").input(id.clone()))
            .command(
                Command::write("rename_state")
                    .describe("Rename a state.")
                    .input(json!({"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"}},"required":["id","name"],"additionalProperties":false})),
            )
            .command(Command::write("connect").describe("Add a transition between two states.").input(pair.clone()))
            .command(Command::write("disconnect").describe("Remove a transition.").input(pair))
            .command(Command::write("set_entry").describe("Choose the entry state.").input(id))
            .panel(PANEL, "State graph")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        let changed = match name {
            "graph" => {
                return Ok(
                    json!({"states": self.states, "transitions": self.transitions, "entry": self.entry}),
                )
            }
            "validate" => {
                let problems = self.problems();
                return Ok(json!({"valid": problems.is_empty(), "problems": problems}));
            }
            "ui_panel" => {
                let panel = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {panel}")));
                }
                return serde_json::to_value(self.panel())
                    .map_err(|e| PluginError::invalid(e.to_string()));
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Value::Null
            }
            "add_state" => {
                let AddState { name, x, y } = parse(input)?;
                json!(self.add(&name, x, y)?)
            }
            "remove_state" => {
                let Id { id } = parse(input)?;
                self.remove(&id)?;
                Value::Null
            }
            "rename_state" => {
                let Rename { id, name } = parse(input)?;
                self.rename(&id, &name)?;
                Value::Null
            }
            "connect" => {
                let Transition { from, to } = parse(input)?;
                json!({"added": self.connect(&from, &to)?})
            }
            "disconnect" => {
                let Transition { from, to } = parse(input)?;
                let before = self.transitions.len();
                self.transitions.retain(|t| t.from != from || t.to != to);
                json!({"removed": before != self.transitions.len()})
            }
            "set_entry" => {
                let Id { id } = parse(input)?;
                self.state(&id)?;
                self.entry = Some(id);
                Value::Null
            }
            _ => return Err(PluginError::unknown_command(name)),
        };
        self.persist()?;
        Ok(changed)
    }

    fn on_start(&mut self) -> PluginResult<()> {
        if let Some((_, value)) = host::data::get()? {
            match serde_json::from_value::<Machine>(value) {
                Ok(machine) => *self = machine,
                Err(error) => log::warn(&format!("ignoring stored graph: {error}")),
            }
        }
        Ok(())
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(self)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(previous) = load_json::<Machine>(state)? {
            *self = previous;
        }
        Ok(())
    }
}

axiom_plugin!(Machine);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;

    fn machine() -> Machine {
        mock::install(|name, _| match name {
            "@data_set" => Ok(Value::Null),
            _ => Err(PluginError::new("capability_denied", name)),
        });
        Machine::default()
    }

    #[test]
    fn commands_and_graph_events_edit_the_same_model() {
        let mut m = machine();
        let idle = m.invoke("add_state", json!({"name": "Idle"})).unwrap();
        let run = m.invoke("add_state", json!({"name": "Run"})).unwrap();
        assert_eq!(m.invoke("validate", Value::Null).unwrap()["valid"], false);
        let (action, value) = GraphAction::Connect(Edge {
            from: idle.as_str().unwrap().into(),
            from_pin: "out".into(),
            to: run.as_str().unwrap().into(),
            to_pin: "in".into(),
        })
        .to_event(GRAPH);
        m.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": action, "value": value}),
        )
        .unwrap();
        assert_eq!(m.invoke("validate", Value::Null).unwrap()["valid"], true);
        let panel = m.invoke("ui_panel", json!({"panel": PANEL})).unwrap();
        assert_eq!(panel["children"][2]["type"], "graph");
        assert_eq!(panel["children"][2]["edges"].as_array().unwrap().len(), 1);
        assert_eq!(panel["children"][2]["nodes"][0]["subtitle"], "entry");
        m.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": "machine:select", "value": {"id": run}}),
        )
        .unwrap();
        m.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": "rename", "value": "Sprint"}),
        )
        .unwrap();
        assert_eq!(
            m.invoke("graph", Value::Null).unwrap()["states"][1]["name"],
            "Sprint"
        );
        m.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": "delete_selected"}),
        )
        .unwrap();
        assert_eq!(
            m.invoke("graph", Value::Null).unwrap()["transitions"],
            json!([])
        );
        assert!(m
            .invoke("connect", json!({"from": "s1", "to": "s1"}))
            .is_err());
        mock::clear();
    }
}
