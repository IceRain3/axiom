//! The Build Settings window (Unity's File → Build Settings, simplified;
//! its own OS window, opened from Файл → Настройки Build): the player —
//! product name and window — development build, sound and run-after
//! options stored in ProjectSettings.json, Build / Build and Run, progress
//! and the last result. Builds run in the host's background builder.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "build";
const CONTEXT: &str = "project_session.build_status";
const OPTIONS: [(&str, &str); 3] = [
    ("development", "Отладочная сборка"),
    ("sound", "Звук"),
    ("run_after", "Запуск после"),
];

#[derive(Default)]
struct BuildSettings;

fn panel(context: &Value) -> Ui {
    if context.is_null() {
        return Ui::hint("Нет данных сборки.");
    }
    let settings = &context["settings"];
    let building = context["building"].as_bool().unwrap_or(false);
    let available = context["available"].as_bool().unwrap_or(false);
    let window = &context["window"];
    let mut rows = vec![
        Ui::heading("Игрок"),
        Ui::property(
            "Название",
            [Ui::text_input(
                "",
                context["product_name"].as_str().unwrap_or("Game"),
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
        Ui::property(
            "Разрешить сеть",
            [Ui::checkbox(
                "",
                context["network"]["enabled"].as_bool().unwrap_or(false),
                "network",
            )],
        ),
        Ui::property(
            "Память скриптов, МБ",
            [Ui::number(
                "",
                context["script_memory_mb"].as_f64().unwrap_or(512.0),
                16.0,
                "script_memory_mb",
            )],
        ),
        Ui::property(
            "Операций за вызов, млн",
            [Ui::number(
                "",
                context["script_operations"].as_f64().unwrap_or(1e7) / 1e6,
                1.0,
                "script_operations",
            )],
        ),
        Ui::property(
            "Звуков сразу",
            [Ui::number(
                "",
                context["audio_voices"].as_f64().unwrap_or(32.0),
                1.0,
                "audio_voices",
            )],
        ),
        volume(context, "master", "Громкость: всё"),
        volume(context, "sounds", "Громкость: звуки"),
        volume(context, "music", "Громкость: музыка"),
        volume(context, "voice", "Громкость: голос"),
        Ui::hint("Громкость групп — с чего начинает игра; игрок меняет её скриптом: ctx.master_volume и ctx.set_group_volume. Группа источника звука — в его секции."),
        Ui::hint("Операций за вызов — после скольких скрипт считается зависшим и выключается, от 0,1 до 1000 миллионов. Звуков сразу — от 1 до 256; лишний занимает место того, который кончится первым."),
        Ui::hint("Память скриптов — сколько занимают их списки и меши вместе, от 64 до 8192. Что не поместилось, пропускается с ошибкой в консоли."),
        Ui::hint("Название — заголовок окна и имя файла собранной игры. Сеть нужна скриптам, которые соединяют игроков: ctx.net_host и ctx.net_connect."),
        Ui::heading("Сборка"),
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
    let folders = settings["folders"].as_array().into_iter().flatten();
    let folders: Vec<&str> = folders.filter_map(Value::as_str).collect();
    rows.push(Ui::property(
        "Папки в сборку",
        [Ui::text_input("", folders.join(", "), "folders")],
    ));
    rows.push(Ui::hint("Папки, которые попадут в игру целиком, через запятую: Weapons, Data/Maps. Нужны, когда скрипт складывает путь к файлу из частей. Файлы, названные в скриптах целиком, попадают в сборку сами."));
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
                    Ui::text_area("", error.unwrap_or("неизвестная ошибка"), 8, true, "log")
                        .read_only(),
                );
            }
        }
    }
    rows.push(Ui::hint(
        "Управление — в «Файл › Настройки ввода». Отладочная сборка \
         собирается быстрее, но игра работает медленнее. «Запуск после» — запустить игру, \
         когда сборка готова. Первая сборка может занять несколько минут; \
         готовые игры лежат в папке builds движка.",
    ));
    Ui::column(rows)
}

/// Apply an edit to the whole Project Settings and write them back.
fn edit_settings(edit: impl FnOnce(&mut Value) -> PluginResult<()>) -> PluginResult<()> {
    let current = host::call("project_session.project_settings", json!({}))?;
    if current["playing"].as_bool().unwrap_or(false) {
        return Err(PluginError::invalid("stop Play to change build settings"));
    }
    let mut settings = current["settings"].clone();
    if !settings.is_object() {
        return Err(PluginError::invalid("no project settings"));
    }
    edit(&mut settings)?;
    if settings == current["settings"] {
        return Ok(());
    }
    host::call(
        "project_session.set_project_settings",
        json!({ "settings": settings }),
    )?;
    Ok(())
}

/// The player's product name and window.
fn player_edit(settings: &mut Value, action: &str, value: &Value) -> PluginResult<()> {
    let float = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    match action {
        "product_name" => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected text"))?
                .trim();
            if name.is_empty() {
                return Err(PluginError::invalid("введите название игры"));
            }
            settings["product_name"] = json!(name);
        }
        "width" => {
            settings["window"]["width"] = json!(float()?.round().clamp(320.0, 7680.0) as u32)
        }
        "height" => {
            settings["window"]["height"] = json!(float()?.round().clamp(240.0, 4320.0) as u32)
        }
        "fullscreen" => {
            settings["window"]["fullscreen"] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?)
        }
        "script_memory_mb" => {
            settings["script_memory_mb"] = json!(float()?.round().clamp(64.0, 8192.0) as u32)
        }
        "script_operations" => {
            settings["script_operations"] = json!((float()? * 1e6).round().clamp(1e5, 1e9) as u32)
        }
        "audio_voices" => {
            settings["audio_voices"] = json!(float()?.round().clamp(1.0, 256.0) as u32)
        }
        "network" => {
            settings["network"]["enabled"] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?)
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(())
}

