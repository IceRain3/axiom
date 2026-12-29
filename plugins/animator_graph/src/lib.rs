//! The Animator window (Unity's Animator): the states of a controller as a
//! graph, with its parameters, transitions, mixes and layers below it. The
//! controller is kept by the editor; every change replaces the whole of it
//! with `set_animator_graph`, which checks it and makes a step to undo.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{graph_action, Edge, Graph, GraphAction, GraphNode};

const PANEL: &str = "graph";
const CONTEXT: &str = "project_session.animator_graph";
const GRAPH: &str = "states";
const ANY: &str = "any";
const NONE: &str = "—";
const KINDS: [(&str, &str); 4] = [
    ("number", "Число"),
    ("integer", "Целое"),
    ("flag", "Да/нет"),
    ("trigger", "Триггер"),
];
const NUMBERS: [(&str, &str); 4] = [
    ("greater", "больше"),
    ("less", "меньше"),
    ("equal", "равно"),
    ("differs", "не равно"),
];
const FLAGS: [(&str, &str); 2] = [("on", "да"), ("off", "нет")];
const MOTIONS: [(&str, &str); 3] = [
    ("clip", "Клип"),
    ("line", "Смесь по числу"),
    ("plane", "Смесь по двум числам"),
];
const WAYS: [(&str, &str); 2] = [("false", "По месту"), ("true", "По направлению")];
const LOOPS: [(Option<bool>, &str); 3] = [
    (None, "Как у клипа"),
    (Some(true), "Да"),
    (Some(false), "Нет"),
];

#[derive(Default)]
struct AnimatorGraph {
    /// Of which file the rest is.
    path: String,
    layer: usize,
    /// The name of a state, or `*` for the node of any.
    selected: Option<String>,
}

fn list<'a>(value: &'a Value, key: &str) -> impl DoubleEndedIterator<Item = &'a Value> + Clone {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn number(value: &Value, key: &str, usual: f64) -> f64 {
    value[key].as_f64().unwrap_or(usual)
}

fn on(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}

fn label(pairs: &[(&'static str, &'static str)], key: &str) -> &'static str {
    let known = pairs.iter().find(|(own, _)| *own == key);
    known.map_or("", |(_, label)| label)
}

fn labels(pairs: &[(&str, &str)]) -> Vec<String> {
    pairs.iter().map(|(_, label)| (*label).to_owned()).collect()
}

fn key_of(pairs: &[(&'static str, &'static str)], value: &Value) -> PluginResult<&'static str> {
    let known = pairs.iter().find(|(_, label)| value == *label);
    known
        .map(|(key, _)| *key)
        .ok_or_else(|| PluginError::invalid("unknown choice"))
}

fn kind_of<'a>(controller: &'a Value, parameter: &str) -> &'a str {
    let mut all = list(controller, "parameters");
    all.find(|own| text(own, "name") == parameter)
        .map_or("", |own| text(own, "kind"))
}

fn is_flag(kind: &str) -> bool {
    matches!(kind, "flag" | "trigger")
}

fn numbers(controller: &Value) -> Vec<String> {
    list(controller, "parameters")
        .filter(|own| !is_flag(text(own, "kind")))
        .map(|own| text(own, "name").to_owned())
        .collect()
}

/// A name nobody has: "State", "State 2"…
fn free(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let more = (2..).map(|at| format!("{base} {at}"));
    let mut names = std::iter::once(base.to_owned()).chain(more);
    names.find(|name| !taken(name)).unwrap_or_default()
}

fn array(value: &mut Value) -> PluginResult<&mut Vec<Value>> {
    if value.is_null() {
        *value = json!([]);
    }
    value
        .as_array_mut()
        .ok_or_else(|| PluginError::invalid("not a list"))
}

fn item<'a>(value: &'a mut Value, at: Option<&str>) -> PluginResult<&'a mut Value> {
    let at = at.and_then(|at| at.parse::<usize>().ok());
    let list = array(value)?;
    at.and_then(|at| list.get_mut(at))
        .ok_or_else(|| PluginError::invalid("no such item"))
}

fn remove(value: &mut Value, at: Option<&str>) -> PluginResult<()> {
    item(value, at)?;
    let at = at.and_then(|at| at.parse::<usize>().ok()).unwrap_or(0);
    array(value)?.remove(at);
    Ok(())
}

/// A condition a parameter can be asked for.
fn condition(controller: &Value, parameter: &str) -> Value {
    if is_flag(kind_of(controller, parameter)) {
        json!({"parameter": parameter, "is": "on"})
    } else {
        json!({"parameter": parameter, "is": "greater", "value": 0.0})
    }
}

impl AnimatorGraph {
    fn panel(&mut self, context: &Value) -> Ui {
        if !on(context, "open") {
            return closed(context);
        }
        let controller = &context["controller"];
        if self.path != text(context, "path") {
            self.path = text(context, "path").to_owned();
            (self.layer, self.selected) = (0, None);
        }
        let layers = list(controller, "layers").count();
        self.layer = self.layer.min(layers.saturating_sub(1));
        let layer = &controller["layers"][self.layer];
        let running = &context["running"]["layers"][self.layer];
        let known = |name: &str| list(layer, "states").any(|state| text(state, "name") == name);
        self.selected.take_if(|name| name != "*" && !known(name));
        let mut rows = vec![
            self.bar(context, controller),
            Ui::graph(self.graph(layer, running)),
        ];
        if list(layer, "states").next().is_none() {
            rows.push(Ui::hint(
                "Добавьте состояние, выберите ему клип и протяните связь от выхода одного состояния ко входу другого.",
            ));
        }
        rows.extend(self.state(context, controller, layer));
        rows.extend(self.transitions(controller, layer));
        rows.push(Ui::separator());
        rows.extend(parameters(context, controller));
        rows.push(Ui::separator());
        rows.extend(self.layer_rows(layer));
        Ui::column(rows)
    }

