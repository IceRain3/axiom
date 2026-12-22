//! A WASM provider of the Inspector's `event_trigger_section` role: Unity's
//! Event Trigger — a list of events of the object, each calling a script
//! function or doing a built-in action on a target object.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Event Trigger (WASM)";
const KIND: &str = "event_trigger";
const CONTEXT: &str = "project_session.event_trigger";
const TITLE: &str = "Event Trigger";
const ICON: &str = "trigger";
/// Where Add Component lists it.
const MENU: &str = "Компонент/События";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"entries": [{"event": "pointer_click", "target": null, "action": "call", "argument": "on_click"}]})
}

const FIELDS: &[Field] = &[];

const HINT: &str = "Список событий объекта и что они делают. «Функция скрипта» вызывает у скрипта объекта-цели fn имя(ctx, event) (в списке — функции с двумя параметрами). Другие действия: звук, частицы, анимация, уничтожить, выбрать. Без компонента «Система событий» с компонентом «Модуль ввода» события не приходят. Объект под курсором находят компоненты «Лучи по коллайдерам» (по коллайдеру) или «Лучи по видимым объектам» (по видимому мешу).";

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
    format!("{name} #{id}")
}

/// The object id of a picker label (`None` for «— нет —»).
fn label_object(label: &str) -> PluginResult<Option<u64>> {
    if label == NONE {
        return Ok(None);
    }
    label
        .rsplit_once('#')
        .and_then(|(_, id)| id.trim().parse().ok())
        .map(Some)
        .ok_or_else(|| PluginError::invalid(format!("unknown object {label}")))
}

fn object_picker(context: &Value, current: Option<u64>, none: &str, action: &str) -> Ui {
    let list = objects(context);
    let label = current
        .and_then(|id| list.iter().find(|(known, _)| *known == id))
        .map_or_else(|| none.to_owned(), |(id, name)| object_label(*id, name));
    Ui::select(
        "",
        label,
        std::iter::once(none.to_owned())
            .chain(list.iter().map(|(id, name)| object_label(*id, name)))
            .collect::<Vec<_>>(),
        action,
    )
}

const EVENTS: &[(&str, &str)] = &[
    ("pointer_enter", "PointerEnter"),
    ("pointer_exit", "PointerExit"),
    ("pointer_down", "PointerDown"),
    ("pointer_up", "PointerUp"),
    ("pointer_click", "PointerClick"),
    ("initialize_potential_drag", "InitializePotentialDrag"),
    ("begin_drag", "BeginDrag"),
    ("drag", "Drag"),
    ("end_drag", "EndDrag"),
    ("drop", "Drop"),
    ("scroll", "Scroll"),
    ("update_selected", "UpdateSelected"),
    ("select", "Select"),
    ("deselect", "Deselect"),
    ("move", "Move"),
    ("submit", "Submit"),
    ("cancel", "Cancel"),
];
const ACTIONS: &[(&str, &str)] = &[
    ("call", "Функция скрипта"),
    ("play_sound", "Играть звук"),
    ("stop_sound", "Остановить звук"),
    ("play_particles", "Запустить частицы"),
    ("stop_particles", "Остановить частицы"),
    ("play_animation", "Играть анимацию"),
    ("destroy", "Уничтожить"),
    ("select", "Выбрать"),
];
const SELF: &str = "— этот объект —";
const ADD: &str = "Добавить событие…";
const MAX_ENTRIES: usize = 32;

fn label<'a>(list: &'a [(&str, &str)], key: &str) -> &'a str {
    list.iter()
        .find(|(stored, _)| *stored == key)
        .map_or(list[0].1, |(_, label)| label)
}

fn key<'a>(list: &'a [(&'a str, &'a str)], name: &str) -> PluginResult<&'a str> {
    list.iter()
        .find(|(stored, label)| *label == name || *stored == name)
        .map(|(stored, _)| *stored)
        .ok_or_else(|| PluginError::invalid(format!("unknown choice {name}")))
}