const GROUPS: &[&str] = &["master", "sounds", "music", "voice"];

fn volume(context: &Value, group: &str, label: &str) -> Ui {
    let volume = context["sound_volumes"][group].as_f64().unwrap_or(1.0);
    let action = format!("volume/{group}");
    Ui::property(label, [Ui::slider("", volume, 0.0, 1.0, &action)])
}

impl Plugin for BuildSettings {
    fn describe() -> Description {
        Description::new()
            .window_with_context(PANEL, "Build Settings", CONTEXT)
            .menu(MenuEntry::opens("Файл", "Настройки сборки", PANEL).order(20))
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
                let player = [
                    "product_name",
                    "width",
                    "height",
                    "fullscreen",
                    "network",
                    "script_memory_mb",
                    "script_operations",
                    "audio_voices",
                ];
                match event.action.split_once('/') {
                    Some(("option", key)) if OPTIONS.iter().any(|(known, _)| *known == key) => {
                        let value = event
                            .value
                            .as_bool()
                            .ok_or_else(|| PluginError::invalid("expected a checkbox value"))?;
                        edit_settings(|settings| {
                            settings["build"][key] = json!(value);
                            Ok(())
                        })?;
                    }
                    Some(("volume", group)) if GROUPS.contains(&group) => {
                        let volume = event.value.as_f64().filter(|volume| volume.is_finite());
                        let volume =
                            volume.ok_or_else(|| PluginError::invalid("expected a number"))?;
                        edit_settings(|settings| {
                            if settings["sound_volumes"].is_null() {
                                settings["sound_volumes"] = json!({});
                            }
                            settings["sound_volumes"][group] = json!(volume.clamp(0.0, 1.0));
                            Ok(())
                        })?;
                    }
                    None if player.contains(&event.action.as_str()) => {
                        edit_settings(|settings| {
                            player_edit(settings, &event.action, &event.value)
                        })?;
                    }
                    None if event.action == "folders" => {
                        let text = event.value.as_str();
                        let text =
                            text.ok_or_else(|| PluginError::invalid("folders expect a text"))?;
                        let folders: Vec<String> = text
                            .split(',')
                            .map(|folder| folder.trim().replace('\\', "/"))
                            .map(|folder| folder.trim_matches('/').to_owned())
                            .filter(|folder| !folder.is_empty())
                            .collect();
                        edit_settings(|settings| {
                            settings["build"]["folders"] = json!(folders);
                            Ok(())
                        })?;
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
            "product_name": "Orb Run", "window": {"width": 1280, "height": 720, "fullscreen": false},
            "building": false, "seconds": null,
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
            "product_name",
            "fullscreen",
            "Разрешить сеть",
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
            ("product_name", json!("  Orb Run 2 ")),
            ("width", json!(100.0)),
            ("network", json!(true)),
            ("script_memory_mb", json!(9999.0)),
            ("script_operations", json!(25.0)),
            ("audio_voices", json!(300.0)),
            ("build_run", Value::Null),
            ("open_folder", Value::Null),
        ] {
            plugin.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(plugin
            .invoke("ui_event", event("option/shell", json!(true)))
            .is_err());
        plugin
            .invoke("ui_event", event("volume/music", json!(7)))
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event("folders", json!(" Weapons/, ,Data\\Maps")),
            )
            .unwrap();
        for (action, value) in [("volume/other", json!(1)), ("volume/music", json!("x"))] {
            assert!(plugin.invoke("ui_event", event(action, value)).is_err());
        }
        assert!(plugin
            .invoke("ui_event", event("product_name", json!("  ")))
            .is_err());
        let sent = sent.borrow();
        assert_eq!(sent[1].1["settings"]["build"]["development"], true);
        assert_eq!(sent[3].1["settings"]["product_name"], "Orb Run 2");
        assert_eq!(sent[5].1["settings"]["window"]["width"], 320);
        assert_eq!(sent[7].1["settings"]["network"]["enabled"], true);
        assert_eq!(sent[9].1["settings"]["script_memory_mb"], 8192);
        assert_eq!(sent[11].1["settings"]["script_operations"], 25_000_000);
        assert_eq!(sent[13].1["settings"]["audio_voices"], 256);
        assert_eq!(
            sent[14],
            ("project_session.build".into(), json!({"run": true}))
        );
        assert_eq!(sent[15].0, "project_session.open_build_folder");
        assert_eq!(sent[17].1["settings"]["sound_volumes"]["music"], 1.0);
        assert_eq!(
            sent[19].1["settings"]["build"]["folders"],
            json!(["Weapons", "Data/Maps"])
        );
        let description = BuildSettings::describe();
        assert!(description.panels[0].window);
        assert_eq!(description.menus[0].opens.as_deref(), Some(PANEL));
        mock::clear();
    }
}
