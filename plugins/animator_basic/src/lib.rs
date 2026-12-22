//! A WASM provider of the Inspector's `animator_section` role: the
//! Animator of the selected object (Unity's Animator, simplified). Lists
//! the clips with a Scene-view preview, picks the clip played on start and
//! edits speed, looping and play on start through
//! `project_session.set_animator`. Scripts switch clips with
//! `ctx.play_animation = "Name"`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const ADD: &str = "— добавить клип —";

#[derive(Default)]
struct AnimatorSection;

fn clip_label(clip: &Value) -> String {
    let path = clip["path"].as_str().unwrap_or_default();
    match clip["name"].as_str() {
        Some(name) if clip["missing"].as_u64().unwrap_or(0) > 0 => format!("⚠ {name}"),
        Some(name) => name.to_owned(),
        None => format!(
            "⚠ {}: {}",
            path.rsplit('/').next().unwrap_or(path),
            clip["error"].as_str().unwrap_or("не читается")
        ),
    }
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
    let action = |field: &str| format!("{field}/{id}");
    let start = settings["clip"].as_u64().unwrap_or(0);
    let preview = context["preview"].as_u64();
    let playing = context["playing"].as_bool().unwrap_or(false);
    let clips: Vec<&Value> = context["clips"].as_array().into_iter().flatten().collect();
    let mut rows = Vec::new();
    if clips.is_empty() {
        rows.push(Ui::hint(
            "Нет клипов. Добавьте .aanim из папки модели (их создаёт импорт glTF).",
        ));
    }
    for (index, clip) in clips.iter().enumerate() {
        let index = index as u64;
        let previewing = preview == Some(index);
        rows.push(Ui::property(
            clip_label(clip),
            [Ui::row([
                Ui::button(
                    if previewing { "■" } else { "▶" },
                    &format!("{}/{index}", action("preview")),
                )
                .selected(previewing)
                .disabled(playing || clip["name"].is_null())
                .with_hint(format!(
                    "Показать клип в окне сцены ({:.1} с)",
                    clip["duration"].as_f64().unwrap_or_default()
                )),
                Ui::button("Старт", &format!("{}/{index}", action("start")))
                    .selected(index == start)
                    .with_hint("Этот клип играет при запуске игры"),
                Ui::button("×", &format!("{}/{index}", action("remove_clip")))
                    .with_hint("Убрать клип из аниматора"),
            ])],
        ));
    }
    let retargeted: Vec<String> = clips
        .iter()
        .filter(|clip| clip["retargeted"].as_bool().unwrap_or(false))
        .filter_map(|clip| clip["name"].as_str().map(|name| format!("«{name}»")))
        .collect();
    if !retargeted.is_empty() {
        rows.push(Ui::hint(format!(
            "Клип другой модели, перенесён на эту: {}",
            retargeted.join(", ")
        )));
    }
    if clips
        .iter()
        .any(|clip| clip["missing"].as_u64().unwrap_or(0) > 0)
    {
        rows.push(Ui::hint(
            "⚠ — часть костей клипа не найдена в этой модели; они не двигаются.",
        ));
    }
    let used: Vec<&str> = clips
        .iter()
        .filter_map(|clip| clip["path"].as_str())
        .collect();
    let available: Vec<String> = context["available"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| !used.contains(path))
        .map(str::to_owned)
        .collect();
    if !available.is_empty() {
        rows.push(Ui::property(
            "Клип",
            [Ui::select(
                "",
                ADD,
                std::iter::once(ADD.to_owned()).chain(available),
                &action("add_clip"),
            )],
        ));
    }
    rows.extend([
        Ui::property(
            "Скорость",
            [Ui::slider(
                "",
                settings["speed"].as_f64().unwrap_or(1.0),
                -3.0,
                3.0,
                &action("speed"),
            )],
        ),
        Ui::property(
            "Повтор",
            [Ui::checkbox(
                "",
                settings["looping"].as_bool().unwrap_or(true),
                &action("looping"),
            )],
        ),
        Ui::property(
            "При запуске",
            [Ui::checkbox(
                "",
                settings["play_on_start"].as_bool().unwrap_or(true),
                &action("play_on_start"),
            )],
        ),
        Ui::hint(if playing {
            "Идёт игра: аниматоры играют сами."
        } else {
            "Клипы двигают дочерние объекты по именам (Armature/Hips/…). ▶ показывает клип в окне \
             сцены; в игре играет клип «Старт». В скрипте: ctx.play_animation(\"Run\", 0.2) — \
             перейти к клипу за 0.2 с; ctx.stop_animation = true."
        }),
    ]);
    Ui::component(
        &format!("animator/{id}"),
        "Animator",
        "animator",
        [MenuItem::new("Удалить компонент", &action("remove"), false)],
        rows,
    )
}