/// Script functions taking (ctx, event) on `node`.
fn functions(context: &Value, node: u64) -> Vec<String> {
    context["functions"][node.to_string()]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let entries = settings["entries"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let event = entry["event"].as_str().unwrap_or("pointer_click");
        let action = entry["action"].as_str().unwrap_or("call");
        let target = entry["target"].as_u64();
        let argument = entry["argument"].as_str().unwrap_or_default();
        rows.push(Ui::property(
            label(EVENTS, event),
            [
                Ui::button("× Удалить", &format!("entry_remove:{index}/{id}"))
                    .with_hint("Удалить событие"),
            ],
        ));
        rows.push(Ui::property(
            "  действие",
            [Ui::select(
                "",
                label(ACTIONS, action),
                ACTIONS
                    .iter()
                    .map(|(_, label)| (*label).to_owned())
                    .collect::<Vec<_>>(),
                &format!("entry:{index}:action/{id}"),
            )],
        ));
        rows.push(Ui::property(
            "  объект",
            [object_picker(
                context,
                target,
                SELF,
                &format!("entry:{index}:target/{id}"),
            )],
        ));
        match action {
            "call" => {
                let mut names = functions(context, target.unwrap_or(id));
                if !argument.is_empty() && !names.iter().any(|name| name == argument) {
                    names.insert(0, argument.to_owned());
                }
                rows.push(Ui::property(
                    "  функция",
                    [if names.is_empty() {
                        Ui::text_input("", argument, &format!("entry:{index}:argument/{id}"))
                    } else {
                        Ui::select("", argument, names, &format!("entry:{index}:argument/{id}"))
                    }],
                ));
            }
            "play_animation" => rows.push(Ui::property(
                "  клип",
                [Ui::text_input(
                    "",
                    argument,
                    &format!("entry:{index}:argument/{id}"),
                )],
            )),
            _ => {}
        }
    }
    rows.push(Ui::property(
        "",
        [Ui::select(
            "",
            ADD,
            std::iter::once(ADD.to_owned())
                .chain(EVENTS.iter().map(|(_, label)| (*label).to_owned()))
                .collect::<Vec<_>>(),
            &format!("entry_add/{id}"),
        )
        .disabled(entries.len() >= MAX_ENTRIES)],
    ));
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, field: &str, value: &Value) -> PluginResult<()> {
    let mut entries = settings["entries"].as_array().cloned().unwrap_or_default();
    let text = || {
        value
            .as_str()
            .ok_or_else(|| PluginError::invalid(format!("{field} expects text")))
    };
    if field == "entry_add" {
        let name = text()?;
        if name == ADD {
            return Ok(());
        }
        if entries.len() >= MAX_ENTRIES {
            return Err(PluginError::invalid(
                "an Event Trigger has at most 32 events",
            ));
        }
        let event = key(EVENTS, name)?;
        let function = format!("on_{event}");
        entries
            .push(json!({"event": event, "target": null, "action": "call", "argument": function}));
    } else if let Some(index) = field.strip_prefix("entry_remove:") {
        let index: usize = index
            .parse()
            .map_err(|_| PluginError::invalid("bad entry"))?;
        if index >= entries.len() {
            return Err(PluginError::invalid("bad entry"));
        }
        entries.remove(index);
    } else if let Some(rest) = field.strip_prefix("entry:") {
        let (index, part) = rest
            .split_once(':')
            .ok_or_else(|| PluginError::invalid("bad entry"))?;
        let index: usize = index
            .parse()
            .map_err(|_| PluginError::invalid("bad entry"))?;
        let entry = entries
            .get_mut(index)
            .ok_or_else(|| PluginError::invalid("bad entry"))?;
        match part {
            "action" => {
                let action = key(ACTIONS, text()?)?;
                entry["action"] = json!(action);
                entry["argument"] = json!(match action {
                    "call" => format!("on_{}", entry["event"].as_str().unwrap_or("pointer_click")),
                    "play_animation" => "Idle".to_owned(),
                    _ => String::new(),
                });
            }
            "target" => {
                let label = text()?;
                entry["target"] = json!(if label == SELF {
                    None
                } else {
                    label_object(label)?
                });
            }
            "argument" => {
                let argument = text()?.trim();
                if argument.chars().count() > 128 {
                    return Err(PluginError::invalid("the name is too long"));
                }
                entry["argument"] = json!(argument);
            }
            _ => return Err(PluginError::invalid(format!("unknown field {part}"))),
        }
    } else {
        return Err(PluginError::invalid(format!("unknown field {field}")));
    }
    settings["entries"] = json!(entries);
    Ok(())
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
    fn entries_are_added_edited_and_removed() {
        let mut settings = json!({"entries": []});
        edit(&mut settings, "entry_add", &json!("PointerEnter")).unwrap();
        assert_eq!(settings["entries"][0]["event"], "pointer_enter");
        assert_eq!(settings["entries"][0]["argument"], "on_pointer_enter");
        edit(&mut settings, "entry:0:target", &json!("Button #2")).unwrap();
        assert_eq!(settings["entries"][0]["target"], 2);
        edit(&mut settings, "entry:0:argument", &json!("on_click")).unwrap();
        edit(&mut settings, "entry:0:action", &json!("Играть звук")).unwrap();
        assert_eq!(settings["entries"][0]["action"], "play_sound");
        assert_eq!(settings["entries"][0]["argument"], "");
        edit(&mut settings, "entry:0:target", &json!(SELF)).unwrap();
        assert!(settings["entries"][0]["target"].is_null());
        assert!(edit(&mut settings, "entry:5:action", &json!("Уничтожить")).is_err());
        assert!(edit(&mut settings, "entry_add", &json!("Wiggle")).is_err());
        edit(&mut settings, "entry_remove:0", &Value::Null).unwrap();
        assert!(settings["entries"].as_array().unwrap().is_empty());
        // Functions of the target's script are offered.
        let mut ctx = context();
        ctx["settings"] = json!({"entries": [{"event": "pointer_click", "target": 2, "action": "call", "argument": "on_click"}]});
        let ui = text(&section(&ctx));
        assert!(
            ui.contains("PointerClick")
                && ui.contains("Функция скрипта")
                && ui.contains("entry_add/4")
        );
        let sent = run(&[("entry_add/4", json!("Submit"))]);
        assert_eq!(sets(&sent)[0]["entries"][1]["event"], "submit");
    }
}
