//! A WASM provider of the Inspector's `standalone_input_module_section`
//! role: Unity's Standalone Input Module — mouse and navigation input of
//! the Event System, with axes and buttons from the project's actions.
use axiom_plugin_sdk::form::number;
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Standalone Input Module (WASM)";
const KIND: &str = "standalone_input_module";
const CONTEXT: &str = "project_session.standalone_input_module";
const TITLE: &str = "Standalone Input Module";
const ICON: &str = "input_module";
/// Where Add Component lists it.
const MENU: &str = "Компонент/События";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"horizontal": "move_x", "vertical": "move_z", "submit": "jump", "cancel": "", "actions_per_second": 10.0, "repeat_delay": 0.5})
}

const FIELDS: &[Field] = &[
    number("actions_per_second", "Повторов/с", 0.5, 0.1, 100.0),
    number("repeat_delay", "Задержка, с", 0.05, 0.0, 10.0),
];

const HINT: &str = "Ввод для компонента «Система событий»: мышь (наведение, кнопки, колесо) и навигация. Оси и кнопки — действия из «Файл › Настройки ввода». Горизонталь: плюс — вправо; вертикаль: минус — вверх (как W в move_z). Удержание направления: первый шаг сразу, следующий через «Задержку», дальше «Повторов/с». Подтвердить и Отмена отправляют submit и cancel выбранному объекту. Добавляет на этот объект компонент «Система событий», если его ещё нет.";

const NONE: &str = "— нет —";

/// The axis and button pickers: input actions of the project.
fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let actions: Vec<String> = context["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    [
        ("horizontal", "Горизонталь"),
        ("vertical", "Вертикаль"),
        ("submit", "Подтвердить"),
        ("cancel", "Отмена"),
    ]
    .into_iter()
    .map(|(key, label)| {
        let current = settings[key].as_str().unwrap_or_default();
        Ui::property(
            label,
            [Ui::select(
                "",
                if current.is_empty() { NONE } else { current },
                std::iter::once(NONE.to_owned())
                    .chain(actions.iter().cloned())
                    .collect::<Vec<_>>(),
                &format!("{key}/{id}"),
            )],
        )
    })
    .collect()
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if matches!(key, "horizontal" | "vertical" | "submit" | "cancel") {
        let name = value
            .as_str()
            .ok_or_else(|| PluginError::invalid(format!("{key} expects an action")))?;
        settings[key] = json!(if name == NONE { "" } else { name });
        return Ok(());
    }
    form::apply(settings, FIELDS, key, value)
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
                        call("remove_event_component", json!({ "id": id, "kind": KIND }))?;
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
                    edit(&mut settings, key, &event.value)?;
                    call(
                        "set_event_component",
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
                host::call(
                    "project_session.add_event_component",
                    json!({ "kind": KIND }),
                )?;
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
            "playing": false,
            "objects": [{"id": 1, "name": "Main Camera"}, {"id": 2, "name": "Button"}],
            "actions": ["move_x", "move_z", "jump"], "functions": {"2": ["on_click", "open"]},
            "has_camera": true, "event_system": {"id": 4, "name": "EventSystem", "module": true}})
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
        assert!(sent.iter().any(
            |(name, input)| name == "project_session.add_event_component" && input["kind"] == KIND
        ));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_event_component")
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
    fn actions_are_picked_from_the_project() {
        let mut settings = defaults();
        edit(&mut settings, "cancel", &json!("jump")).unwrap();
        assert_eq!(settings["cancel"], "jump");
        edit(&mut settings, "submit", &json!(NONE)).unwrap();
        assert_eq!(settings["submit"], "");
        let ui = text(&section(&context()));
        assert!(ui.contains("move_x") && ui.contains("horizontal/4"));
        let sent = run(&[("repeat_delay/4", json!(0.3))]);
        assert_eq!(sets(&sent)[0]["repeat_delay"], 0.3);
    }
}