    fn bar(&self, context: &Value, controller: &Value) -> Ui {
        let names = list(controller, "layers").map(|layer| text(layer, "name").to_owned());
        let current = text(&controller["layers"][self.layer], "name");
        let file = text(context, "path").rsplit('/').next().unwrap_or("");
        let mark = if on(context, "changed") { " *" } else { "" };
        Ui::row([
            Ui::label(format!("{file}{mark}")),
            Ui::select("Слой", current, names.collect::<Vec<_>>(), "layer"),
            Ui::button("Добавить состояние", "add_state"),
            Ui::button("Сохранить", "save").disabled(!on(context, "changed")),
            Ui::button("Закрыть", "close"),
        ])
    }

    fn graph(&self, layer: &Value, running: &Value) -> Graph {
        let first = list(layer, "states")
            .next()
            .map(|state| text(state, "name"));
        let start = match text(layer, "start") {
            "" => first.unwrap_or(""),
            start => start,
        };
        let from_any = list(layer, "transitions").any(|own| own["from"].is_null());
        let mut nodes: Vec<GraphNode> = list(layer, "states")
            .map(|state| {
                let name = text(state, "name");
                let place = &state["place"];
                let at = |axis: usize| place[axis].as_f64().unwrap_or(40.0) as f32;
                let node = GraphNode::new(&format!("s:{name}"), name, at(0), at(1))
                    .inputs(&["in"])
                    .outputs(&["out"]);
                let now = running["state"] == *name;
                let what = match &state["motion"] {
                    motion if motion["line"].is_object() => "смесь по числу".to_owned(),
                    motion if motion["plane"].is_object() => "смесь по двум числам".to_owned(),
                    motion => text(motion, "clip").to_owned(),
                };
                if now {
                    let phase = number(running, "phase", 0.0) * 100.0;
                    node.subtitle(&format!("▶ {phase:.0} %"))
                        .color([200, 120, 30])
                } else if running["from"] == *name {
                    node.subtitle("уходит").color([130, 95, 50])
                } else if name == start {
                    let what = if what.is_empty() {
                        "старт".to_owned()
                    } else {
                        format!("старт · {what}")
                    };
                    node.subtitle(&what).color([60, 140, 90])
                } else {
                    node.subtitle(&what).color([70, 90, 140])
                }
            })
            .collect();
        if !nodes.is_empty() {
            let left = nodes.iter().map(|node| node.x).fold(f32::MAX, f32::min);
            let low = nodes.iter().map(|node| node.y).fold(f32::MIN, f32::max);
            let node = GraphNode::new(ANY, "Любое состояние", left, low + 110.0);
            nodes.push(node.outputs(&["out"]).color(if from_any {
                [60, 130, 140]
            } else {
                [80, 80, 80]
            }));
        }
        let edges = list(layer, "transitions").map(|own| Edge {
            from: own["from"]
                .as_str()
                .map_or(ANY.to_owned(), |from| format!("s:{from}")),
            from_pin: "out".into(),
            to: format!("s:{}", text(own, "to")),
            to_pin: "in".into(),
        });
        // Several between the same two are one line.
        let mut lines: Vec<Edge> = Vec::new();
        for edge in edges {
            if !lines.contains(&edge) {
                lines.push(edge);
            }
        }
        Graph {
            id: GRAPH.into(),
            nodes,
            edges: lines,
            selected: self.selected.as_ref().map(|name| match name.as_str() {
                "*" => ANY.to_owned(),
                name => format!("s:{name}"),
            }),
            height: 340.0,
        }
    }

    fn state(&self, context: &Value, controller: &Value, layer: &Value) -> Vec<Ui> {
        let mut states = list(layer, "states");
        let selected = self.selected.as_deref();
        let Some(state) = states.find(|state| Some(text(state, "name")) == selected) else {
            return Vec::new();
        };
        let numbers = numbers(controller);
        let with_none = || [NONE.to_owned()].into_iter().chain(numbers.clone());
        let motion = &state["motion"];
        let kind = ["line", "plane"]
            .into_iter()
            .find(|kind| motion[*kind].is_object());
        let kind = kind.unwrap_or("clip");
        let clips = |own: &str| -> Vec<String> {
            let known = list(context, "clips").filter_map(Value::as_str);
            let mut names: Vec<String> = known.map(str::to_owned).collect();
            if !own.is_empty() && !names.iter().any(|name| name == own) {
                names.push(own.to_owned());
            }
            names.insert(0, NONE.to_owned());
            names
        };
        let shown = |name: &str| {
            if name.is_empty() {
                NONE.to_owned()
            } else {
                name.to_owned()
            }
        };
        let mut rows = vec![
            Ui::text_input("Состояние", text(state, "name"), "state/name"),
            Ui::property(
                "Играет",
                [Ui::select("", label(&MOTIONS, kind), labels(&MOTIONS), "state/motion")
                    .with_hint("Смесь плавно переходит между клипами: стоит — идёт — бежит; клипы идут в ногу")],
            ),
        ];
        if kind == "clip" {
            let clip = text(motion, "clip");
            rows.push(Ui::property(
                "Клип",
                [Ui::select("", shown(clip), clips(clip), "state/clip")],
            ));
        } else {
            let by: Vec<&str> = match &motion[kind]["by"] {
                Value::Array(both) => both.iter().filter_map(Value::as_str).collect(),
                one => one.as_str().into_iter().collect(),
            };
            let choices = by.iter().enumerate().map(|(at, name)| {
                Ui::select("", *name, numbers.clone(), &format!("state/by/{at}"))
            });
            rows.push(Ui::property(
                "По числу",
                [Ui::row(choices.collect::<Vec<_>>())],
            ));
            for (at, point) in list(&motion[kind], "points").enumerate() {
                let mut line = Vec::new();
                if kind == "line" {
                    let place = number(point, "at", 0.0);
                    line.push(Ui::number("", place, 0.05, &format!("state/at/{at}/0")));
                } else {
                    for axis in 0..2 {
                        let place = point["at"][axis].as_f64().unwrap_or(0.0);
                        let action = format!("state/at/{at}/{axis}");
                        line.push(Ui::number(["X", "Y"][axis], place, 0.05, &action));
                    }
                }
                let clip = text(point, "clip");
                line.push(Ui::select(
                    "",
                    shown(clip),
                    clips(clip),
                    &format!("state/point/{at}"),
                ));
                line.push(Ui::button("×", &format!("state/drop/{at}")));
                rows.push(Ui::row(line));
            }
            rows.push(Ui::button("Добавить клип в смесь", "state/add"));
            if kind == "plane" {
                let way = (motion["plane"]["directional"] == true).to_string();
                rows.push(Ui::property(
                    "Смешивать",
                    [Ui::select("", label(&WAYS, &way), labels(&WAYS), "state/directional")
                        .with_hint("По направлению — для шагов во все стороны: вперёд и вбок вместе — это полный шаг наискосок, а не наполовину стоянка")],
                ));
            }
        }
        let looping = LOOPS
            .iter()
            .find(|(own, _)| *own == state["looping"].as_bool());
        let start = text(layer, "start") == text(state, "name");
        rows.extend([
            Ui::property(
                "Скорость",
                [Ui::row([
                    Ui::number("", number(state, "speed", 1.0), 0.05, "state/speed"),
                    Ui::select(
                        "×",
                        shown(text(state, "speed_by")),
                        with_none().collect::<Vec<_>>(),
                        "state/speed_by",
                    )
                    .with_hint("Число, на которое умножается скорость"),
                ])],
            ),
            Ui::property(
                "Повтор",
                [Ui::select(
                    "",
                    looping.map_or(LOOPS[0].1, |(_, label)| label),
                    LOOPS.map(|(_, label)| label.to_owned()),
                    "state/looping",
                )],
            ),
            Ui::row([
                Ui::button("Начинать с него", "state/start").selected(start),
                Ui::button("Удалить состояние", "state/remove"),
            ]),
        ]);
        rows
    }

