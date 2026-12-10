//! The Project Settings window as a dock tab (Окно → Настройки проекта):
//! the product name and player window, and the input actions — axes with
//! negative/positive keys and buttons — that scripts read as
//! `ctx.input.<name>`, `ctx.pressed.<name>` and `ctx.released.<name>`.
//! Settings live in `ProjectSettings.json` and are written through
//! `project_session.set_project_settings` (validated by the host).
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "settings";
const CONTEXT: &str = "project_session.project_settings";
const REMOVE: &str = "— убрать —";
const ADD: &str = "+ клавиша";
const SIDES: [&str; 2] = ["negative", "positive"];

#[derive(Default)]
struct SettingsWindow;

fn keys(context: &Value) -> Vec<String> {
    context["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Key selectors of one side of an action plus an "add key" selector.
fn key_row(index: usize, side: &str, bound: &[String], all: &[String]) -> Vec<Ui> {
    let mut row: Vec<Ui> = bound
        .iter()
        .enumerate()
        .map(|(k, key)| {
            let mut options = vec![REMOVE.to_owned()];
            options.extend(all.iter().cloned());
            Ui::select(
                "",
                key.as_str(),
                options,
                &format!("key/{index}/{side}/{k}"),
            )
        })
        .collect();
    if bound.len() < 4 {
        let mut options = vec![ADD.to_owned()];
        options.extend(all.iter().filter(|key| !bound.contains(key)).cloned());
        row.push(Ui::select(
            "",
            ADD,
            options,
            &format!("add_key/{index}/{side}"),
        ));
    }
    row
}

fn action_block(index: usize, action: &Value, all: &[String]) -> Ui {
    let name = action["name"].as_str().unwrap_or_default();
    let negative = strings(&action["negative"]);
    let positive = strings(&action["positive"]);
    let axis = !negative.is_empty();
    let mut rows = vec![
        Ui::property("Имя", [Ui::text_input("", name, &format!("name/{index}"))]),
        Ui::property(
            "Тип",
            [Ui::select(
                "",
                if axis { "Ось" } else { "Кнопка" },
                ["Ось".to_string(), "Кнопка".to_string()],
                &format!("kind/{index}"),
            )],
        ),
    ];
    if axis {
        rows.push(Ui::property(
            "− (−1)",
            [Ui::column(key_row(index, "negative", &negative, all))],
        ));
        rows.push(Ui::property(
            "+ (+1)",
            [Ui::column(key_row(index, "positive", &positive, all))],
        ));
    } else {
        rows.push(Ui::property(
            "Клавиши",
            [Ui::column(key_row(index, "positive", &positive, all))],
        ));
    }
    Ui::component(
        &format!("action/{index}"),
        name,
        if axis { "axis" } else { "keyboard" },
        [MenuItem::new(
            "Удалить действие",
            &format!("remove/{index}"),
            false,
        )],
        rows,
    )
}

fn panel(context: &Value) -> Ui {
    let settings = &context["settings"];
    if !settings.is_object() {
        return Ui::hint("Настройки проекта недоступны.");
    }
    let all = keys(context);
    let mut children = Vec::new();
    if let Some(error) = context["error"].as_str() {
        children.push(Ui::hint(format!(
            "ProjectSettings.json содержит ошибку, показаны значения по умолчанию: {error}"
        )));
    }
    if context["playing"].as_bool().unwrap_or(false) {
        children.push(Ui::hint("Остановите игру, чтобы менять настройки."));
    }
    let window = &settings["window"];
    children.push(Ui::component(
        "player",
        "Игрок",
        "window",
        [],
        [
            Ui::property(
                "Название",
                [Ui::text_input(
                    "",
                    settings["product_name"].as_str().unwrap_or("Game"),
                    "product_name",
                )],
            ),
            Ui::property(
                "Ширина",
                [Ui::number(
                    "",
                    window["width"].as_f64().unwrap_or(1280.0),
                    1.0,
                    "width",
                )],
            ),
            Ui::property(
                "Высота",
                [Ui::number(
                    "",
                    window["height"].as_f64().unwrap_or(720.0),
                    1.0,
                    "height",
                )],
            ),
            Ui::property(
                "Полный экран",
                [Ui::checkbox(
                    "",
                    window["fullscreen"].as_bool().unwrap_or(false),
                    "fullscreen",
                )],
            ),
            Ui::hint("Название — заголовок окна и имя файла собранной игры."),
        ],
    ));
    let actions = settings["input"].as_array().cloned().unwrap_or_default();
    let mut input = vec![Ui::hint(
        "Скрипты читают ctx.input.<имя> (ось −1…1, кнопка 0/1), \
         ctx.pressed.<имя> и ctx.released.<имя>. move_x и move_z также \
         дают ctx.input_x / ctx.input_z. Esc зарезервирован.",
    )];
    input.extend(
        actions
            .iter()
            .enumerate()
            .map(|(index, action)| action_block(index, action, &all)),
    );
    input.push(Ui::row([
        Ui::button("+ Действие", "add_action"),
        Ui::button("По умолчанию", "reset_input"),
    ]));
    children.push(Ui::component("input", "Ввод", "keyboard", [], input));
    Ui::column(children)
}

fn index(text: &str, len: usize) -> PluginResult<usize> {
    text.parse()
        .ok()
        .filter(|index| *index < len)
        .ok_or_else(|| PluginError::invalid(format!("no input action {text}")))
}

fn side(text: &str) -> PluginResult<&'static str> {
    SIDES
        .into_iter()
        .find(|side| *side == text)
        .ok_or_else(|| PluginError::invalid(format!("no side {text}")))
}

/// Lower-case words joined by `_`, as the host requires.
fn action_name(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            ' ' | '-' => '_',
            c => c.to_ascii_lowercase(),
        })
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
        .take(64)
        .collect()
}

