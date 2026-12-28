//! The Animation window (Unity's Animation): the time line of a clip of an
//! Animator. The Scene view shows the clip at the time of the line; with
//! recording on, bones and objects moved there get keys, or, with the whole
//! clip chosen, are moved in all of it. Everything is done by commands of
//! `project_session`; the picked keys live here.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{timeline_action, Timeline, TimelineAction, TimelineRow};

const PANEL: &str = "animation";
const CONTEXT: &str = "project_session.animation_window";
const LINE: &str = "keys";
/// The row of the events of the clip, among those of objects.
const EVENTS: u64 = 0;
const RATES: [&str; 4] = ["24", "30", "60", "120"];

/// Whether a clip repeats.
const LOOPS: [(Option<bool>, &str); 3] = [
    (None, "Как у аниматора"),
    (Some(true), "Да"),
    (Some(false), "Нет"),
];

fn looping(value: &Value) -> &'static str {
    let mut all = LOOPS.iter();
    let known = all.find(|(looping, _)| *looping == value.as_bool());
    known.map_or(LOOPS[0].1, |(_, label)| label)
}

#[derive(Default)]
struct AnimationWindow {
    /// Object (that of the Animator: everything) and time.
    picked: Vec<(u64, f32)>,
    /// The clip they are of.
    clip: String,
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn on(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}

fn number(value: &Value, key: &str) -> f32 {
    value[key].as_f64().unwrap_or_default() as f32
}

/// A bone without the name of its set: "mixamorig:Hips".
fn short(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_owned()
}

fn clip_label(clip: &Value) -> String {
    let path = text(clip, "path");
    let name = clip["name"].as_str();
    let name = name.unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path));
    let mark = if on(clip, "changed") { " *" } else { "" };
    format!("{name}{mark}")
}

/// Clips with their labels, each label once.
fn clip_labels(context: &Value) -> Vec<(String, String)> {
    let mut labels: Vec<(String, String)> = Vec::new();
    for clip in list(context, "clips") {
        let mut label = clip_label(clip);
        if labels.iter().any(|(known, _)| *known == label) {
            label = format!("{label} — {}", text(clip, "path"));
        }
        labels.push((label, text(clip, "path").to_owned()));
    }
    labels
}

fn closed(context: &Value) -> Ui {
    let mut rows = Vec::new();
    let near = &context["near"];
    if near.is_object() {
        rows.push(Ui::heading(text(near, "name")));
        for clip in list(near, "clips") {
            let action = format!("open/{}/{}", near["id"], text(clip, "path"));
            rows.push(Ui::row([
                Ui::button("Открыть", &action).disabled(clip["name"].is_null()),
                Ui::label(clip_label(clip)),
            ]));
        }
        rows.push(Ui::button("Новый клип", &format!("new/{}", near["id"])));
    } else if let Some(id) = context["selected"].as_u64() {
        rows.push(Ui::heading(text(context, "selected_name")));
        rows.push(
            Ui::button("Новый клип", &format!("new/{id}"))
                .with_hint("Объект получит аниматор и пустой клип, запись включится"),
        );
    } else {
        rows.push(Ui::hint(
            "Выберите объект с аниматором или что-нибудь под ним.",
        ));
    }
    rows.push(Ui::hint(
        "Окно показывает клип на любом кадре прямо в сцене. С включённой записью сдвиг или поворот кости мышкой ставит ключ.",
    ));
    Ui::column(rows)
}

impl AnimationWindow {
    fn panel(&mut self, context: &Value) -> Ui {
        if !on(context, "open") {
            self.picked.clear();
            return closed(context);
        }
        if self.clip != text(context, "clip") {
            self.clip = text(context, "clip").to_owned();
            self.picked.clear();
        }
        let mut rows = vec![self.transport(context), self.options(context)];
        rows.extend(notes(context));
        if on(context, "whole") {
            rows.extend(also(context));
        }
        rows.push(self.line(context));
        rows.push(self.keys(context));
        rows.extend(events(context));
        rows.extend(values(context));
        rows.extend(ends(context));
        Ui::column(rows)
    }