    fn transitions(&self, controller: &Value, layer: &Value) -> Vec<Ui> {
        let Some(selected) = &self.selected else {
            return Vec::new();
        };
        let any = selected == "*";
        let own = |own: &Value| match own["from"].as_str() {
            Some(from) => from == selected,
            None => any,
        };
        let states: Vec<String> = list(layer, "states")
            .map(|state| text(state, "name").to_owned())
            .collect();
        let names: Vec<String> = list(controller, "parameters")
            .map(|own| text(own, "name").to_owned())
            .collect();
        let mut rows = Vec::new();
        let all = list(layer, "transitions").enumerate();
        for (at, transition) in all.filter(|(_, transition)| own(transition)) {
            let action = |field: &str| format!("way/{at}/{field}");
            let after = transition["after"].as_f64();
            rows.push(Ui::separator());
            rows.push(Ui::row([
                Ui::select(
                    "Переход в",
                    text(transition, "to"),
                    states.clone(),
                    &action("to"),
                ),
                Ui::number(
                    "за, с",
                    number(transition, "seconds", 0.0),
                    0.01,
                    &action("seconds"),
                ),
                Ui::button("×", &action("remove")).with_hint("Убрать переход"),
            ]));
            let mut line = vec![Ui::checkbox("Дождаться", after.is_some(), &action("wait"))
                .with_hint("Доля клипа, которая должна сыграть: 1 — конец")];
            line.extend(after.map(|after| Ui::number("", after, 0.05, &action("after"))));
            line.push(
                Ui::checkbox(
                    "Можно прервать",
                    on(transition, "interrupt"),
                    &action("interrupt"),
                )
                .with_hint("Другой переход может начаться раньше, чем закончится этот"),
            );
            rows.push(Ui::row(line));
            for (which, when) in list(transition, "when").enumerate() {
                let action = |field: &str| format!("way/{at}/when/{which}/{field}");
                let parameter = text(when, "parameter");
                let flag = is_flag(kind_of(controller, parameter));
                let tests: &[(&str, &str)] = if flag { &FLAGS } else { &NUMBERS };
                let mut line = vec![
                    Ui::select("если", parameter, names.clone(), &action("parameter")),
                    Ui::select(
                        "",
                        label(tests, text(when, "is")),
                        labels(tests),
                        &action("is"),
                    ),
                ];
                if !flag {
                    line.push(Ui::number(
                        "",
                        number(when, "value", 0.0),
                        0.05,
                        &action("value"),
                    ));
                }
                line.push(Ui::button("×", &action("remove")));
                rows.push(Ui::row(line));
            }
            rows.push(Ui::button("Добавить условие", &action("add")).disabled(names.is_empty()));
        }
        if any && rows.is_empty() {
            rows.push(Ui::hint(
                "Переход отсюда случается из любого состояния: протяните связь от этого узла.",
            ));
        }
        rows
    }