/// The default action set, as the host defines it.
fn default_input() -> Value {
    json!([
        {"name": "move_x", "negative": ["A", "Left"], "positive": ["D", "Right"]},
        {"name": "move_z", "negative": ["W", "Up"], "positive": ["S", "Down"]},
        {"name": "jump", "positive": ["Space"]},
        {"name": "fire", "positive": ["MouseLeft"]}
    ])
}

fn apply(settings: &mut Value, keys: &[String], action: &str, value: &Value) -> PluginResult<()> {
    let text = || {
        value
            .as_str()
            .ok_or_else(|| PluginError::invalid("expected text"))
    };
    let float = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    let parts: Vec<&str> = action.split('/').collect();
    if !settings["input"].is_array() {
        settings["input"] = json!([]);
    }
    let len = settings["input"].as_array().map_or(0, Vec::len);
    match parts.as_slice() {
        ["product_name"] => settings["product_name"] = json!(text()?.trim()),
        ["width"] => {
            settings["window"]["width"] = json!(float()?.round().clamp(320.0, 7680.0) as u32)
        }
        ["height"] => {
            settings["window"]["height"] = json!(float()?.round().clamp(240.0, 4320.0) as u32)
        }
        ["fullscreen"] => {
            settings["window"]["fullscreen"] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?)
        }
        ["reset_input"] => settings["input"] = default_input(),
        ["add_action"] => {
            let used: Vec<String> = settings["input"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|action| action["name"].as_str().map(str::to_owned))
                .collect();
            let name = (1..)
                .map(|n| format!("action_{n}"))
                .find(|name| !used.contains(name))
                .unwrap_or_default();
            let key = ["E", "F", "Q", "1", "2", "3"]
                .into_iter()
                .find(|key| !settings.to_string().contains(&format!("\"{key}\"")))
                .unwrap_or("E");
            settings["input"]
                .as_array_mut()
                .ok_or_else(|| PluginError::invalid("bad input list"))?
                .push(json!({"name": name, "positive": [key]}));
        }
        ["remove", i] => {
            let i = index(i, len)?;
            settings["input"]
                .as_array_mut()
                .ok_or_else(|| PluginError::invalid("bad input list"))?
                .remove(i);
        }
        ["name", i] => {
            let i = index(i, len)?;
            let name = action_name(text()?);
            if name.is_empty() {
                return Err(PluginError::invalid(
                    "имя действия: латинские буквы, цифры и _",
                ));
            }
            settings["input"][i]["name"] = json!(name);
        }
        ["kind", i] => {
            let i = index(i, len)?;
            let action = &mut settings["input"][i];
            match text()? {
                "Ось" if strings(&action["negative"]).is_empty() => {
                    // The first free key among the usual opposites.
                    let positive = strings(&action["positive"]);
                    let key = ["Q", "Left", "Down", "Z"]
                        .into_iter()
                        .find(|key| !positive.iter().any(|bound| bound == key))
                        .unwrap_or("Q");
                    action["negative"] = json!([key]);
                }
                "Кнопка" => {
                    let mut positive = strings(&action["positive"]);
                    if positive.is_empty() {
                        positive = strings(&action["negative"]);
                    }
                    action["positive"] = json!(positive);
                    action["negative"] = json!([]);
                }
                "Ось" => {}
                other => return Err(PluginError::invalid(format!("unknown kind {other}"))),
            }
        }
        ["key", i, which, k] => {
            let i = index(i, len)?;
            let which = side(which)?;
            let mut bound = strings(&settings["input"][i][which]);
            let k: usize = k
                .parse()
                .ok()
                .filter(|k| *k < bound.len())
                .ok_or_else(|| PluginError::invalid("no such key"))?;
            let key = text()?;
            if key == REMOVE {
                bound.remove(k);
            } else if keys.iter().any(|known| known == key) {
                bound[k] = key.to_owned();
            } else {
                return Err(PluginError::invalid(format!("unknown key {key}")));
            }
            settings["input"][i][which] = json!(bound);
        }
        ["add_key", i, which] => {
            let i = index(i, len)?;
            let which = side(which)?;
            let key = text()?;
            if key == ADD {
                return Ok(());
            }
            if !keys.iter().any(|known| known == key) {
                return Err(PluginError::invalid(format!("unknown key {key}")));
            }
            let mut bound = strings(&settings["input"][i][which]);
            if !bound.iter().any(|existing| existing == key) {
                bound.push(key.to_owned());
            }
            settings["input"][i][which] = json!(bound);
        }
        _ => return Err(PluginError::invalid(format!("unknown action {action}"))),
    }
    Ok(())
}