    fn transport(&self, context: &Value) -> Ui {
        let labels = clip_labels(context);
        let clip = labels.iter().find(|(_, path)| *path == self.clip);
        let playing = on(context, "playing");
        let recording = on(context, "recording");
        let time = f64::from(number(context, "time"));
        Ui::row([
            Ui::label(text(context, "name")),
            Ui::select(
                "",
                clip.map_or("", |(label, _)| label),
                labels.iter().map(|(label, _)| label.clone()),
                "clip",
            ),
            Ui::button("Запись", "record")
                .selected(recording)
                .with_hint("Кости и объекты, сдвинутые в сцене, меняют клип, а не сцену"),
            Ui::button("|◀", "previous").with_hint("К предыдущему ключу"),
            Ui::button(if playing { "■" } else { "▶" }, "play").selected(playing),
            Ui::button("▶|", "next").with_hint("К следующему ключу"),
            Ui::number("Время", time, 0.01, "time"),
            Ui::button("Закрыть", "close"),
        ])
    }

    fn options(&self, context: &Value) -> Ui {
        let changed = list(context, "clips").any(|clip| on(clip, "changed"));
        let rate = number(context, "rate").to_string();
        let whole = on(context, "whole");
        Ui::row([
            Ui::button("Ключ на кадре", "keyed")
                .selected(!whole)
                .with_hint("Правка ставит ключ на этом кадре"),
            Ui::button("Сдвинуть весь клип", "whole")
                .selected(whole)
                .with_hint("Правка прибавляется ко всем кадрам, движение остаётся прежним"),
            Ui::checkbox("IK", on(context, "ik"), "ik"),
            Ui::checkbox("Все кости", on(context, "all_bones"), "all_bones"),
            Ui::number(
                "Длина",
                f64::from(number(context, "duration")),
                0.01,
                "length",
            ),
            Ui::select("", rate, RATES.map(str::to_owned), "rate"),
            Ui::select(
                "Повтор",
                looping(&context["looping"]),
                LOOPS.map(|(_, label)| label.to_owned()),
                "looping",
            )
            .with_hint("Играет ли клип по кругу, если скрипт не сказал иначе"),
            Ui::button("Сохранить", "save").disabled(!changed),
            Ui::menu(
                "Ещё",
                [
                    MenuItem::new("Сохранить копию вместо этого клипа", "copy", false),
                    MenuItem::new("Сохранить копию рядом", "beside", false),
                    MenuItem::new("Новый клип", &format!("new/{}", context["id"]), false),
                    MenuItem::new("Вернуть как в файле", "revert", false),
                ],
            ),
        ])
    }

    fn line(&self, context: &Value) -> Ui {
        let times = |value: &Value| -> Vec<f32> {
            let times = list(value, "times").filter_map(Value::as_f64);
            times.map(|time| time as f32).collect()
        };
        let mut rows = vec![TimelineRow {
            id: context["id"].to_string(),
            label: "Все ключи".into(),
            times: times(context),
        }];
        if list(context, "events").next().is_some() {
            let times = list(context, "events").map(|event| number(event, "time"));
            rows.push(TimelineRow {
                id: EVENTS.to_string(),
                label: "События".into(),
                times: times.collect(),
            });
        }
        rows.extend(list(context, "rows").map(|row| TimelineRow {
            id: row["id"].to_string(),
            label: short(text(row, "name")),
            times: times(row),
        }));
        let picked = self.picked.iter();
        Ui::timeline(Timeline {
            id: LINE.into(),
            height: (rows.len() as f32 * 18.0 + 26.0).clamp(80.0, 420.0),
            rows,
            time: number(context, "time"),
            duration: number(context, "duration"),
            rate: number(context, "rate"),
            selected: picked.map(|(id, time)| (id.to_string(), *time)).collect(),
        })
    }