/// Apply one edit to settings; returns false when nothing changes.
fn apply(
    settings: &mut Value,
    field: &str,
    index: Option<usize>,
    value: &Value,
) -> PluginResult<bool> {
    let clips = settings["clips"].as_array().cloned().unwrap_or_default();
    let index = || {
        index
            .filter(|index| *index < clips.len())
            .ok_or_else(|| PluginError::invalid("unknown clip"))
    };
    match field {
        "speed" => {
            let speed = value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| PluginError::invalid("speed expects a number"))?;
            settings["speed"] = json!(speed.clamp(-10.0, 10.0));
        }
        "looping" | "play_on_start" => {
            settings[field] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid(format!("{field} expects a boolean")))?);
        }
        "start" => settings["clip"] = json!(index()?),
        "remove_clip" => {
            let index = index()?;
            let mut clips = clips;
            clips.remove(index);
            let start = settings["clip"].as_u64().unwrap_or(0) as usize;
            let start = if start > index { start - 1 } else { start };
            settings["clip"] = json!(start.min(clips.len().saturating_sub(1)));
            settings["clips"] = Value::Array(clips);
        }
        "add_clip" => {
            let path = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("add_clip expects a path"))?;
            if path == ADD || clips.iter().any(|clip| clip == path) {
                return Ok(false);
            }
            let mut clips = clips;
            clips.push(json!(path));
            settings["clips"] = Value::Array(clips);
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(true)
}