impl SettingsWindow {
    fn event(&mut self, event: UiEvent) -> PluginResult {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let context = host::call(CONTEXT, json!({}))?;
        let mut settings = context["settings"].clone();
        apply(&mut settings, &keys(&context), &event.action, &event.value)?;
        if settings == context["settings"] {
            return Ok(Value::Null);
        }
        host::call(
            "project_session.set_project_settings",
            json!({ "settings": settings }),
        )
        .map(|_| Value::Null)
    }
}

impl Plugin for SettingsWindow {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Настройки проекта", CONTEXT)
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(panel(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => self.event(parse(input)?),
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(SettingsWindow);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "settings": {
                "version": 1, "product_name": "Game",
                "window": {"width": 1280, "height": 720, "fullscreen": false},
                "input": default_input()
            },
            "keys": ["A", "D", "E", "Q", "W", "S", "Left", "Right", "Up", "Down", "Space", "MouseLeft", "Shift"],
            "playing": false,
            "error": null
        })
    }

    #[test]
    fn shows_player_and_input_sections() {
        let mut plugin = SettingsWindow;
        let panel = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context()}))
            .unwrap();
        let text = panel.to_string();
        for needle in [
            "product_name",
            "key/0/negative/1",
            "add_key/2/positive",
            "remove/3",
            "add_action",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(plugin
            .invoke("ui_panel", json!({"panel": "other", "context": context()}))
            .is_err());
    }

    #[test]
    fn edits_write_whole_settings() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        let current = Rc::new(RefCell::new(context()));
        let state = current.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input.clone()));
            if name == "project_session.set_project_settings" {
                state.borrow_mut()["settings"] = input["settings"].clone();
                return Ok(Value::Null);
            }
            Ok(state.borrow().clone())
        });
        let mut plugin = SettingsWindow;
        let send = |plugin: &mut SettingsWindow, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        send(&mut plugin, "product_name", json!("  Orb Run ")).unwrap();
        send(&mut plugin, "add_key/2/positive", json!("Shift")).unwrap();
        send(&mut plugin, "key/0/negative/1", json!(REMOVE)).unwrap();
        send(&mut plugin, "add_action", Value::Null).unwrap();
        send(&mut plugin, "name/4", json!("Use Item")).unwrap();
        send(&mut plugin, "kind/4", json!("Ось")).unwrap();
        send(&mut plugin, "width", json!(100.0)).unwrap();
        send(&mut plugin, "add_key/1/positive", json!(ADD)).unwrap();
        assert!(send(&mut plugin, "add_key/1/positive", json!("Escape")).is_err());
        assert!(send(&mut plugin, "name/9", json!("x")).is_err());
        let settings = current.borrow()["settings"].clone();
        assert_eq!(settings["product_name"], "Orb Run");
        assert_eq!(settings["input"][2]["positive"], json!(["Space", "Shift"]));
        assert_eq!(settings["input"][0]["negative"], json!(["A"]));
        assert_eq!(settings["input"][4]["name"], "use_item");
        assert_eq!(settings["input"][4]["positive"], json!(["E"]));
        assert_eq!(settings["input"][4]["negative"], json!(["Q"]));
        assert_eq!(settings["window"]["width"], 320);
        let writes = calls
            .borrow()
            .iter()
            .filter(|(name, _)| name == "project_session.set_project_settings")
            .count();
        assert_eq!(writes, 7, "the no-op selection writes nothing");
        send(&mut plugin, "reset_input", Value::Null).unwrap();
        assert_eq!(current.borrow()["settings"]["input"], default_input());
        mock::clear();
    }
}
