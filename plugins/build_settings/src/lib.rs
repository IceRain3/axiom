//! The Build Settings window (Unity's File → Build Settings, simplified):
//! development build, sound and run-after options stored in
//! ProjectSettings.json, Build / Build and Run, progress and the last
//! result. Builds run in the host's background builder.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "build";
const CONTEXT: &str = "project_session.build_status";
const OPTIONS: [(&str, &str); 3] = [
    ("development", "Dev-сборка"),
    ("sound", "Звук"),
    ("run_after", "Запуск после"),
];

#[derive(Default)]
struct BuildSettings;

/// The last lines of a long build log.
fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

fn panel(context: &Value) -> Ui {
    if context.is_null() {
        return Ui::hint("Нет данных сборки.");
    }
    let settings = &context["settings"];
    let building = context["building"].as_bool().unwrap_or(false);
    let available = context["available"].as_bool().unwrap_or(false);
    let mut rows = vec![
        Ui::heading("Сборка игры"),
        Ui::property(
            "Игра",
            [Ui::label(
                context["product_name"]
                    .as_str()
                    .unwrap_or("Game")
                    .to_owned(),
            )],
        ),
    ];
    for (key, label) in OPTIONS {
        rows.push(Ui::property(
            label,
            [Ui::checkbox(
                "",
                settings[key].as_bool().unwrap_or(key == "sound"),
                &format!("option/{key}"),
            )],
        ));
    }
    rows.push(Ui::row([
        Ui::button("Собрать", "build").disabled(building || !available),
        Ui::button("Собрать и запустить", "build_run").disabled(building || !available),
    ]));
    if !available {
        rows.push(Ui::hint("Сборщик не установлен в этом редакторе."));
    }
    if building {
        let seconds = context["seconds"].as_f64().unwrap_or(0.0);
        rows.push(Ui::label(format!("Идёт сборка… {seconds:.0} с")));
    } else if let Some(last) = context.get("last").filter(|last| last.is_object()) {
        let seconds = last["seconds"].as_f64().unwrap_or(0.0);
        match (last["path"].as_str(), last["error"].as_str()) {
            (Some(path), error) => {
                let launched = if last["launched"].as_bool().unwrap_or(false) {
                    ", игра запущена"
                } else {
                    ""
                };
                rows.push(Ui::label(format!("Готово за {seconds:.0} с{launched}")));
                rows.push(Ui::label(path.to_owned()));
                if let Some(error) = error {
                    rows.push(Ui::hint(error.to_owned()));
                }
                rows.push(Ui::button("Открыть папку сборки", "open_folder"));
            }
            (None, error) => {
                rows.push(Ui::label(format!("Ошибка сборки ({seconds:.0} с):")));
                rows.push(
                    Ui::text_area(
                        "",
                        tail(error.unwrap_or("неизвестная ошибка"), 12),
                        8,
                        true,
                        "log",
                    )
                    .read_only(),
                );
            }
        }
    }
    rows.push(Ui::hint(
        "Название, окно и управление — в «Настройки проекта». Dev-сборка (Development Build) \
         собирается быстрее, но игра работает медленнее. «Запуск после» — запустить игру, \
         когда сборка готова. Первая сборка может занять несколько минут; \
         готовые игры лежат в папке builds движка.",
    ));
    Ui::column(rows)
}

impl Plugin for BuildSettings {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Сборка", CONTEXT)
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
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                match event.action.split_once('/') {
                    Some(("option", key)) if OPTIONS.iter().any(|(known, _)| *known == key) => {
                        let value = event
                            .value
                            .as_bool()
                            .ok_or_else(|| PluginError::invalid("expected a checkbox value"))?;
                        let current = host::call("project_session.project_settings", json!({}))?;
                        if current["playing"].as_bool().unwrap_or(false) {
                            return Err(PluginError::invalid("stop Play to change build settings"));
                        }
                        let mut settings = current["settings"].clone();
                        if !settings.is_object() {
                            return Err(PluginError::invalid("no project settings"));
                        }
                        settings["build"][key] = json!(value);
                        host::call(
                            "project_session.set_project_settings",
                            json!({ "settings": settings }),
                        )?;
                    }
                    None if event.action == "build" || event.action == "build_run" => {
                        host::call(
                            "project_session.build",
                            json!({ "run": event.action == "build_run" }),
                        )?;
                    }
                    None if event.action == "open_folder" => {
                        host::call("project_session.open_build_folder", json!({}))?;
                    }
                    None if event.action == "log" => {}
                    _ => {
                        return Err(PluginError::invalid(format!(
                            "unknown action {}",
                            event.action
                        )))
                    }
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(BuildSettings);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({"settings": {"development": false, "sound": true, "run_after": false},
            "product_name": "Orb Run", "building": false, "seconds": null,
            "last": {"ok": false, "path": null, "error": "player build failed\nline 1\nerror[E0]: boom",
                "seconds": 42.0, "launched": false},
            "available": true})
    }

    #[test]
    fn renders_options_progress_and_results() {
        let text = serde_json::to_string(&panel(&context())).unwrap();
        for part in [
            "Orb Run",
            "option/development",
            "build_run",
            "Ошибка сборки (42 с)",
            "boom",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let mut running = context();
        running["building"] = json!(true);
        running["seconds"] = json!(7.4);
        let text = serde_json::to_string(&panel(&running)).unwrap();
        assert!(text.contains("Идёт сборка… 7 с") && text.contains("\"disabled\":true"));
        let mut done = context();
        done["last"] = json!({"ok": true, "path": "/x/builds/game-1/Orb Run", "error": null,
            "seconds": 3.0, "launched": true});
        let text = serde_json::to_string(&panel(&done)).unwrap();
        assert!(text.contains("игра запущена") && text.contains("open_folder"));
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
    }

    #[test]
    fn options_and_buttons_call_the_host() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.project_settings" {
                json!({"settings": {"version": 1, "product_name": "Orb Run", "window": {},
                    "input": []}, "keys": [], "playing": false, "error": null})
            } else {
                Value::Null
            })
        });
        let mut plugin = BuildSettings;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        for (action, value) in [
            ("option/development", json!(true)),
            ("build_run", Value::Null),
            ("open_folder", Value::Null),
        ] {
            plugin.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(plugin
            .invoke("ui_event", event("option/shell", json!(true)))
            .is_err());
        let sent = sent.borrow();
        assert_eq!(sent[1].1["settings"]["build"]["development"], true);
        assert_eq!(
            sent[2],
            ("project_session.build".into(), json!({"run": true}))
        );
        assert_eq!(sent[3].0, "project_session.open_build_folder");
        mock::clear();
    }
}