    fn layer_rows(&self, layer: &Value) -> Vec<Ui> {
        let mut rows = vec![Ui::row([
            Ui::heading("Слой"),
            Ui::button("Добавить слой", "layer_add")
                .with_hint("Свой граф на части костей поверх того, что ниже"),
        ])];
        if self.layer == 0 {
            rows.push(Ui::hint("Первый слой двигает всё тело."));
            return rows;
        }
        let bones: Vec<&str> = list(layer, "bones").filter_map(Value::as_str).collect();
        rows.extend([
            Ui::text_input("Имя", text(layer, "name"), "layer_name"),
            Ui::text_input("Кости", bones.join(", "), "layer_bones").with_hint(
                "Имена костей через запятую: слой двигает их и всё под ними. Пусто — всё тело",
            ),
            Ui::property(
                "Вес",
                [Ui::slider(
                    "",
                    number(layer, "weight", 1.0),
                    0.0,
                    1.0,
                    "layer_weight",
                )],
            ),
            Ui::checkbox(
                "Прибавлять к тому, что ниже",
                on(layer, "additive"),
                "layer_additive",
            ),
            Ui::button("Удалить слой", "layer_remove"),
        ]);
        rows
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let call = |command: &str, input: Value| {
            host::call(&format!("project_session.{command}"), input).map(|_| ())
        };
        if let Some(id) = event.action.strip_prefix("new/") {
            let id: u64 = id.parse().map_err(|_| PluginError::invalid("bad object"))?;
            return call("new_animator_graph", json!({ "id": id }));
        }
        if let Some(id) = event.action.strip_prefix("open/") {
            let id: u64 = id.parse().map_err(|_| PluginError::invalid("bad object"))?;
            return call("open_animator_graph", json!({ "id": id }));
        }
        let context = host::call(CONTEXT, json!({}))?;
        if !on(&context, "open") {
            return Err(PluginError::invalid("no controller is open"));
        }
        match event.action.as_str() {
            "close" => return call("open_animator_graph", json!({})),
            "save" => return call("save_animator_graph", json!({})),
            _ => {}
        }
        let mut controller = context["controller"].clone();
        if let Some(rest) = event.action.strip_prefix("try/") {
            let at = rest.parse::<usize>().ok();
            let parameter = at.and_then(|at| controller["parameters"].get(at));
            let parameter = parameter.ok_or_else(|| PluginError::invalid("no such item"))?;
            let value = match &event.value {
                Value::Bool(on) => f64::from(u8::from(*on)),
                Value::Null => 1.0,
                value => value.as_f64().unwrap_or(0.0),
            };
            let name = text(parameter, "name");
            return call(
                "try_animator_parameter",
                json!({"name": name, "value": value}),
            );
        }
        let before = controller.clone();
        self.change(&mut controller, &event)?;
        if controller == before {
            return Ok(());
        }
        call("set_animator_graph", json!({ "controller": controller }))
    }

    fn change(&mut self, controller: &mut Value, event: &UiEvent) -> PluginResult<()> {
        if let Some((graph, action)) = graph_action(&event.action, &event.value) {
            if graph != GRAPH {
                return Err(PluginError::invalid(format!("no graph {graph}")));
            }
            return self.graph_change(controller, action);
        }
        let mut parts = event.action.split('/');
        let first = parts.next().unwrap_or_default();
        let rest: Vec<&str> = parts.collect();
        match first {
            "layer" => {
                let mut names = list(controller, "layers").map(|layer| text(layer, "name"));
                let at = names.position(|name| event.value == name);
                self.layer = at.ok_or_else(|| PluginError::invalid("unknown layer"))?;
                self.selected = None;
                Ok(())
            }
            "layer_add" => {
                let taken = |name: &str| {
                    list(controller, "layers").any(|layer| text(layer, "name") == name)
                };
                let name = free("Layer", &taken);
                let layers = array(&mut controller["layers"])?;
                layers.push(json!({"name": name, "bones": [], "weight": 1.0,
                    // One that does nothing until a transition leaves it.
                    "states": [{"name": "Empty", "place": [40.0, 40.0]}], "transitions": []}));
                (self.layer, self.selected) = (layers.len() - 1, None);
                Ok(())
            }
            "layer_remove" if self.layer > 0 => {
                array(&mut controller["layers"])?.remove(self.layer);
                (self.layer, self.selected) = (0, None);
                Ok(())
            }
            "param_add" => {
                let taken = |name: &str| !kind_of(controller, name).is_empty();
                let name = free("speed", &taken);
                array(&mut controller["parameters"])?
                    .push(json!({"name": name, "kind": "number", "value": 0.0}));
                Ok(())
            }
            "param" => parameter_change(controller, &rest, &event.value),
            "layer_name" | "layer_bones" | "layer_weight" | "layer_additive" => {
                let layer = &mut controller["layers"][self.layer];
                let typed = event.value.as_str().unwrap_or_default();
                match first {
                    "layer_name" => layer["name"] = json!(typed.trim()),
                    "layer_bones" => {
                        let names = typed.split(',').map(str::trim);
                        let names: Vec<&str> = names.filter(|name| !name.is_empty()).collect();
                        layer["bones"] = json!(names);
                    }
                    "layer_weight" => layer["weight"] = event.value.clone(),
                    _ => layer["additive"] = event.value.clone(),
                }
                Ok(())
            }
            "add_state" => {
                let layer = &mut controller["layers"][self.layer];
                let taken =
                    |name: &str| list(layer, "states").any(|state| text(state, "name") == name);
                let name = free("State", &taken);
                let lowest = list(layer, "states")
                    .filter_map(|state| state["place"][1].as_f64())
                    .fold(-70.0, f64::max);
                array(&mut layer["states"])?.push(json!({"name": name, "motion": {"clip": ""},
                    "place": [40.0, lowest + 110.0]}));
                self.selected = Some(name);
                Ok(())
            }
            "state" => self.state_change(controller, &rest, &event.value),
            "way" => self.way_change(controller, &rest, &event.value),
            other => Err(PluginError::invalid(format!("unknown action {other}"))),
        }
    }

