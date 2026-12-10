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
        [
            Ui::label(path.rsplit('/').next().unwrap_or(path)),
            Ui::button("Показать", &action("reveal")),
        ],
    )];
    if !instance["is_root"].as_bool().unwrap_or(false) {
        rows.push(Ui::hint("Объект внутри экземпляра префаба."));
    }
    if !instance["exists"].as_bool().unwrap_or(false) {
        rows.push(Ui::hint(
            "Файл префаба не найден: «Применить» создаст его заново.",
        ));
    }
    let modified = instance["modified"].as_bool().unwrap_or(false);
    rows.push(Ui::property(
        "Изменения",
        [if modified {
            Ui::label("есть — применить или отменить")
        } else {
            Ui::label("нет")
        }],
    ));
    rows.push(Ui::row([
        Ui::button("Применить ко всем", &action("apply")).disabled(!modified),
        Ui::button("Отменить", &action("revert")).disabled(!modified),
        Ui::button("Распаковать", &action("unpack")),
    ]));
    rows.push(Ui::hint(
        "Свои имя, родитель и положение есть у каждого экземпляра; \
         остальное берётся из файла.",
    ));
    Ui::component(
        &format!("prefab/{id}"),
        "Prefab",
        "prefab",
        [
            MenuItem::new("Применить ко всем", &action("apply"), false),
            MenuItem::new("Отменить изменения", &action("revert"), false),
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
        let id: u64 = id
            .parse()
            .map_err(|_| PluginError::invalid("bad object id"))?;
        let command = match name {
            "apply" => "apply_prefab",
            "revert" => "revert_prefab",
            "unpack" => "unpack_prefab",
            "reveal" => {
                let info = host::call("project_session.prefab", json!({ "id": id }))?;
                let path = info
                    .pointer("/instance/path")
                    .cloned()
                    .ok_or_else(|| PluginError::invalid("not a prefab instance"))?;
                return host::call("project_session.select_file", json!({ "path": path }))
                    .map(|_| Value::Null);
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
}