    fn keys(&self, context: &Value) -> Ui {
        let none = self.picked.is_empty();
        let foreign = on(context, "foreign");
        Ui::row([
            Ui::button("Добавить ключ", "add")
                .disabled(foreign)
                .with_hint(
                    "Ключ выбранным костям, а если ни одна не выбрана — всем, кого двигает клип",
                ),
            Ui::button("Копировать сюда", "copy_here")
                .disabled(none)
                .with_hint("Копии выбранных ключей встанут с этого кадра"),
            Ui::button("Удалить", "delete").disabled(none),
            Ui::label(if none {
                "Ключи не выбраны".to_owned()
            } else {
                format!("Выбрано ключей: {}", self.picked.len())
            }),
        ])
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let call = |command: &str, input: Value| {
            host::call(&format!("project_session.{command}"), input).map(|_| ())
        };
        let view = |input: Value| call("set_animation_view", input);
        let action = event.action.as_str();
        if let Some(rest) = action.strip_prefix("open/") {
            let (id, path) = rest
                .split_once('/')
                .ok_or_else(|| PluginError::invalid("open needs a clip"))?;
            let id: u64 = id.parse().map_err(|_| PluginError::invalid("bad object"))?;
            return call("open_animation", json!({"id": id, "clip": path}));
        }
        if let Some(id) = action.strip_prefix("new/") {
            let id: u64 = id.parse().map_err(|_| PluginError::invalid("bad object"))?;
            return call("new_animation", json!({ "id": id }));
        }
        let context = host::call(CONTEXT, json!({}))?;
        if !on(&context, "open") {
            return Err(PluginError::invalid("no clip is open"));
        }
        let time = number(&context, "time");
        let expect = || {
            let number = event.value.as_f64().filter(|value| value.is_finite());
            number.ok_or_else(|| PluginError::invalid("expected a number"))
        };
        if let Some((_, action)) = timeline_action(action, &event.value) {
            return match action {
                TimelineAction::Seek(time) => view(json!({"time": time, "playing": false})),
                TimelineAction::Select(keys) => {
                    let keys = keys.into_iter();
                    self.picked = keys
                        .filter_map(|(id, time)| Some((id.parse().ok()?, time)))
                        .collect();
                    Ok(())
                }
                TimelineAction::Move(by) => {
                    let first = self.picked.iter().map(|(_, time)| *time);
                    let by = by.max(-first.fold(f32::MAX, f32::min));
                    self.change("move", by, &context, &call)?;
                    self.picked.iter_mut().for_each(|(_, time)| *time += by);
                    Ok(())
                }
                TimelineAction::Delete => self.delete(&context, &call),
            };
        }
        match action {
            "close" => call("open_animation", json!({ "id": null })),
            "clip" => {
                let labels = clip_labels(&context);
                let clip = labels.iter().find(|(label, _)| event.value == *label);
                let (_, path) = clip.ok_or_else(|| PluginError::invalid("unknown clip"))?;
                call("open_animation", json!({"id": context["id"], "clip": path}))
            }
            "record" => view(json!({ "recording": !on(&context, "recording") })),
            "play" => view(json!({ "playing": !on(&context, "playing") })),
            "previous" | "next" => {
                let times = list(&context, "times").filter_map(Value::as_f64);
                let times: Vec<f32> = times.map(|time| time as f32).collect();
                let to = if action == "next" {
                    times.iter().find(|key| **key > time + 5e-4)
                } else {
                    times.iter().rev().find(|key| **key < time - 5e-4)
                };
                match to {
                    Some(to) => view(json!({"time": to, "playing": false})),
                    None => Ok(()),
                }
            }
            "time" => view(json!({"time": expect()?.max(0.0), "playing": false})),
            "keyed" => view(json!({ "whole": false })),
            "whole" => view(json!({ "whole": true })),
            "ik" | "all_bones" => {
                let value = event.value.as_bool();
                let value = value.ok_or_else(|| PluginError::invalid("expected a boolean"))?;
                let mut input = json!({});
                input[action] = json!(value);
                view(input)
            }
            "rate" => {
                let rate = event
                    .value
                    .as_str()
                    .and_then(|rate| rate.parse::<f32>().ok());
                let rate = rate.ok_or_else(|| PluginError::invalid("bad rate"))?;
                view(json!({ "rate": rate }))
            }
            "length" => call(
                "set_animation_length",
                json!({ "duration": expect()?.max(0.01) }),
            ),
            "looping" => {
                let known = LOOPS.iter().find(|(_, label)| event.value == *label);
                let (looping, _) = known.ok_or_else(|| PluginError::invalid("unknown choice"))?;
                call("set_animation_looping", json!({ "looping": looping }))
            }
            "save" => call("save_animation", json!({})),
            "copy" => call("save_animation", json!({"copy": true, "replace": true})),
            "beside" => call("save_animation", json!({"copy": true, "replace": false})),
            "revert" => call("revert_animation", json!({})),
            "add" => {
                let chosen = list(&context, "rows").filter_map(|row| row["id"].as_u64());
                let mut ids: Vec<u64> = chosen.collect();
                if on(&context, "all_bones") || ids.is_empty() {
                    ids = context["id"].as_u64().into_iter().collect();
                }
                let keys: Vec<(u64, f32)> = ids.into_iter().map(|id| (id, time)).collect();
                call("animation_keys", json!({"action": "add", "keys": keys}))
            }
            "copy_here" => {
                let first = self.picked.iter().map(|(_, time)| *time);
                let by = time - first.fold(f32::MAX, f32::min);
                self.change("copy", by, &context, &call)?;
                self.picked.iter_mut().for_each(|(_, time)| *time += by);
                Ok(())
            }
            "delete" => self.delete(&context, &call),
            "hold_all" => call("pin_bone", json!({ "apply": true })),
            "event_add" => {
                let mut all: Vec<Value> = list(&context, "events").cloned().collect();
                let time = time.min(number(&context, "duration"));
                all.push(json!({"time": time, "name": "event"}));
                call("set_animation_events", json!({ "events": all }))
            }
            field if field.starts_with("value_add/") => {
                let at = field.rsplit('/').next().and_then(|at| at.parse().ok());
                let own = at.and_then(|at: usize| list(&context, "can").nth(at));
                let own = own.ok_or_else(|| PluginError::invalid("no such value"))?;
                call(
                    "set_animation_value",
                    json!({"id": own["id"], "property": own["property"], "value": own["value"]}),
                )
            }
            field if field.starts_with("value/") => {
                let mut parts = field.split('/').skip(1);
                let at = parts.next().and_then(|at| at.parse::<usize>().ok());
                let own = at.and_then(|at| list(&context, "values").nth(at));
                let own = own.ok_or_else(|| PluginError::invalid("no such value"))?;
                let mut input = json!({"id": own["id"], "property": own["property"]});
                match parts.next().unwrap_or_default() {
                    "set" => {
                        input["value"] = event.value.clone();
                        call("set_animation_value", input)
                    }
                    "key" => call("remove_animation_value", input),
                    "remove" => {
                        input["all"] = json!(true);
                        call("remove_animation_value", input)
                    }
                    other => Err(PluginError::invalid(format!("unknown action {other}"))),
                }
            }
            field if field.starts_with("event/") => {
                let mut parts = field.split('/').skip(1);
                let at = parts.next().and_then(|at| at.parse::<usize>().ok());
                let mut all: Vec<Value> = list(&context, "events").cloned().collect();
                let at = at.filter(|at| *at < all.len());
                let at = at.ok_or_else(|| PluginError::invalid("no such event"))?;
                match parts.next().unwrap_or_default() {
                    "time" => {
                        let duration = f64::from(number(&context, "duration"));
                        all[at]["time"] = json!(expect()?.clamp(0.0, duration));
                    }
                    "name" => {
                        let name = event.value.as_str().unwrap_or_default().trim();
                        if name.is_empty() {
                            return Err(PluginError::invalid("an event needs a name"));
                        }
                        all[at]["name"] = json!(name);
                    }
                    "value" => all[at]["value"] = value_of(event.value.as_str().unwrap_or("")),
                    "remove" => drop(all.remove(at)),
                    other => return Err(PluginError::invalid(format!("unknown action {other}"))),
                }
                call("set_animation_events", json!({ "events": all }))
            }
            other => {
                if let Some(path) = other.strip_prefix("also/") {
                    let also = list(&context, "also").filter_map(Value::as_str);
                    let mut also: Vec<&str> = also.filter(|known| *known != path).collect();
                    if event.value.as_bool().unwrap_or(false) {
                        also.push(path);
                    }
                    return view(json!({ "also": also }));
                }
                let (hold, id) = match other.split_once('/') {
                    Some(("hold", id)) => (true, id),
                    Some(("release", id)) => (false, id),
                    _ => return Err(PluginError::invalid(format!("unknown action {other}"))),
                };
                let id: u64 = id.parse().map_err(|_| PluginError::invalid("bad object"))?;
                let target = if hold {
                    context["selected"].clone()
                } else {
                    Value::Null
                };
                call("pin_bone", json!({"id": id, "target": target}))
            }
        }
    }