    fn graph_change(&mut self, controller: &mut Value, action: GraphAction) -> PluginResult<()> {
        let named = |id: &str| id.strip_prefix("s:").map(str::to_owned);
        let parameters: Vec<String> = list(controller, "parameters")
            .filter(|own| is_flag(text(own, "kind")))
            .map(|own| text(own, "name").to_owned())
            .collect();
        let layer = &mut controller["layers"][self.layer];
        match action {
            GraphAction::Connect(edge) => {
                let from = named(&edge.from);
                let to = named(&edge.to)
                    .ok_or_else(|| PluginError::invalid("a transition leads to a state"))?;
                if from.as_ref() == Some(&to) {
                    return Err(PluginError::invalid("a transition leads to another state"));
                }
                self.selected = Some(from.clone().unwrap_or_else(|| "*".into()));
                let mut new = json!({"from": from, "to": to, "seconds": 0.2, "when": []});
                // It has to have a reason: from any state a flag, else the end.
                match parameters.first().filter(|_| from.is_none()) {
                    Some(flag) => new["when"] = json!([{"parameter": flag, "is": "on"}]),
                    None => new["after"] = json!(1.0),
                }
                array(&mut layer["transitions"])?.push(new);
            }
            GraphAction::Disconnect(edge) => {
                let (from, to) = (named(&edge.from), named(&edge.to).unwrap_or_default());
                array(&mut layer["transitions"])?
                    .retain(|own| own["from"].as_str() != from.as_deref() || own["to"] != *to);
            }
            GraphAction::Move { id, x, y } => {
                let name = named(&id);
                for state in array(&mut layer["states"])? {
                    if state["name"].as_str() == name.as_deref() {
                        state["place"] = json!([x, y]);
                    }
                }
            }
            GraphAction::Select(id) => {
                self.selected = id.map(|id| named(&id).unwrap_or_else(|| "*".into()));
            }
            GraphAction::Delete(id) => {
                if let Some(name) = named(&id) {
                    remove_state(layer, &name)?;
                    self.selected = None;
                }
            }
        }
        Ok(())
    }

    fn state_change(
        &mut self,
        controller: &mut Value,
        rest: &[&str],
        value: &Value,
    ) -> PluginResult<()> {
        let selected = self.selected.clone().unwrap_or_default();
        let numbers = numbers(controller);
        let layer = &mut controller["layers"][self.layer];
        let field = rest.first().copied().unwrap_or_default();
        let clip = match value.as_str() {
            None | Some(NONE) => "",
            Some(name) => name,
        };
        match field {
            "name" => {
                let name = value.as_str().unwrap_or_default().trim().to_owned();
                if name.is_empty() {
                    return Err(PluginError::invalid("a state needs a name"));
                }
                rename_state(layer, &selected, &name)?;
                self.selected = Some(name);
                return Ok(());
            }
            "remove" => {
                self.selected = None;
                return remove_state(layer, &selected);
            }
            "start" => {
                layer["start"] = json!(selected);
                return Ok(());
            }
            _ => {}
        }
        let mut states = array(&mut layer["states"])?.iter_mut();
        let state = states.find(|state| state["name"] == *selected);
        let state = state.ok_or_else(|| PluginError::invalid("no state is chosen"))?;
        let kind = if state["motion"]["plane"].is_object() {
            "plane"
        } else {
            "line"
        };
        match field {
            "motion" => {
                let to = key_of(&MOTIONS, value)?;
                let motion = &state["motion"];
                // The clips it has stay.
                let mut had: Vec<String> = list(&motion["line"], "points")
                    .chain(list(&motion["plane"], "points"))
                    .map(|point| text(point, "clip").to_owned())
                    .collect();
                had.extend(motion["clip"].as_str().map(str::to_owned));
                let none = || PluginError::invalid("first add a parameter that is a number");
                let first = numbers.first().cloned();
                state["motion"] = match to {
                    "clip" => json!({"clip": had.first().cloned().unwrap_or_default()}),
                    "line" => {
                        let points = had.iter().enumerate();
                        let points =
                            points.map(|(at, clip)| json!({"at": at as f64, "clip": clip}));
                        json!({"line": {"by": first.ok_or_else(none)?,
                            "points": points.collect::<Vec<_>>()}})
                    }
                    _ => {
                        let first = first.ok_or_else(none)?;
                        let second = numbers.get(1).unwrap_or(&first).clone();
                        let points = had.iter().enumerate();
                        let points =
                            points.map(|(at, clip)| json!({"at": [0.0, at as f64], "clip": clip}));
                        // The first clip stands in the middle: steps go from there.
                        json!({"plane": {"by": [first, second], "directional": true,
                            "points": points.collect::<Vec<_>>()}})
                    }
                };
            }
            "clip" => state["motion"] = json!({ "clip": clip }),
            "by" if kind == "line" => state["motion"]["line"]["by"] = value.clone(),
            "by" => {
                *item(&mut state["motion"]["plane"]["by"], rest.get(1).copied())? = value.clone()
            }
            "at" => {
                let point = item(&mut state["motion"][kind]["points"], rest.get(1).copied())?;
                if kind == "line" {
                    point["at"] = value.clone();
                } else {
                    *item(&mut point["at"], rest.get(2).copied())? = value.clone();
                }
            }
            "directional" => {
                state["motion"]["plane"]["directional"] = json!(key_of(&WAYS, value)? == "true");
            }
            "point" => {
                let point = item(&mut state["motion"][kind]["points"], rest.get(1).copied())?;
                point["clip"] = json!(clip);
            }
            "drop" => remove(&mut state["motion"][kind]["points"], rest.get(1).copied())?,
            "add" => {
                let points = array(&mut state["motion"][kind]["points"])?;
                let axis = |point: &Value| match kind {
                    "line" => point["at"].as_f64(),
                    _ => point["at"][0].as_f64(),
                };
                let far = points.iter().filter_map(axis).fold(-1.0, f64::max) + 1.0;
                points.push(match kind {
                    "line" => json!({"at": far, "clip": ""}),
                    _ => json!({"at": [far, 0.0], "clip": ""}),
                });
            }
            "speed" => state["speed"] = value.clone(),
            "speed_by" => {
                state["speed_by"] = json!((!clip.is_empty()).then_some(clip));
            }
            "looping" => {
                let known = LOOPS.iter().find(|(_, label)| value == *label);
                let known = known.ok_or_else(|| PluginError::invalid("unknown choice"))?;
                state["looping"] = json!(known.0);
            }
            other => return Err(PluginError::invalid(format!("unknown action {other}"))),
        }
        Ok(())
    }

