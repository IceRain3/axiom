//! Prefabs (Unity's prefabs): «Создать префаб» saves the selected object
//! with its children and components as a `.aprefab` file; the Inspector
//! section of an instance shows its file and applies, reverts or unpacks
//! it. Instances are placed by dragging the file into the Hierarchy or the
//! Scene. Everything goes through `project_session.*` prefab commands.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const MENU: &str = "Правка";

#[derive(Default)]
struct Prefabs;

/// Most changes shown at once.
const SHOWN: usize = 40;

/// A value in a few letters.
fn short(value: &Value) -> String {
    let text = match value {
        Value::Null => return "—".into(),
        Value::String(text) => text.clone(),
        Value::Number(number) => match number.as_f64() {
            Some(number) => ((number * 1000.0).round() / 1000.0).to_string(),
            None => number.to_string(),
        },
        Value::Array(items) if items.len() <= 4 => {
            items.iter().map(short).collect::<Vec<_>>().join(", ")
        }
        Value::Array(_) | Value::Object(_) => return "…".into(),
        Value::Bool(on) => on.to_string(),
    };
    match text.char_indices().nth(24) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// What an instance has of its own, in a line.
fn told(change: &Value) -> String {
    let name = change["name"].as_str().unwrap_or_default();
    match change["kind"].as_str() {
        Some("added") => return format!("{name}: + объект"),
        Some("removed") => return format!("{name}: − объект"),
        Some("material") => return format!("{name}: материал"),
        _ => {}
    }
    let path = change["path"].as_array();
    let parts: Vec<&str> = path
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        // Numbers of places inside, and words around them, say nothing.
        .filter(|part| !["0", "scripts", "fields"].contains(part))
        .map(|part| part.split('#').next().unwrap_or(part))
        .map(|part| part.rsplit('/').next().unwrap_or(part))
        .collect();
    format!(
        "{name}: {} {} -> {}",
        parts.join(" · "),
        short(&change["before"]),
        short(&change["now"])
    )
}

fn section(context: &Value) -> Ui {
    let (Some(instance), Some(id)) = (
        context
            .get("instance")
            .filter(|instance| instance.is_object()),
        context.get("id").and_then(Value::as_u64),
    ) else {
        return Ui::column([]);
    };
    let path = instance["path"].as_str().unwrap_or_default();
    let action = |name: &str| format!("{name}/{id}");
    let mut rows = vec![Ui::property(
        "Файл",
        [Ui::label(path.rsplit('/').next().unwrap_or(path))],
    )];
    rows.push(Ui::row([
        Ui::button("Открыть", &action("open"))
            .with_hint("Открыть префаб: правка подействует на все его экземпляры"),
        Ui::button("Показать", &action("reveal")),
    ]));
    if !instance["is_root"].as_bool().unwrap_or(false) {
        rows.push(Ui::hint("Объект внутри экземпляра префаба."));
    }
    if !instance["exists"].as_bool().unwrap_or(false) {
        rows.push(Ui::hint(
            "Файл префаба не найден: «Применить» создаст его заново.",
        ));
    }
    let modified = instance["modified"].as_bool().unwrap_or(false);
    let none = Vec::new();
    let own = instance["overrides"].as_array().unwrap_or(&none);
    let count = instance["count"].as_u64().unwrap_or(0) as usize;
    if own.is_empty() {
        rows.push(Ui::property("Своё у экземпляра", [Ui::label("нет")]));
    } else {
        rows.push(Ui::property(
            "Своё у экземпляра",
            [Ui::label(count.max(own.len()).to_string())],
        ));
    }
    for change in own.iter().take(SHOWN) {
        let token = change["token"].as_str().unwrap_or_default();
        rows.push(Ui::separator());
        rows.push(Ui::label(told(change)));
        rows.push(Ui::row([
            Ui::button("Применить", &format!("apply_one/{id}/{token}"))
                .with_hint("Записать в файл префаба: изменятся все экземпляры"),
            Ui::button("Вернуть", &format!("revert_one/{id}/{token}"))
                .with_hint("Взять из файла префаба"),
        ]));
    }
    if count > SHOWN {
        rows.push(Ui::hint(format!("ещё {}", count - SHOWN)));
    }
    rows.push(Ui::separator());
    rows.push(Ui::row([
        Ui::button("Применить всё", &action("apply")).disabled(!modified),
        Ui::button("Вернуть всё", &action("revert")).disabled(!modified),
    ]));
    rows.push(Ui::button("Распаковать", &action("unpack")));
    rows.push(Ui::hint(
        "Свои имя, родитель и положение есть у каждого экземпляра; \
         остальное берётся из файла.",
    ));
    Ui::component(
        &format!("prefab/{id}"),
        "Prefab",
        "prefab",
        [
            MenuItem::new("Применить всё", &action("apply"), false),
            MenuItem::new("Вернуть всё", &action("revert"), false),
            MenuItem::new("Распаковать", &action("unpack"), false),
        ],
        rows,
    )
}

impl Prefabs {
    fn event(&mut self, event: UiEvent) -> PluginResult {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let (name, id) = event
            .action
            .split_once('/')
            .ok_or_else(|| PluginError::invalid("unknown action"))?;
        if name == "apply_one" || name == "revert_one" {
            let (id, token) = id
                .split_once('/')
                .ok_or_else(|| PluginError::invalid("which change?"))?;
            let id: u64 = id
                .parse()
                .map_err(|_| PluginError::invalid("bad object id"))?;
            let command = match name {
                "apply_one" => "project_session.apply_override",
                _ => "project_session.revert_override",
            };
            return host::call(command, json!({ "id": id, "token": token })).map(|_| Value::Null);
        }
        let id: u64 = id
            .parse()
            .map_err(|_| PluginError::invalid("bad object id"))?;
        let command = match name {
            "apply" => "apply_prefab",
            "revert" => "revert_prefab",
            "unpack" => "unpack_prefab",
            "reveal" | "open" => {
                let info = host::call("project_session.prefab", json!({ "id": id }))?;
                let path = info
                    .pointer("/instance/path")
                    .cloned()
                    .ok_or_else(|| PluginError::invalid("not a prefab instance"))?;
                let command = match name {
                    "open" => "project_session.open_prefab",
                    _ => "project_session.select_file",
                };
                return host::call(command, json!({ "path": path })).map(|_| Value::Null);
            }
            other => return Err(PluginError::invalid(format!("unknown action {other}"))),
        };
        host::call(&format!("project_session.{command}"), json!({ "id": id })).map(|_| Value::Null)
    }

    fn menu(&mut self, action: &str) -> PluginResult {
        let primary = host::call("project_session.selection", json!({}))?["primary"].as_u64();
        let Some(id) = primary else {
            return Ok(Value::Null);
        };
        match action {
            "create" => host::call("project_session.create_prefab", json!({ "id": id })),
            "apply" => host::call("project_session.apply_prefab", json!({ "id": id })),
            other => Err(PluginError::invalid(format!("unknown action {other}"))),
        }
        .map(|_| Value::Null)
    }
}

impl Plugin for Prefabs {
    fn describe() -> Description {
        Description::new()
            .panel(PANEL, "Префаб (WASM)")
            .menu(MenuEntry::new(MENU, "Создать префаб", "create").in_context_menu())
            .menu(MenuEntry::new(MENU, "Применить префаб", "apply"))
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
            "ui_event" => self.event(parse(input)?),
            "menu" => {
                let action = input
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PluginError::invalid("menu expects an action"))?
                    .to_owned();
                self.menu(&action)
            }
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
        }
    }
}

