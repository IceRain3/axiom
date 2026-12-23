//! A WASM provider of the Inspector's `event_system_section` role: Unity's
//! Event System — the scene's one dispatcher of pointer and navigation
//! events (first selected object, navigation, drag threshold).
use axiom_plugin_sdk::form::{number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Event System (WASM)";
const KIND: &str = "event_system";
const CONTEXT: &str = "project_session.event_system";
const TITLE: &str = "Event System";
const ICON: &str = "event_system";
/// Where Add Component lists it.
const MENU: &str = "Компонент/События";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"first_selected": null, "send_navigation_events": true, "drag_threshold": 10.0})
}

const FIELDS: &[Field] = &[
    toggle("send_navigation_events", "Навигация"),
    number("drag_threshold", "Порог, px", 1.0, 0.0, 1000.0),
];

const HINT: &str = "Один на сцену. Вместе с компонентом «Модуль ввода» превращает мышь и клавиши в события объектов: наведение, нажатие, клик, перетаскивание, прокрутку, выбор и навигацию. Объекты под курсором находят компоненты «Лучи по коллайдерам» (по коллайдерам, ставится на камеру) и «Лучи по видимым объектам» (по видимым объектам своей иерархии). В скрипте: fn on_pointer_click(ctx, event) { … ctx }, а также ctx.hovered, ctx.selected и ctx.select = id. «Порог» — на сколько пикселей сдвинуть мышь, чтобы началось перетаскивание.";

const NONE: &str = "— нет —";

/// `(id, name)` of the scene's objects from the context.
fn objects(context: &Value) -> Vec<(u64, String)> {
    context["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|object| {
            Some((
                object["id"].as_u64()?,
                object["name"].as_str().unwrap_or_default().to_owned(),
            ))
        })
        .collect()
}

/// The picker label of an object: its name and id (names repeat).
fn object_label(id: u64, name: &str) -> String {
    format!("{name} ({id})")
}

/// The object id of a picker label (`None` for «— нет —»).
fn label_object(label: &str) -> PluginResult<Option<u64>> {
    if label == NONE {
        return Ok(None);
    }
    label
        .rsplit_once(" (")
        .and_then(|(_, id)| id.strip_suffix(')'))
        // As it was written before.
        .or_else(|| Some(label.rsplit_once('#')?.1))
        .and_then(|id| id.trim().parse().ok())
        .map(Some)
        .ok_or_else(|| PluginError::invalid(format!("unknown object {label}")))
}

fn object_picker(context: &Value, current: Option<u64>, none: &str, action: &str) -> Ui {
    let list = objects(context);
    let label = current
        .and_then(|id| list.iter().find(|(known, _)| *known == id))
        .map_or_else(|| none.to_owned(), |(id, name)| object_label(*id, name));
    Ui::select("", label, [none.to_owned()], action).of_objects(None)
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = vec![Ui::property(
        "Первый выбор",
        [object_picker(
            context,
            settings["first_selected"].as_u64(),
            NONE,
            &format!("first_selected/{id}"),
        )],
    )];
    if context["event_system"]["module"] != true {
        rows.push(Ui::hint(
            "Нет компонента «Модуль ввода»: события не обрабатываются. Добавьте его: Добавить компонент › События.",
        ));
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "first_selected" {
        let label = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("first_selected expects an object"))?;
        settings["first_selected"] = json!(label_object(label)?);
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
    fn first_selected_and_fields_are_edited() {
        let mut settings = defaults();
        edit(&mut settings, "first_selected", &json!("Button (2)")).unwrap();
        assert_eq!(settings["first_selected"], 2);
        edit(&mut settings, "first_selected", &json!(NONE)).unwrap();
        assert!(settings["first_selected"].is_null());
        assert!(edit(&mut settings, "first_selected", &json!("Button")).is_err());
        edit(&mut settings, "first_selected", &json!("Button #2")).unwrap();
        assert_eq!(settings["first_selected"], 2, "as written before");
        // The editor offers the objects itself; the chosen one is named.
        let ui = text(&section(&context()));
        assert!(ui.contains(r#""objects":{}"#) && ui.contains("first_selected/4"));
        let mut chosen = context();
        chosen["settings"]["first_selected"] = json!(2);
        assert!(text(&section(&chosen)).contains("Button (2)"));
        let sent = run(&[("drag_threshold/4", json!(25.0))]);
        assert_eq!(sets(&sent)[0]["drag_threshold"], 25.0);
    }
}