    fn way_change(
        &mut self,
        controller: &mut Value,
        rest: &[&str],
        value: &Value,
    ) -> PluginResult<()> {
        let names: Vec<String> = list(controller, "parameters")
            .map(|own| text(own, "name").to_owned())
            .collect();
        let known = controller.clone();
        let ways = &mut controller["layers"][self.layer]["transitions"];
        let (at, field) = (rest.first().copied(), rest.get(1).copied().unwrap_or(""));
        if field == "remove" {
            return remove(ways, at);
        }
        let way = item(ways, at)?;
        match field {
            "to" => way["to"] = value.clone(),
            "seconds" => way["seconds"] = json!(value.as_f64().unwrap_or(0.0).clamp(0.0, 10.0)),
            "after" => way["after"] = json!(value.as_f64().unwrap_or(1.0).max(0.0)),
            "wait" => {
                let wait = value.as_bool().unwrap_or(false);
                if !wait && list(way, "when").next().is_none() {
                    return Err(PluginError::invalid(
                        "a transition needs a condition, or to wait for the end",
                    ));
                }
                way["after"] = json!(wait.then_some(1.0));
            }
            "interrupt" => way["interrupt"] = value.clone(),
            "add" => {
                let name = names
                    .first()
                    .ok_or_else(|| PluginError::invalid("no parameters"))?;
                array(&mut way["when"])?.push(condition(&known, name));
            }
            "when" => {
                let (which, field) = (rest.get(2).copied(), rest.get(3).copied().unwrap_or(""));
                if field == "remove" {
                    remove(&mut way["when"], which)?;
                    keep_reason(way);
                    return Ok(());
                }
                let when = item(&mut way["when"], which)?;
                match field {
                    "parameter" => {
                        *when = condition(&known, value.as_str().unwrap_or_default());
                    }
                    "is" => {
                        let flag = is_flag(kind_of(&known, text(when, "parameter")));
                        let tests: &[(&'static str, &'static str)] =
                            if flag { &FLAGS } else { &NUMBERS };
                        when["is"] = json!(key_of(tests, value)?);
                    }
                    "value" => when["value"] = value.clone(),
                    other => {
                        return Err(PluginError::invalid(format!("unknown action {other}")));
                    }
                }
            }
            other => return Err(PluginError::invalid(format!("unknown action {other}"))),
        }
        Ok(())
    }
}

/// A transition that has no condition any more waits for the end.
fn keep_reason(way: &mut Value) {
    if list(way, "when").next().is_none() && way["after"].is_null() {
        way["after"] = json!(1.0);
    }
}

fn remove_state(layer: &mut Value, name: &str) -> PluginResult<()> {
    array(&mut layer["states"])?.retain(|state| state["name"] != *name);
    array(&mut layer["transitions"])?.retain(|own| own["from"] != *name && own["to"] != *name);
    if layer["start"] == *name {
        layer["start"] = json!("");
    }
    Ok(())
}

fn rename_state(layer: &mut Value, from: &str, to: &str) -> PluginResult<()> {
    let rename = |value: &mut Value| {
        if *value == *from {
            *value = json!(to);
        }
    };
    array(&mut layer["states"])?
        .iter_mut()
        .for_each(|state| rename(&mut state["name"]));
    for way in array(&mut layer["transitions"])? {
        rename(&mut way["from"]);
        rename(&mut way["to"]);
    }
    if !layer["start"].is_null() {
        rename(&mut layer["start"]);
    }
    Ok(())
}

/// Do something with every place a parameter is named at, and with every
/// transition.
fn uses(
    controller: &mut Value,
    mut place: impl FnMut(&mut Value),
    mut way: impl FnMut(&mut Value) -> PluginResult<()>,
) -> PluginResult<()> {
    for layer in array(&mut controller["layers"])? {
        for state in array(&mut layer["states"])? {
            if state["speed_by"].is_string() {
                place(&mut state["speed_by"]);
            }
            if state["motion"]["line"].is_object() {
                place(&mut state["motion"]["line"]["by"]);
            }
            if state["motion"]["plane"].is_object() {
                for by in array(&mut state["motion"]["plane"]["by"])? {
                    place(by);
                }
            }
        }
        for own in array(&mut layer["transitions"])? {
            way(own)?;
        }
    }
    Ok(())
}

fn parameter_change(controller: &mut Value, rest: &[&str], value: &Value) -> PluginResult<()> {
    let (at, field) = (rest.first().copied(), rest.get(1).copied().unwrap_or(""));
    let own = item(&mut controller["parameters"], at)?;
    let old = text(own, "name").to_owned();
    match field {
        "value" => {
            own["value"] = match value {
                Value::Bool(on) => json!(f64::from(u8::from(*on))),
                value => json!(value.as_f64().unwrap_or(0.0)),
            };
            Ok(())
        }
        "name" => {
            let name = value.as_str().unwrap_or_default().trim().to_owned();
            if name.is_empty() {
                return Err(PluginError::invalid("a parameter needs a name"));
            }
            own["name"] = json!(name);
            let rename = |value: &mut Value| {
                if *value == *old {
                    *value = json!(name);
                }
            };
            uses(controller, rename, |way| {
                for when in array(&mut way["when"])? {
                    rename(&mut when["parameter"]);
                }
                Ok(())
            })
        }
        "kind" => {
            let kind = key_of(&KINDS, value)?;
            own["kind"] = json!(kind);
            if is_flag(kind) {
                own["value"] = json!(0.0);
            }
            let known = controller.clone();
            uses(
                controller,
                |_| (),
                |way| {
                    for when in array(&mut way["when"])? {
                        let test = text(when, "is");
                        if when["parameter"] == *old
                            && is_flag(kind) != matches!(test, "on" | "off")
                        {
                            *when = condition(&known, &old);
                        }
                    }
                    Ok(())
                },
            )
        }
        "remove" => {
            let mut used = false;
            uses(controller, |value| used |= *value == *old, |_| Ok(()))?;
            if used {
                return Err(PluginError::invalid(format!(
                    "a state is mixed or sped by {old}: change that first"
                )));
            }
            remove(&mut controller["parameters"], at)?;
            uses(
                controller,
                |_| (),
                |way| {
                    array(&mut way["when"])?.retain(|when| when["parameter"] != *old);
                    keep_reason(way);
                    Ok(())
                },
            )
        }
        other => Err(PluginError::invalid(format!("unknown action {other}"))),
    }
}