axiom_plugin!(Prefabs);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context(modified: bool) -> Value {
        json!({"id": 7, "instance": {"root": 7, "path": "Prefabs/Enemy.aprefab",
            "is_root": true, "exists": true, "modified": modified}})
    }

    #[test]
    fn shows_instances_only() {
        let text = serde_json::to_string(&section(&context(true))).unwrap();
        assert!(text.contains("Enemy.aprefab") && text.contains("apply/7"));
        assert_eq!(section(&json!({"id": 7, "instance": null})), Ui::column([]));
        let description = Prefabs::describe();
        assert!(description.menus[0].context);
    }

    #[test]
    fn buttons_and_menus_call_prefab_commands() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(match name {
                "project_session.selection" => json!({"ids": [7], "primary": 7}),
                "project_session.prefab" => context(false),
                _ => Value::Null,
            })
        });
        let mut plugin = Prefabs;
        let event = |action: &str| json!({"panel": PANEL, "action": action, "value": null});
        for action in ["apply/7", "revert/7", "unpack/7", "reveal/7"] {
            plugin.invoke("ui_event", event(action)).unwrap();
        }
        plugin.invoke("menu", json!({"action": "create"})).unwrap();
        assert!(plugin.invoke("ui_event", event("nope/7")).is_err());
        let names: Vec<String> = sent.borrow().iter().map(|(name, _)| name.clone()).collect();
        assert_eq!(
            names,
            [
                "project_session.apply_prefab",
                "project_session.revert_prefab",
                "project_session.unpack_prefab",
                "project_session.prefab",
                "project_session.select_file",
                "project_session.selection",
                "project_session.create_prefab"
            ]
        );
        assert_eq!(sent.borrow()[4].1, json!({"path": "Prefabs/Enemy.aprefab"}));
        mock::clear();
    }

    #[test]
    fn every_change_is_told_and_has_two_ways() {
        let mut context = context(true);
        context["instance"]["count"] = json!(3);
        context["instance"]["overrides"] = json!([
            {"token": "3:/light/range", "kind": "field", "name": "Lamp",
             "path": ["light", "range"], "before": 10.0, "now": 5.25},
            {"token": "1:/scripts/A~1B.rhai#0/fields/speed", "kind": "field", "name": "Man",
             "path": ["scripts", "A/B.rhai#0", "fields", "speed"], "before": null, "now": 2},
            {"token": "+45", "kind": "added", "name": "Flag", "path": []}
        ]);
        let text = serde_json::to_string(&section(&context)).unwrap();
        for part in [
            "Lamp: light · range 10 -> 5.25",
            "Man: B.rhai · speed — -> 2",
            "Flag: + объект",
            "apply_one/7/3:/light/range",
            "revert_one/7/+45",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(match name {
                "project_session.prefab" => super::tests::context(false),
                _ => Value::Null,
            })
        });
        let mut plugin = Prefabs;
        let event = |action: &str| json!({"panel": PANEL, "action": action, "value": null});
        for action in [
            "apply_one/7/1:/scripts/A~1B.rhai#0/fields/speed",
            "revert_one/7/+45",
            "open/7",
        ] {
            plugin.invoke("ui_event", event(action)).unwrap();
        }
        let sent = sent.borrow();
        assert_eq!(
            sent[0],
            (
                "project_session.apply_override".into(),
                json!({"id": 7, "token": "1:/scripts/A~1B.rhai#0/fields/speed"})
            )
        );
        assert_eq!(sent[1].0, "project_session.revert_override");
        assert_eq!(
            sent[3],
            (
                "project_session.open_prefab".into(),
                json!({"path": "Prefabs/Enemy.aprefab"})
            )
        );
        mock::clear();
    }
}
