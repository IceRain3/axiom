//! A WASM provider of the Inspector's `off_mesh_link_section` role: Unity's Off
//! Mesh Link — joins two places of the floors that are not connected by
//! walking (a jump, a ladder, a gap).
use axiom_plugin_sdk::form::{number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Off Mesh Link (WASM)";
const KIND: &str = "off_mesh_link";
const CONTEXT: &str = "project_session.off_mesh_link";
const TITLE: &str = "Off Mesh Link";
const ICON: &str = "nav_link";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Навигация";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"start": null, "end": null, "cost_override": -1.0, "bidirectional": true, "activated": true, "auto_update_positions": false})
}

const FIELDS: &[Field] = &[
    number("cost_override", "Стоимость", 0.1, -1.0, 100000.0),
    toggle("bidirectional", "Обратно"),
    toggle("activated", "Включён"),
    toggle("auto_update_positions", "Следить"),
];

const HINT: &str = "Соединяет два места сетки, между которыми не пройти пешком (прыжок, лестница, пропасть). Концы — объекты сцены у пола (до 1.5 м от сетки): переход начинается с ближайшего места, где агент может стоять; в окне «Сцена» переход — зелёная дуга. Агент проходит его по прямой со своей скоростью, скрипт видит ctx.on_link. Стоимость — цена пути через переход (меньше нуля — его длина). Обратно — можно идти от конца к началу. Следить — концы двигаются вместе с объектами. Пока один из концов или сам объект перехода выключен, переход закрыт.";
const NONE: &str = "— нет —";

/// "Name (id)" of a scene object from the context.
fn object_label(context: &Value, id: u64) -> String {
    let name = context["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|object| object["id"].as_u64() == Some(id))
        .and_then(|object| object["name"].as_str())
        .unwrap_or("?");
    format!("{name} ({id})")
}

/// A select of the scene's objects (and "none") for `key`.
fn object_row(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Ui {
    let current = settings[key]
        .as_u64()
        .map_or(NONE.to_owned(), |object| object_label(context, object));
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|object| Some((object["id"].as_u64()?, object["name"].as_str())))
            .filter(|(object, _)| *object != id)
            .take(500)
            .map(|(object, name)| format!("{} ({object})", name.unwrap_or("?"))),
    );
    Ui::property(
        label,
        [Ui::select("", &current, options, &format!("{key}/{id}"))],
    )
}