/// The parameters; while a game runs, as they are in it.
fn parameters(context: &Value, controller: &Value) -> Vec<Ui> {
    let running = &context["running"]["values"];
    let live = running.is_array();
    let mut rows = vec![Ui::row([
        Ui::heading("Параметры"),
        Ui::button("Добавить", "param_add")
            .with_hint("Скрипт задаёт их: ctx.set_animation(\"speed\", 2.0)"),
    ])];
    for (at, own) in list(controller, "parameters").enumerate() {
        let action = |field: &str| format!("param/{at}/{field}");
        let kind = text(own, "kind");
        let value = running[at].as_f64().unwrap_or(number(own, "value", 0.0));
        let target = if live {
            format!("try/{at}")
        } else {
            action("value")
        };
        let value = match kind {
            "trigger" if live => Ui::button("Сработать", &target).selected(value != 0.0),
            "flag" => Ui::checkbox("", value != 0.0, &target),
            "trigger" => Ui::label(""),
            _ => Ui::number("", value, 0.05, &target),
        };
        rows.push(Ui::row([
            Ui::text_input("", text(own, "name"), &action("name")),
            Ui::select("", label(&KINDS, kind), labels(&KINDS), &action("kind")),
            value,
            Ui::button("×", &action("remove")).with_hint("Убрать параметр"),
        ]));
    }
    if live {
        rows.push(Ui::hint(
            "Идёт игра: значения параметров меняются в ней, а не в файле.",
        ));
    }
    rows
}

fn closed(context: &Value) -> Ui {
    let mut rows = Vec::new();
    if let Some(error) = context["error"].as_str() {
        rows.push(Ui::hint(format!("⚠ {error}")));
    }
    let near = &context["near"];
    if near.is_object() {
        rows.push(Ui::heading(text(near, "name")));
        rows.push(match near["controller"].as_str() {
            Some(path) => Ui::row([
                Ui::button("Открыть", &format!("open/{}", near["id"])),
                Ui::label(path),
            ]),
            None => Ui::button("Новый контроллер", &format!("new/{}", near["id"]))
                .with_hint("Файл с состоянием на каждый клип аниматора"),
        });
    } else {
        rows.push(Ui::hint("Выберите объект с аниматором."));
    }
    rows.push(Ui::hint(
        "Контроллер сам решает, какой клип играть: состояния и переходы между ними. Скрипт только задаёт параметры, например скорость.",
    ));
    Ui::column(rows)
}

