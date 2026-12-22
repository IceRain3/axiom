//! A WASM provider of the Inspector's `player_input_manager_section` role:
//! Unity's Player Input Manager — joins players when a free device presses
//! a button or the join action, up to a maximum, and lets them leave.
use axiom_plugin_sdk::form::{choice, integer, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Player Input Manager (WASM)";
const KIND: &str = "player_input_manager";
const CONTEXT: &str = "project_session.player_input_manager";
const TITLE: &str = "Player Input Manager";
const ICON: &str = "players";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Ввод";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"join_behavior": "button_pressed", "join_action": "jump", "max_players": 4, "joining_enabled": true, "leave_on_disconnect": true})
}

const FIELDS: &[Field] = &[
    choice("join_behavior", "Вход", JOINS),
    integer("max_players", "Макс. игроков", 1.0, 4.0),
    toggle("joining_enabled", "Открыт"),
    toggle("leave_on_disconnect", "Выход"),
];

const HINT: &str = "Один на сцену. Игроки — объекты с компонентом «Ввод игрока»: пока устройство не подключилось, они ждут (ctx.joined = false, ввод нулевой). Свободное устройство (клавиатура или ещё не занятый геймпад) нажимает любую кнопку или «Действие входа» — и становится следующим игроком. Скрипт этого объекта получает fn on_player_joined(ctx, player) и on_player_left(ctx, player) (player.index, player.id, player.device); «Вручную» — скрипт ставит ctx.join_player = номер устройства (0 клавиатура, 1–4 геймпады). «Открыт» — новые игроки могут войти; «Выход» — игрок уходит, когда его геймпад отключают. Объекты игроков не создаются из префаба, а берутся из сцены; разделённого экрана пока нет.";

const JOINS: &[(&str, &str)] = &[
    ("button_pressed", "Любая кнопка"),
    ("join_action", "Действие входа"),
    ("manually", "Вручную (скрипт)"),
];
const NONE: &str = "— нет —";

fn top_rows(_settings: &Value, _id: u64, context: &Value) -> Vec<Ui> {
    let names: Vec<String> = context["players"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|player| player["name"].as_str().map(str::to_owned))
        .collect();
    if names.is_empty() {
        vec![Ui::hint(
            "В сцене нет объектов с компонентом «Ввод игрока»: добавьте его объектам игроков (Добавить компонент › Ввод).",
        )]
    } else {
        vec![Ui::property("Игроки", [Ui::label(names.join(", "))])]
    }
}

/// The join action, picked from the project's actions.
fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    if settings["join_behavior"] != "join_action" {
        return Vec::new();
    }
    let current = settings["join_action"].as_str().unwrap_or_default();
    let actions: Vec<String> = std::iter::once(NONE.to_owned())
        .chain(
            context["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        )
        .collect();
    vec![Ui::property(
        "Действие",
        [Ui::select(
            "",
            if current.is_empty() { NONE } else { current },
            actions,
            &format!("join_action/{id}"),
        )],
    )]
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "join_action" {
        let name = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("join_action expects an action"))?;
        settings["join_action"] = json!(if name == NONE { "" } else { name });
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
                        call("remove_player_component", json!({ "id": id, "kind": KIND }))?;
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
                        "set_player_component",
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
                    "project_session.add_player_component",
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
            "actions": ["move_x", "move_z", "jump", "fire"], "gamepad_bindings": true,
            "players": [{"id": 4, "name": "Player 1"}, {"id": 6, "name": "Player 2"}],
            "manager": {"id": 9, "name": "PlayerInputManager"}})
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
            |(name, input)| name == "project_session.add_player_component" && input["kind"] == KIND
        ));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_player_component")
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
    fn players_and_the_join_action_are_shown() {
        let mut ctx = context();
        assert!(text(&section(&ctx)).contains("Player 1, Player 2"));
        assert!(!text(&section(&ctx)).contains("join_action/4"));
        ctx["settings"]["join_behavior"] = json!("join_action");
        assert!(text(&section(&ctx)).contains("join_action/4"));
        let mut settings = defaults();
        edit(&mut settings, "join_action", &json!("fire")).unwrap();
        assert_eq!(settings["join_action"], "fire");
        let sent = run(&[
            ("max_players/4", json!(7)),
            ("join_behavior/4", json!("Вручную (скрипт)")),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["max_players"], 4);
        assert_eq!(
            sets[2]["join_behavior"], "manually",
            "two selected objects per edit"
        );
    }
}