    /// Move, copy or delete what is picked: keys and events.
    fn change(
        &self,
        action: &str,
        by: f32,
        context: &Value,
        call: &dyn Fn(&str, Value) -> PluginResult<()>,
    ) -> PluginResult<()> {
        let of_events = |(id, _): &&(u64, f32)| *id == EVENTS;
        let (marks, keys): (Vec<_>, Vec<_>) = self.picked.iter().partition(of_events);
        if !keys.is_empty() {
            let mut input = json!({"action": action, "keys": keys});
            if action != "delete" {
                input["by"] = json!(by);
            }
            call("animation_keys", input)?;
        }
        if marks.is_empty() {
            return Ok(());
        }
        let mut all = Vec::new();
        for event in list(context, "events") {
            let time = number(event, "time");
            if !marks.iter().any(|(_, mark)| (mark - time).abs() < 5e-4) {
                all.push(event.clone());
                continue;
            }
            if action == "copy" {
                all.push(event.clone());
            }
            if action != "delete" {
                let mut event = event.clone();
                event["time"] = json!((time + by).clamp(0.0, number(context, "duration")));
                all.push(event);
            }
        }
        call("set_animation_events", json!({ "events": all }))
    }

    fn delete(
        &mut self,
        context: &Value,
        call: &dyn Fn(&str, Value) -> PluginResult<()>,
    ) -> PluginResult<()> {
        self.change("delete", 0.0, context, call)?;
        self.picked.clear();
        Ok(())
    }
}

