//! A WASM provider of the Inspector's `audio_section` role: the Audio
//! Source of the selected object (Unity's AudioSource). Clip, ▶ preview,
//! volume, pitch, loop, play on start and 3D sound, edited through
//! `project_session.set_audio`. Scripts play the sound with
//! `ctx.play_sound = true`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const NO_CLIP: &str = "— нет —";

#[derive(Default)]
struct AudioSection;

fn number(value: &Value, key: &str, fallback: f64) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(fallback)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Groups every project has; scripts may name others.
const GROUPS: &[(&str, &str)] = &[("sounds", "Звуки"), ("music", "Музыка"), ("voice", "Голос")];

fn group_label(group: &str) -> &str {
    let known = GROUPS.iter().find(|(name, _)| *name == group);
    known.map_or(group, |(_, label)| label)
}

fn groups(source: &Value) -> Vec<String> {
    let mut labels: Vec<String> = GROUPS.iter().map(|(_, label)| label.to_string()).collect();
    let own = group_label(source["group"].as_str().unwrap_or("sounds")).to_owned();
    if !labels.contains(&own) {
        labels.push(own);
    }
    labels
}

fn section(context: &Value) -> Ui {
    let (Some(source), Some(id)) = (
        context.get("source").filter(|source| source.is_object()),
        context.get("id").and_then(Value::as_u64),
    ) else {
        return Ui::column([]);
    };
    let action = |field: &str| format!("{field}/{id}");
    let clip = source["clip"].as_str();
    let mut options = vec![NO_CLIP.to_owned()];
    options.extend(
        context["clips"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(256)
            .map(str::to_owned),
    );
    if let Some(clip) = clip {
        if !options.iter().any(|option| option == clip) {
            options.push(clip.to_owned());
        }
    }
    let previewing = flag(context, "previewing");
    let spatial = flag(source, "spatial");
    let mut rows = vec![Ui::property(
        "Клип",
        [Ui::select(
            "",
            clip.unwrap_or(NO_CLIP),
            options,
            &action("clip"),
        )],
    )];
    if clip.is_some() {
        rows.push(Ui::property(
            "Прослушать",
            [if previewing {
                Ui::button("■ Стоп", &action("stop")).selected(true)
            } else {
                Ui::button("▶ Играть", &action("preview"))
            }],
        ));
    }
    rows.extend([
        Ui::property(
            "Громкость",
            [Ui::slider(
                "",
                number(source, "volume", 1.0),
                0.0,
                1.0,
                &action("volume"),
            )],
        ),
        Ui::property(
            "Высота тона",
            [Ui::slider(
                "",
                number(source, "pitch", 1.0),
                0.1,
                3.0,
                &action("pitch"),
            )],
        ),
        Ui::property(
            "Повтор",
            [Ui::checkbox("", flag(source, "loop"), &action("loop"))],
        ),
        Ui::property(
            "При запуске",
            [Ui::checkbox(
                "",
                flag(source, "play_on_start"),
                &action("play_on_start"),
            )],
        ),
        Ui::property(
            "Группа",
            [Ui::select(
                "",
                group_label(source["group"].as_str().unwrap_or("sounds")),
                groups(source),
                &action("group"),
            )],
        ),
        Ui::property("3D-звук", [Ui::checkbox("", spatial, &action("spatial"))]),
    ]);
    if spatial {
        rows.push(Ui::property(
            "Дальность",
            [Ui::slider(
                "",
                number(source, "range", 20.0),
                1.0,
                200.0,
                &action("range"),
            )],
        ));
    }
    rows.push(Ui::hint(if clip.is_none() {
        "Выберите клип или перетащите wav/ogg/mp3/flac из окна «Проект» на объект."
    } else if spatial {
        "3D: тише с расстоянием до камеры; голубые круги в сцене — дальность. \
         В скрипте: ctx.play_sound = true / ctx.stop_sound = true."
    } else {
        "2D: слышно одинаково везде (музыка, интерфейс). \
         В скрипте: ctx.play_sound = true / ctx.stop_sound = true."
    }));
    Ui::component(
        &format!("audio/{id}"),
        "Audio Source",
        "speaker",
        [MenuItem::new("Удалить компонент", &action("remove"), false)],
        rows,
    )
}

fn apply(settings: &mut Value, field: &str, value: &Value) -> PluginResult<()> {
    let as_number = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid(format!("{field} expects a number")))
    };
    let as_flag = || {
        value
            .as_bool()
            .ok_or_else(|| PluginError::invalid(format!("{field} expects a boolean")))
    };
    match field {
        "clip" => {
            let clip = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("clip expects a path"))?;
            settings["clip"] = if clip == NO_CLIP {
                Value::Null
            } else {
                json!(clip)
            };
        }
        "volume" | "pitch" | "range" => settings[field] = json!(as_number()?),
        "group" => {
            let label = value.as_str().filter(|label| !label.trim().is_empty());
            let label = label.ok_or_else(|| PluginError::invalid("group expects a name"))?;
            let known = GROUPS.iter().find(|(_, known)| *known == label);
            settings["group"] = json!(known.map_or(label, |(name, _)| name));
        }
        "loop" | "play_on_start" | "spatial" => settings[field] = json!(as_flag()?),
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(())
}