impl Plugin for AnimatorGraph {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Аниматор", CONTEXT)
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(self.panel(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(AnimatorGraph);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "open": true, "in_game": false, "near": null, "path": "Animations/Hero.acontroller",
            "id": 4, "name": "Герой", "clips": ["Idle", "Run", "Hit"], "changed": true,
            "running": null,
            "controller": {"version": 1,
                "parameters": [{"name": "speed", "kind": "number", "value": 0.0},
                    {"name": "hit", "kind": "trigger", "value": 0.0}],
                "layers": [{"name": "Base", "bones": [], "weight": 1.0, "start": "Stand",
                    "states": [
                        {"name": "Stand", "motion": {"clip": "Idle"}, "place": [40.0, 40.0]},
                        {"name": "Hit", "motion": {"clip": "Hit"}, "place": [220.0, 40.0]}],
                    "transitions": [
                        {"from": null, "to": "Hit", "seconds": 0.1,
                            "when": [{"parameter": "hit", "is": "on", "value": 0.0}]},
                        {"from": "Hit", "to": "Stand", "seconds": 0.2, "after": 1.0, "when": []}]}]}
        })
    }

    /// The window on a controller that takes what it is given.
    struct Bench {
        window: AnimatorGraph,
        context: Rc<RefCell<Value>>,
        sent: Rc<RefCell<Vec<(String, Value)>>>,
    }

    impl Bench {
        fn new() -> Self {
            let (context, sent) = (Rc::new(RefCell::new(context())), Rc::default());
            let bench = Self {
                window: AnimatorGraph::default(),
                context: context.clone(),
                sent: Rc::clone(&sent),
            };
            mock::install(move |name, input| {
                if name == CONTEXT {
                    return Ok(context.borrow().clone());
                }
                let name = name.trim_start_matches("project_session.").to_owned();
                if name == "set_animator_graph" {
                    context.borrow_mut()["controller"] = input["controller"].clone();
                }
                sent.borrow_mut().push((name, input));
                Ok(Value::Null)
            });
            bench
        }

        fn show(&mut self) -> String {
            let input = json!({"panel": PANEL, "context": *self.context.borrow()});
            self.window.invoke("ui_panel", input).unwrap().to_string()
        }

        fn send(&mut self, action: &str, value: Value) -> PluginResult {
            let input = json!({"panel": PANEL, "action": action, "value": value});
            let result = self.window.invoke("ui_event", input);
            self.show();
            result
        }

        fn at(&self, pointer: &str) -> Value {
            let context = self.context.borrow();
            let value = context["controller"].pointer(pointer);
            value.cloned().unwrap_or(Value::Null)
        }
    }

    #[test]
    fn shows_states_the_running_one_and_what_to_open() {
        let mut bench = Bench::new();
        let ui = bench.show();
        for part in [
            "Hero.acontroller *",
            "s:Stand",
            "старт · Idle",
            "Любое состояние",
            "speed",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        bench.context.borrow_mut()["running"] = json!({"values": [2.5, 0.0],
            "layers": [{"state": "Hit", "from": "Stand", "share": 0.5, "phase": 0.25}]});
        let ui = bench.show();
        assert!(ui.contains("▶ 25 %") && ui.contains("уходит") && ui.contains("try/0"));
        bench.send("try/1", Value::Null).unwrap();
        let sent = bench.sent.borrow_mut().pop().unwrap();
        assert_eq!(
            sent,
            (
                "try_animator_parameter".into(),
                json!({"name": "hit", "value": 1.0})
            )
        );
        *bench.context.borrow_mut() = json!({"open": false,
            "near": {"id": 4, "name": "Герой", "controller": null}});
        assert!(bench.show().contains("new/4"));
        bench.context.borrow_mut()["near"]["controller"] = json!("Hero.acontroller");
        assert!(bench.show().contains("open/4"));
        mock::clear();
    }

    #[test]
    fn states_and_transitions_are_made_changed_and_removed() {
        let mut bench = Bench::new();
        bench.show();
        bench.send("add_state", Value::Null).unwrap();
        assert_eq!(bench.at("/layers/0/states/2/name"), "State");
        bench.send("state/name", json!("Move")).unwrap();
        bench.send("state/motion", json!("Смесь по числу")).unwrap();
        bench.send("state/point/0", json!("Idle")).unwrap();
        bench.send("state/add", Value::Null).unwrap();
        bench.send("state/point/1", json!("Run")).unwrap();
        bench.send("state/at/1/0", json!(3.0)).unwrap();
        assert_eq!(
            bench.at("/layers/0/states/2/motion"),
            json!({"line": {"by": "speed", "points": [
                {"at": 0.0, "clip": "Idle"}, {"at": 3.0, "clip": "Run"}]}})
        );
        // From the state to Hit, and with a condition instead of the end.
        let edge = json!({"from": "s:Move", "from_pin": "out", "to": "s:Hit", "to_pin": "in"});
        bench.send("states:connect", edge.clone()).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/2/after"), 1.0);
        assert!(bench.send("way/2/wait", json!(false)).is_err());
        bench.send("way/2/add", Value::Null).unwrap();
        bench.send("way/2/wait", json!(false)).unwrap();
        bench.send("way/2/when/0/is", json!("меньше")).unwrap();
        bench.send("way/2/when/0/value", json!(0.5)).unwrap();
        let when = json!([{"parameter": "speed", "is": "less", "value": 0.5}]);
        assert_eq!(bench.at("/layers/0/transitions/2/when"), when);
        assert!(bench.at("/layers/0/transitions/2/after").is_null());
        bench.send("way/2/when/0/parameter", json!("hit")).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/2/when/0/is"), "on");
        // Another name goes everywhere.
        bench.send("states:select", json!({"id": "s:Hit"})).unwrap();
        bench.send("state/name", json!("Blow")).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/0/to"), "Blow");
        assert_eq!(bench.at("/layers/0/transitions/1/from"), "Blow");
        bench
            .send("states:move", json!({"id": "s:Blow", "x": 5.0, "y": 6.0}))
            .unwrap();
        assert_eq!(bench.at("/layers/0/states/1/place"), json!([5.0, 6.0]));
        bench
            .send("states:delete", json!({"id": "s:Blow"}))
            .unwrap();
        assert_eq!(bench.at("/layers/0/transitions"), json!([]));
        // From any state there is a flag to wait for.
        let any = json!({"from": "any", "from_pin": "out", "to": "s:Move", "to_pin": "in"});
        bench.send("states:connect", any.clone()).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/0/when/0/parameter"), "hit");
        bench.send("states:disconnect", any).unwrap();
        assert_eq!(bench.at("/layers/0/transitions"), json!([]));
        for (action, value) in [
            ("way/9/seconds", json!(1.0)),
            (
                "states:connect",
                json!({"from": "s:Move", "from_pin": "out", "to": "s:Move", "to_pin": "in"}),
            ),
            ("state/motion", json!("Танец")),
            ("dance", Value::Null),
        ] {
            assert!(bench.send(action, value).is_err(), "{action}");
        }
        mock::clear();
    }

    #[test]
    fn parameters_and_layers_are_changed() {
        let mut bench = Bench::new();
        bench.show();
        bench.send("param_add", Value::Null).unwrap();
        assert_eq!(bench.at("/parameters/2/name"), "speed 2");
        bench.send("param/2/kind", json!("Да/нет")).unwrap();
        bench.send("param/2/value", json!(true)).unwrap();
        assert_eq!(
            bench.at("/parameters/2"),
            json!({"name": "speed 2", "kind": "flag", "value": 1.0})
        );
        bench.send("param/1/name", json!("blow")).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/0/when/0/parameter"), "blow");
        bench.send("param/1/remove", Value::Null).unwrap();
        assert_eq!(bench.at("/layers/0/transitions/0/when"), json!([]));
        assert_eq!(bench.at("/layers/0/transitions/0/after"), 1.0);
        bench
            .send("states:select", json!({"id": "s:Stand"}))
            .unwrap();
        bench.send("state/speed_by", json!("speed")).unwrap();
        assert!(bench.send("param/0/remove", Value::Null).is_err());
        bench.send("layer_add", Value::Null).unwrap();
        bench.send("layer_bones", json!("Spine, , Neck")).unwrap();
        bench.send("layer_weight", json!(0.5)).unwrap();
        assert_eq!(bench.at("/layers/1/bones"), json!(["Spine", "Neck"]));
        assert_eq!(bench.at("/layers/1/weight"), 0.5);
        assert!(bench.show().contains("Empty"));
        bench.send("layer_remove", Value::Null).unwrap();
        assert!(bench.at("/layers/1").is_null());
        assert!(bench.send("layer_remove", Value::Null).is_err());
        bench.send("layer", json!("Base")).unwrap();
        mock::clear();
    }
}
