//! A WASM provider of the Inspector's `player_input_section` role: Unity's
//! Player Input — the object is one player, paired with a device (the
//! keyboard and mouse or a gamepad); its scripts read only that device.
use axiom_plugin_sdk::form::choice;
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Player Input (WASM)";
const KIND: &str = "player_input";
const CONTEXT: &str = "project_session.player_input";
const TITLE: &str = "Player Input";
const ICON: &str = "gamepad";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Ввод";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"scheme": "any", "behavior": "send_messages"})
}

const FIELDS: &[Field] = &[
    choice("scheme", "Устройство", SCHEMES),
    choice("behavior", "Поведение", BEHAVIORS),
];

const HINT: &str = "Объект — один игрок (до четырёх в сцене). Его скрипт читает в ctx.input, ctx.pressed, ctx.released только своё устройство: клавиатуру с мышью или свой геймпад. Также ctx.player (номер с 0), ctx.joined и ctx.device. «Вызывать функции» вызывает fn on_<действие>(ctx, value) при нажатии, отпускании и изменении значения, например on_jump; «Вызывать и у детей» — ещё и у дочерних объектов. Без компонента «Менеджер игроков» игроки играют сразу: «Любое» — все устройства, «Геймпад» — следующий свободный. С менеджером ждут подключения.";

const SCHEMES: &[(&str, &str)] = &[
    ("any", "Любое"),
    ("keyboard_mouse", "Клавиатура и мышь"),
    ("gamepad", "Геймпад"),
];
const BEHAVIORS: &[(&str, &str)] = &[
    ("send_messages", "Send Messages"),
    ("broadcast_messages", "Broadcast Messages"),
    ("none", "Только ctx.input"),
];

/// Which player this object is, and what is missing.
fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let players: Vec<u64> = context["players"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|player| player["id"].as_u64())
        .collect();
    let number = players
        .iter()
        .position(|&player| player == id)
        .map_or(0, |index| index + 1);
    let mut rows = vec![Ui::property(
        "Игрок",
        [Ui::label(format!("{number} из {}", players.len()))],
    )];
    if settings["scheme"] == "gamepad" && context["gamepad_bindings"] != true {
        rows.push(Ui::hint(
            "Ни одно действие не привязано к геймпаду: добавьте кнопку или стик в «Файл › Настройки ввода».",
        ));
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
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
    fn the_player_number_and_missing_gamepads_are_shown() {
        let mut ctx = context();
        assert!(text(&section(&ctx)).contains("1 из 2"));
        ctx["settings"]["scheme"] = json!("gamepad");
        ctx["gamepad_bindings"] = json!(false);
        assert!(text(&section(&ctx)).contains("кнопку или стик"));
        let sent = run(&[
            ("scheme/4", json!("Геймпад")),
            ("behavior/4", json!("Broadcast Messages")),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["scheme"], "gamepad");
        assert_eq!(sets[2]["behavior"], "broadcast_messages");
    }
}