/// A value as it was typed: a number, true or false, or a text.
fn value_of(text: &str) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return Value::Null;
    }
    let number = text.replace(',', ".").parse::<f64>().ok();
    match (text, number.filter(|number| number.is_finite())) {
        ("true", _) => json!(true),
        ("false", _) => json!(false),
        (_, Some(number)) => json!(number),
        _ => json!(text),
    }
}

/// The events of the clip: when, what and with which value.
fn events(context: &Value) -> Vec<Ui> {
    if on(context, "foreign") {
        return Vec::new();
    }
    let mut rows = vec![Ui::row([Ui::button("Событие на кадре", "event_add")
        .with_hint(
            "Скрипт объекта и всех над ним получит on_animation_event, когда клип дойдёт сюда",
        )])];
    rows.extend(list(context, "events").enumerate().map(|(at, event)| {
        let action = |field: &str| format!("event/{at}/{field}");
        let value = match &event["value"] {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let time = f64::from(number(event, "time"));
        Ui::row([
            Ui::number("Время", time, 0.01, &action("time")),
            Ui::text_input("Имя", text(event, "name"), &action("name")),
            Ui::text_input("Значение", value, &action("value")),
            Ui::button("×", &action("remove")).with_hint("Убрать событие"),
        ])
    }));
    rows
}

/// A value of an object in words.
fn property(value: &Value) -> String {
    if let Some(shape) = value["shape"].as_str() {
        return format!("Форма {shape}");
    }
    match value.as_str().unwrap_or_default() {
        "active" => "Включён",
        "color" => "Цвет",
        "emission" => "Свечение",
        "light" => "Яркость лампы",
        "alpha" => "Прозрачность интерфейса",
        other => other,
    }
    .to_owned()
}

/// What the clip changes besides places: colours, lamps, shapes.
fn values(context: &Value) -> Vec<Ui> {
    if on(context, "foreign") {
        return Vec::new();
    }
    let can = list(context, "can").enumerate();
    let can: Vec<MenuItem> = can
        .map(|(at, own)| {
            let label = property(&own["property"]);
            MenuItem::new(&label, &format!("value_add/{at}"), false)
        })
        .collect();
    let mut rows = Vec::new();
    if !can.is_empty() {
        let menu = Ui::menu("Добавить значение", can);
        rows.push(Ui::row([
            menu.with_hint("Цвет, свечение, лампа, включённость или форма выбранного объекта"),
            Ui::label(short(text(context, "selected_name"))),
        ]));
    }
    rows.extend(list(context, "values").enumerate().map(|(at, own)| {
        let action = |what: &str| format!("value/{at}/{what}");
        let numbers: Vec<f64> = list(own, "value").filter_map(Value::as_f64).collect();
        let first = numbers.first().copied().unwrap_or(0.0);
        let field = match own["property"].as_str() {
            Some("active") => Ui::checkbox("", first >= 0.5, &action("set")),
            Some("color") => {
                let part = |at: usize| numbers.get(at).copied().unwrap_or(1.0) as f32;
                Ui::color("", [part(0), part(1), part(2), part(3)], &action("set"))
            }
            Some("emission") => Ui::vector(numbers, 0.05, &action("set")),
            _ => Ui::number("", first, 0.01, &action("set")),
        };
        let name = format!(
            "{} — {}",
            short(text(own, "name")),
            property(&own["property"])
        );
        let known = !own["id"].is_null();
        Ui::property(
            name,
            [Ui::row([
                field.disabled(!known),
                Ui::button("Убрать ключ", &action("key"))
                    .disabled(!known || !on(own, "keyed"))
                    .with_hint("Убрать ключ на этом кадре"),
                Ui::button("×", &action("remove"))
                    .disabled(!known)
                    .with_hint("Клип больше не меняет это"),
            ])],
        )
    }));
    rows
}

/// What to know before the clip is changed.
fn notes(context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    if on(context, "foreign") {
        rows.push(Ui::row([
            Ui::hint("Клип сделан для другого скелета, править можно его копию для этого."),
            Ui::button("Сделать копию", "copy"),
        ]));
    } else if on(context, "imported") {
        rows.push(Ui::row([
            Ui::hint(
                "⚠ Клип создан импортом модели: повторный импорт его затрёт. Лучше править копию.",
            ),
            Ui::button("Сделать копию", "copy"),
        ]));
    }
    if on(context, "in_game") {
        rows.push(Ui::hint(
            "Идёт игра: сцена показывает её, но правки ключей и клипов видны в ней сразу.",
        ));
    }
    rows
}

/// Other clips that get the same change.
fn also(context: &Value) -> Option<Ui> {
    let chosen: Vec<&str> = list(context, "also").filter_map(Value::as_str).collect();
    let own = text(context, "clip");
    let others = list(context, "clips").filter(|clip| text(clip, "path") != own);
    let boxes: Vec<Ui> = others
        .map(|clip| {
            let path = text(clip, "path");
            Ui::checkbox(
                clip_label(clip),
                chosen.contains(&path),
                &format!("also/{path}"),
            )
        })
        .collect();
    (!boxes.is_empty()).then(|| Ui::property("Заодно в клипах", [Ui::column(boxes)]))
}

/// Hands and feet held at objects.
fn ends(context: &Value) -> Vec<Ui> {
    let selected = context["selected"].as_u64();
    let mut rows = Vec::new();
    let mut any = false;
    for end in list(context, "ends") {
        let id = end["id"].as_u64().unwrap_or_default();
        let held = &end["held"];
        let row = if held.is_object() {
            any = true;
            vec![
                Ui::label(format!("держится за «{}»", short(text(held, "name")))),
                Ui::button("Отпустить", &format!("release/{id}")),
            ]
        } else if selected.is_some_and(|target| target != id) {
            let name = short(text(context, "selected_name"));
            vec![Ui::button(
                format!("Закрепить за «{name}»"),
                &format!("hold/{id}"),
            )]
        } else {
            vec![Ui::hint("выберите объект, за который держаться")]
        };
        rows.push(Ui::property(short(text(end, "name")), [Ui::row(row)]));
    }
    if any {
        rows.push(
            Ui::button("Прижать во всём клипе", "hold_all")
                .with_hint("Закреплённые кисти и ступни встанут к своим объектам на каждом кадре"),
        );
    }
    rows
}

impl Plugin for AnimationWindow {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Анимация", CONTEXT)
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

axiom_plugin!(AnimationWindow);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "open": true, "in_game": false, "selected": 9, "selected_name": "Цевьё", "near": null,
            "id": 4, "name": "Солдат",
            "clips": [
                {"path": "Hero/anim-0.aanim", "name": "Idle", "error": null, "changed": false},
                {"path": "Hero/Fire.aanim", "name": "Fire", "error": null, "changed": true}],
            "clip": "Hero/anim-0.aanim", "clip_name": "Idle", "time": 0.5, "duration": 2.0,
            "events": [{"time": 0.4, "name": "step", "value": "left"}, {"time": 1.0, "name": "hit"}],
            "rate": 30.0, "playing": false, "recording": false, "whole": false, "ik": true,
            "all_bones": false, "also": [], "changed": false, "imported": true, "foreign": false,
            "values": [
                {"id": 7, "name": "Кисть", "property": "color", "value": [1, 0, 0, 1], "keyed": true, "keys": 2},
                {"id": null, "name": "Gone", "property": {"shape": "Blink"}, "value": [0.5], "keyed": false, "keys": 1}],
            "can": [{"id": 9, "property": {"shape": "Smile"}, "value": [0.0]}, {"id": 9, "property": "active", "value": [1.0]}],
            "moved": 65, "times": [0.0, 0.5, 1.0, 2.0],
            "rows": [{"id": 7, "name": "Кисть", "times": [0.0, 1.0]}],
            "ends": [{"id": 7, "name": "Кисть", "held": null},
                {"id": 8, "name": "Ступня", "held": {"id": 3, "name": "Пол"}}]
        })
    }

    fn show(window: &mut AnimationWindow, context: &Value) -> String {
        let input = json!({"panel": PANEL, "context": context});
        window.invoke("ui_panel", input).unwrap().to_string()
    }

    #[test]
    fn shows_a_clip_and_what_to_open() {
        let mut window = AnimationWindow::default();
        let ui = show(&mut window, &context());
        for part in [
            "Солдат",
            "Fire *",
            "повторный импорт его затрёт",
            "Все ключи",
            "Кисть",
            "Закрепить за «Цевьё»",
            "держится за «Пол»",
            "Форма Smile",
            "Кисть — Цвет",
            "Gone — Форма Blink",
            "hold_all",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        assert!(!ui.contains("Заодно в клипах"));
        let mut other = context();
        (other["whole"], other["foreign"]) = (json!(true), json!(true));
        let ui = show(&mut window, &other);
        assert!(ui.contains("also/Hero/Fire.aanim") && ui.contains("другого скелета"));
        let near = json!({"id": 4, "name": "Солдат", "clips": context()["clips"]});
        let ui = show(&mut window, &json!({"open": false, "near": near}));
        assert!(ui.contains("open/4/Hero/Fire.aanim") && ui.contains("new/4"));
        let ui = show(
            &mut window,
            &json!({"open": false, "selected": 9, "near": null}),
        );
        assert!(ui.contains("new/9"));
        show(&mut window, &Value::Null);
    }

    #[test]
    fn sends_what_is_done() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            if name == CONTEXT {
                return Ok(context());
            }
            let name = name.trim_start_matches("project_session.").to_owned();
            log.borrow_mut().push((name, input));
            Ok(Value::Null)
        });
        let mut window = AnimationWindow::default();
        show(&mut window, &context());
        let mut send = |action: &str, value: Value| {
            let input = json!({"panel": PANEL, "action": action, "value": value});
            window.invoke("ui_event", input)?;
            Ok::<_, PluginError>(calls.borrow_mut().pop())
        };
        let mut sends = |action: &str, value: Value, command: &str, input: Value| {
            let sent = send(action, value).unwrap().unwrap();
            assert_eq!((sent.0.as_str(), sent.1), (command, input), "{action}");
        };
        let view = "set_animation_view";
        sends("record", Value::Null, view, json!({"recording": true}));
        sends(
            "next",
            Value::Null,
            view,
            json!({"time": 1.0, "playing": false}),
        );
        sends(
            "previous",
            Value::Null,
            view,
            json!({"time": 0.0, "playing": false}),
        );
        sends(
            "keys:seek",
            json!(1.5),
            view,
            json!({"time": 1.5, "playing": false}),
        );
        sends("whole", Value::Null, view, json!({"whole": true}));
        sends("all_bones", json!(true), view, json!({"all_bones": true}));
        sends("rate", json!("60"), view, json!({"rate": 60.0}));
        sends(
            "also/Hero/Fire.aanim",
            json!(true),
            view,
            json!({"also": ["Hero/Fire.aanim"]}),
        );
        let open = json!({"id": 4, "clip": "Hero/Fire.aanim"});
        sends("clip", json!("Fire *"), "open_animation", open.clone());
        sends(
            "open/4/Hero/Fire.aanim",
            Value::Null,
            "open_animation",
            open,
        );
        sends("new/4", Value::Null, "new_animation", json!({"id": 4}));
        sends(
            "copy",
            Value::Null,
            "save_animation",
            json!({"copy": true, "replace": true}),
        );
        sends(
            "hold/7",
            Value::Null,
            "pin_bone",
            json!({"id": 7, "target": 9}),
        );
        sends(
            "release/8",
            Value::Null,
            "pin_bone",
            json!({"id": 8, "target": null}),
        );
        for (label, looping) in [("Да", json!(true)), ("Как у аниматора", Value::Null)]
        {
            sends(
                "looping",
                json!(label),
                "set_animation_looping",
                json!({ "looping": looping }),
            );
        }
        let add = json!({"action": "add", "keys": [[7, 0.5]]});
        sends("add", Value::Null, "animation_keys", add);
        // Events are marks like keys, and lines to type in.
        let step = json!({"time": 0.4, "name": "step", "value": "left"});
        let hit = json!({"time": 1.0, "name": "hit"});
        let new = json!({"time": 0.5, "name": "event"});
        let events = |all: Value| json!({ "events": all });
        for (action, value, wanted) in [
            ("event_add", Value::Null, json!([step, hit, new])),
            ("event/1/remove", Value::Null, json!([step])),
            (
                "event/1/value",
                json!("2,5"),
                json!([step, {"time": 1.0, "name": "hit", "value": 2.5}]),
            ),
            (
                "event/0/name",
                json!(" foot "),
                json!([{"time": 0.4, "name": "foot", "value": "left"}, hit]),
            ),
            (
                "event/1/time",
                json!(9.0),
                json!([step, {"time": 2.0, "name": "hit"}]),
            ),
        ] {
            sends(action, value, "set_animation_events", events(wanted));
        }
        // Colours, lamps and shapes.
        sends(
            "value_add/0",
            Value::Null,
            "set_animation_value",
            json!({"id": 9, "property": {"shape": "Smile"}, "value": [0.0]}),
        );
        sends(
            "value/0/set",
            json!([0.0, 1.0, 0.0, 1.0]),
            "set_animation_value",
            json!({"id": 7, "property": "color", "value": [0.0, 1.0, 0.0, 1.0]}),
        );
        sends(
            "value/0/key",
            Value::Null,
            "remove_animation_value",
            json!({"id": 7, "property": "color"}),
        );
        sends(
            "value/0/remove",
            Value::Null,
            "remove_animation_value",
            json!({"id": 7, "property": "color", "all": true}),
        );
        // Keys are picked, moved, copied and deleted.
        assert!(send("keys:select", json!([["7", 1.0], ["4", 2.0]]))
            .unwrap()
            .is_none());
        let sent = send("keys:move", json!(-0.5)).unwrap().unwrap().1;
        assert_eq!(
            sent,
            json!({"action": "move", "keys": [[7, 1.0], [4, 2.0]], "by": -0.5})
        );
        let sent = send("copy_here", Value::Null).unwrap().unwrap().1;
        assert_eq!(
            sent,
            json!({"action": "copy", "keys": [[7, 0.5], [4, 1.5]], "by": 0.0})
        );
        let sent = send("keys:delete", Value::Null).unwrap().unwrap().1;
        assert_eq!(sent["action"], "delete");
        send("keys:select", json!([["0", 1.0]])).unwrap();
        let sent = send("keys:move", json!(0.5)).unwrap().unwrap();
        assert_eq!(sent.0, "set_animation_events");
        assert_eq!(sent.1["events"][1], json!({"time": 1.5, "name": "hit"}));
        send("keys:select", json!([["0", 1.0]])).unwrap();
        let sent = send("keys:delete", Value::Null).unwrap().unwrap();
        assert_eq!(sent.1, events(json!([step])));
        assert!(send("event/7/remove", Value::Null).is_err());
        assert!(send("value/7/set", json!(1)).is_err());
        assert!(send("value_add/5", Value::Null).is_err());
        assert!(send("event/0/name", json!(" ")).is_err());
        for (action, value) in [
            ("clip", json!("Nobody")),
            ("time", json!("x")),
            ("dance", Value::Null),
            ("hold/x", Value::Null),
        ] {
            assert!(send(action, value).is_err(), "{action}");
        }
        mock::clear();
    }
}