impl Plugin for AudioSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Звук (WASM)")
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
                let (field, id) = event
                    .action
                    .split_once('/')
                    .ok_or_else(|| PluginError::invalid("unknown action"))?;
                let id: u64 = id
                    .parse()
                    .map_err(|_| PluginError::invalid("bad object id"))?;
                let call = |command: &str, input: Value| {
                    host::call(&format!("project_session.{command}"), input).map(|_| Value::Null)
                };
                match field {
                    "preview" => return call("preview_audio", json!({ "id": id })),
                    "stop" => return call("preview_audio", json!({ "id": null })),
                    _ => {}
                }
                let primary = host::call("project_session.audio", json!({ "id": id }))?;
                for id in targets(&primary, id) {
                    if field == "remove" {
                        call("remove_audio", json!({ "id": id }))?;
                        continue;
                    }
                    let context = host::call("project_session.audio", json!({ "id": id }))?;
                    let mut settings = context
                        .get("source")
                        .filter(|source| source.is_object())
                        .cloned()
                        .ok_or_else(|| PluginError::invalid("the object has no audio source"))?;
                    apply(&mut settings, field, &event.value)?;
                    call("set_audio", json!({"id": id, "settings": settings}))?;
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
        }
    }
}

/// The object and, when it is part of a multi-selection, every selected
/// object (from a context's `selection`): edits apply to all of them.
fn targets(context: &Value, id: u64) -> Vec<u64> {
    let selection: Vec<u64> = context["selection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    if selection.contains(&id) {
        selection
    } else {
        vec![id]
    }
}

axiom_plugin!(AudioSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "id": 4,
            "source": {"clip": "Audio/chime.ogg", "volume": 1.0, "pitch": 1.0, "loop": false,
                "play_on_start": true, "spatial": true, "range": 20.0},
            "clips": ["Audio/chime.ogg", "Audio/wind.ogg"],
            "previewing": false,
            "playing": false
        })
    }

    fn text(ui: &Ui) -> String {
        serde_json::to_string(ui).unwrap()
    }

    #[test]
    fn renders_the_source_and_nothing_without_one() {
        let ui = text(&section(&context()));
        for part in [
            "Audio Source",
            "preview/4",
            "range/4",
            "Audio/wind.ogg",
            NO_CLIP,
        ] {
            assert!(ui.contains(part), "{part}");
        }
        let mut flat = context();
        flat["source"]["spatial"] = json!(false);
        flat["previewing"] = json!(true);
        let ui = text(&section(&flat));
        assert!(!ui.contains("range/4") && ui.contains("stop/4"));
        assert_eq!(section(&json!({"id": 4, "source": null})), Ui::column([]));
    }

    #[test]
    fn edits_preview_and_remove_go_through_commands() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == "project_session.audio" {
                return Ok(context());
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = AudioSection;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        for (action, value) in [
            ("volume/4", json!(0.5)),
            ("clip/4", json!(NO_CLIP)),
            ("loop/4", json!(true)),
            ("preview/4", Value::Null),
            ("stop/4", Value::Null),
            ("remove/4", Value::Null),
        ] {
            plugin.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(plugin
            .invoke("ui_event", event("volume/4", json!("x")))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("nope/4", json!(1)))
            .is_err());
        let sent = sent.borrow();
        assert_eq!(sent[0].1["settings"]["volume"], 0.5);
        assert_eq!(sent[1].1["settings"]["clip"], Value::Null);
        assert_eq!(sent[2].1["settings"]["loop"], true);
        assert_eq!(
            sent[3],
            ("project_session.preview_audio".into(), json!({"id": 4}))
        );
        assert_eq!(sent[4].1, json!({"id": null}));
        assert_eq!(
            sent[5],
            ("project_session.remove_audio".into(), json!({"id": 4}))
        );
        mock::clear();
    }
}