impl Plugin for AnimatorSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Аниматор (WASM)")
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
                let mut parts = event.action.split('/');
                let (Some(field), Some(id)) = (parts.next(), parts.next()) else {
                    return Err(PluginError::invalid("unknown action"));
                };
                let id: u64 = id
                    .parse()
                    .map_err(|_| PluginError::invalid("bad object id"))?;
                let index = match parts.next() {
                    Some(index) => Some(
                        index
                            .parse::<usize>()
                            .map_err(|_| PluginError::invalid("bad clip index"))?,
                    ),
                    None => None,
                };
                let call = |command: &str, input: Value| {
                    host::call(&format!("project_session.{command}"), input).map(|_| Value::Null)
                };
                let primary = host::call("project_session.animator", json!({ "id": id }))?;
                match field {
                    "preview" => {
                        let index =
                            index.ok_or_else(|| PluginError::invalid("preview needs a clip"))?;
                        // ▶ on the clip being shown stops it.
                        let clip =
                            (primary["preview"].as_u64() != Some(index as u64)).then_some(index);
                        return call("preview_animator", json!({"id": id, "clip": clip}));
                    }
                    "remove" => {
                        for id in targets(&primary, id) {
                            call("remove_animator", json!({ "id": id }))?;
                        }
                        return Ok(Value::Null);
                    }
                    _ => {}
                }
                // Clip lists belong to one model; the rest applies to all
                // selected Animators.
                let ids = if matches!(field, "speed" | "looping" | "play_on_start") {
                    targets(&primary, id)
                } else {
                    vec![id]
                };
                for id in ids {
                    let context = host::call("project_session.animator", json!({ "id": id }))?;
                    let Some(mut settings) = context
                        .get("settings")
                        .filter(|settings| settings.is_object())
                        .cloned()
                    else {
                        continue;
                    };
                    if apply(&mut settings, field, index, &event.value)? {
                        call("set_animator", json!({"id": id, "settings": settings}))?;
                    }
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
/// object (from a context's `selection`).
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

axiom_plugin!(AnimatorSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "id": 4,
            "settings": {"clips": ["Hero/anim-0.aanim", "Hero/anim-1.aanim"], "clip": 1,
                "play_on_start": true, "looping": true, "speed": 1.0},
            "clips": [
                {"path": "Hero/anim-0.aanim", "name": "Idle", "duration": 2.0, "channels": 3,
                    "retargeted": true},
                {"path": "Hero/anim-1.aanim", "name": "Run", "duration": 0.8, "channels": 3}
            ],
            "available": ["Hero/anim-0.aanim", "Hero/anim-1.aanim", "Dog/anim-0.aanim"],
            "preview": null,
            "playing": false,
            "selection": [4, 6]
        })
    }

    fn text(ui: &Ui) -> String {
        serde_json::to_string(ui).unwrap()
    }

    #[test]
    fn renders_clips_and_nothing_without_an_animator() {
        let ui = text(&section(&context()));
        for part in [
            "Animator",
            "Клип другой модели, перенесён на эту: «Idle»",
            "Run",
            "preview/4/0",
            "start/4/1",
            "remove_clip/4/0",
            "Dog/anim-0.aanim",
            "speed/4",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        assert!(
            !ui.contains("\"Hero/anim-0.aanim\",\"Hero"),
            "used clips are not offered"
        );
        let mut broken = context();
        broken["clips"][1] = json!({"path": "Hero/anim-1.aanim", "error": "missing"});
        assert!(text(&section(&broken)).contains("⚠ anim-1.aanim: missing"));
        broken["clips"][0]["missing"] = json!(3);
        let ui = text(&section(&broken));
        assert!(ui.contains("⚠ Idle") && ui.contains("не найдена"));
        assert_eq!(section(&json!({"id": 4, "settings": null})), Ui::column([]));
    }

    #[test]
    fn edits_clips_preview_and_shared_settings() {
        let mut settings = context()["settings"].clone();
        assert!(apply(&mut settings, "remove_clip", Some(0), &Value::Null).unwrap());
        assert_eq!(settings["clips"], json!(["Hero/anim-1.aanim"]));
        assert_eq!(settings["clip"], 0, "the start clip moves with the list");
        assert!(apply(&mut settings, "add_clip", None, &json!("Dog/anim-0.aanim")).unwrap());
        assert!(!apply(&mut settings, "add_clip", None, &json!(ADD)).unwrap());
        assert!(apply(&mut settings, "start", Some(1), &Value::Null).unwrap());
        assert_eq!(settings["clip"], 1);
        assert!(apply(&mut settings, "start", Some(9), &Value::Null).is_err());
        assert!(apply(&mut settings, "speed", None, &json!("x")).is_err());

        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == "project_session.animator" {
                let mut context = context();
                context["id"] = input["id"].clone();
                return Ok(context);
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = AnimatorSection;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        for (action, value) in [
            ("speed/4", json!(2.0)),
            ("start/4/0", Value::Null),
            ("preview/4/1", Value::Null),
            ("remove/4", Value::Null),
        ] {
            plugin.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(plugin
            .invoke("ui_event", event("start/4/x", Value::Null))
            .is_err());
        let sent = sent.borrow();
        let sets: Vec<&Value> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.set_animator")
            .map(|(_, input)| input)
            .collect();
        // Speed reaches both selected objects; the start clip only one.
        assert_eq!(sets.len(), 3);
        assert_eq!(
            (sets[0]["id"].clone(), sets[1]["id"].clone()),
            (json!(4), json!(6))
        );
        assert_eq!(sets[2]["settings"]["clip"], 0);
        assert!(sent
            .iter()
            .any(|(name, input)| name == "project_session.preview_animator" && input["clip"] == 1));
        assert_eq!(
            sent.iter()
                .filter(|(name, _)| name == "project_session.remove_animator")
                .count(),
            2
        );
        mock::clear();
    }
}