/// The object id of a label made by [`object_label`] (None for "none").
fn object_of(value: &Value) -> PluginResult<Value> {
    let label = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected an object"))?;
    if label == NONE {
        return Ok(Value::Null);
    }
    let id = label
        .rsplit_once(" (")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(|| PluginError::invalid(format!("unknown object {label}")))?;
    Ok(json!(id))
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = vec![
        object_row("Начало", "start", settings, id, context),
        object_row("Конец", "end", settings, id, context),
    ];
    for (key, word) in [("start_connected", "Начало"), ("end_connected", "Конец")] {
        if context[key] == false {
            rows.push(Ui::hint(format!(
                "{word} дальше 1.5 м от сетки проходимости: переход не соединится."
            )));
        }
    }
    if settings["start"].is_null() || settings["end"].is_null() {
        rows.push(Ui::hint("Выберите объекты на обоих концах перехода."));
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "start" || key == "end" {
        settings[key] = object_of(value)?;
        return Ok(());
    }
    edit(settings, key, value)
}

fn section(context: &Value) -> Ui {
    let (Some(settings), Some(id)) = (
        context
            .get("settings")
            .filter(|settings| settings.is_object()),
        context.get("id").and_then(Value::as_u64),
    ) else {
        return Ui::column([]);
    };
    let mut rows = top_rows(settings, id, context);
    rows.extend(form::rows(settings, FIELDS, id));
    rows.extend(bottom_rows(settings, id, context));
    rows.push(Ui::hint(HINT));
    Ui::component(
        &format!("{KIND}/{id}"),
        TITLE,
        ICON,
        [MenuItem::new(
            "Удалить компонент",
            &format!("remove/{id}"),
            false,
        )],
        rows,
    )
}

#[derive(Default)]
struct Section;

impl Plugin for Section {
    fn describe() -> Description {
        Description::new()
            .panel(PANEL, PANEL_TITLE)
            .menu(MenuEntry::new(MENU, TITLE, "add").icon(ICON))
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(section(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                let (key, id) = form::split_action(&event.action)?;
                let call = |command: &str, input: Value| {
                    host::call(&format!("project_session.{command}"), input).map(|_| Value::Null)
                };
                if key == "restart" {
                    return call("restart_particles", json!({}));
                }
                let primary = host::call(CONTEXT, json!({ "id": id }))?;
                for id in form::targets(&primary, id) {
                    if key == "remove" {
                        call("remove_nav_component", json!({ "id": id, "kind": KIND }))?;
                        continue;
                    }
                    let context = host::call(CONTEXT, json!({ "id": id }))?;
                    let mut settings = context
                        .get("settings")
                        .filter(|settings| settings.is_object())
                        .cloned()
                        .ok_or_else(|| {
                            PluginError::invalid(format!("the object has no {TITLE}"))
                        })?;
                    edit_in(&context, &mut settings, key, &event.value)?;
                    call(
                        "set_nav_component",
                        json!({"id": id, "kind": KIND, "settings": settings}),
                    )?;
                }
                if RESTART_ON.contains(&key) {
                    call("restart_particles", json!({}))?;
                }
                Ok(Value::Null)
            }
            "menu" => {
                let action = input
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PluginError::invalid("menu expects an action"))?;
                if action != "add" {
                    return Err(PluginError::invalid(format!("unknown action {action}")));
                }
                host::call("project_session.add_nav_component", json!({ "kind": KIND }))?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(Section);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({"id": 4, "kind": KIND, "settings": defaults(), "selection": [4, 6],
            "meshes": [{"path": "__axiom_builtin__/cube.json", "label": "Cube"},
                {"path": "Models/Crate/material-0.json", "label": "Models/Crate/material-0.json"}],
            "mesh": "__axiom_builtin__/cube.json",
            "material": "Red", "materials": ["Red", "Blue"], "has_mesh": true,
            "bones": 24, "root_bone": "Armature/Hips",
            "objects": [{"id": 4, "name": "Agent"}, {"id": 6, "name": "Goal"}, {"id": 7, "name": "Ledge"}],
            "baked": {"walkable": 1200, "cell": 0.25}, "on_navmesh": true,
            "start_connected": true, "end_connected": false,
            "playing": false})
    }

    fn text(ui: &Ui) -> String {
        serde_json::to_string(ui).unwrap()
    }

    /// Runs events against a mock session; returns the calls made.
    fn run(events: &[(&str, Value)]) -> Vec<(String, Value)> {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == CONTEXT {
                let mut context = context();
                context["id"] = input["id"].clone();
                return Ok(context);
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = Section;
        for (action, value) in events {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap();
        }
        assert!(plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "nope/4", "value": 1})
            )
            .is_err());
        plugin.invoke("menu", json!({"action": "add"})).unwrap();
        assert!(plugin.invoke("menu", json!({"action": "other"})).is_err());
        mock::clear();
        let sent = sent.borrow().clone();
        assert!(sent
            .iter()
            .any(|(name, input)| name == "project_session.add_nav_component"
                && input["kind"] == KIND));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_nav_component")
            .map(|(_, input)| input["settings"].clone())
            .collect()
    }

    #[test]
    fn renders_the_component_and_nothing_without_one() {
        let ui = text(&section(&context()));
        assert!(ui.contains(TITLE) && ui.contains("remove/4"));
        assert_eq!(section(&json!({"id": 4, "settings": null})), Ui::column([]));
        let description = serde_json::to_string(&Section::describe()).unwrap();
        assert!(description.contains(MENU));
    }

    #[test]
    fn ends_are_picked_and_checked() {
        let ui = text(&section(&context()));
        assert!(ui.contains("start/4") && ui.contains("end/4"));
        assert!(ui.contains("Конец дальше 1.5 м") && ui.contains("обоих концах"));
        let mut settings = defaults();
        edit_in(&context(), &mut settings, "end", &json!("Ledge (7)")).unwrap();
        assert_eq!(settings["end"], 7);
        let sent = run(&[
            ("start/4", json!("Goal (6)")),
            ("bidirectional/4", json!(false)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["start"], 6);
        assert_eq!(sets[2]["bidirectional"], false);
    }
}
