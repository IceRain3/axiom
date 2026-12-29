//! A WASM provider of the Inspector's `animator_section` role: the
//! Animator of the selected object (Unity's Animator, simplified). Lists
//! the clips with a Scene-view preview, picks the clip played on start and
//! edits speed, looping and play on start through
//! `project_session.set_animator`. Scripts switch clips with
//! `ctx.play_animation = "Name"`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const ADD: &str = "— добавить клип —";
const FOUND: &str = "Авто";
const NONE: &str = "— нет —";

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
                Ui::button("✎", &format!("{}/{index}", action("edit_clip")))
                    .disabled(clip["name"].is_null())
                    .with_hint("Править клип в окне «Анимация»"),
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
    for clip in &clips {
        if let Some(dropped) = clip["dropped"].as_str() {
            rows.push(Ui::hint(format!("⚠ {dropped}")));
        }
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
    let avatars = context["avatars"].as_array().into_iter().flatten();
    let avatars: Vec<&str> = avatars.filter_map(Value::as_str).collect();
    let avatar = settings["avatar"].as_str();
    if avatar.is_some() || !avatars.is_empty() {
        let own = avatar.filter(|own| !avatars.contains(own));
        let options = [NONE].into_iter().chain(own).chain(avatars);
        rows.push(Ui::property(
            "Аватар",
            [Ui::select(
                "",
                avatar.unwrap_or(NONE),
                options.map(str::to_owned),
                &action("avatar"),
            )
            .with_hint("Тип скелета и поза покоя; можно взять у другой модели с теми же костями")],
        ));
    }
    let controllers = context["controllers"].as_array().into_iter().flatten();
    let controllers: Vec<&str> = controllers.filter_map(Value::as_str).collect();
    let controller = settings["controller"].as_str();
    let own = controller.filter(|own| !controllers.contains(own));
    let options = [NONE].into_iter().chain(own).chain(controllers);
    rows.push(Ui::property(
        "Контроллер",
        [Ui::select(
            "",
            controller.unwrap_or(NONE),
            options.map(str::to_owned),
            &action("controller"),
        )
        .with_hint("Граф состояний решает, какой клип играть")],
    ));
    rows.push(if controller.is_some() {
        Ui::button("Открыть граф", &action("open_graph"))
    } else {
        Ui::button("Новый граф", &action("new_graph")).disabled(playing)
    });
    if controller.is_some() {
        rows.push(Ui::hint(
            "Играет граф: скрипт задаёт его параметры, ctx.set_animation(\"speed\", 2.0).",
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
            "Движение от клипа",
            [Ui::checkbox(
                "",
                settings["root_motion"].as_bool().unwrap_or(false),
                &action("root_motion"),
            )
            .with_hint("Шаги и повороты клипа двигают сам объект, а не только кости")],
        ),
    ]);
    if settings["root_motion"] == true {
        let bones = context["bones"].as_array().into_iter().flatten();
        let bones: Vec<&str> = bones.filter_map(Value::as_str).collect();
        let bone = settings["root_bone"].as_str();
        let own = bone.filter(|own| !bones.contains(own));
        let options = [FOUND].into_iter().chain(own).chain(bones);
        rows.push(Ui::property(
            "Корневая кость",
            [Ui::select(
                "",
                bone.unwrap_or(FOUND),
                options.map(str::to_owned),
                &action("root_bone"),
            )
            .with_hint(
                "Чей путь двигает объект. Авто — таз или кость над ним, которая несёт тело",
            )],
        ));
    }
    rows.extend([Ui::property(
        "При запуске",
        [Ui::checkbox(
            "",
            settings["play_on_start"].as_bool().unwrap_or(true),
            &action("play_on_start"),
        )],
    )]);
    rows.extend(layers(settings, &clips, &action));
    rows.extend([Ui::hint(if playing {
        "Идёт игра: аниматоры играют сами."
    } else {
        "Клипы двигают дочерние объекты по именам (Armature/Hips/…). ▶ показывает клип в окне \
             сцены; в игре играет клип «Старт». В скрипте: ctx.play_animation(\"Run\", 0.2) — \
             перейти к клипу за 0.2 с; ctx.stop_animation = true."
    })]);
    Ui::component(
        &format!("animator/{id}"),
        "Animator",
        "animator",
        [MenuItem::new("Удалить компонент", &action("remove"), false)],
        rows,
    )
}

/// The layers: a clip of their own on some of the bones.
fn layers(settings: &Value, clips: &[&Value], action: &dyn Fn(&str) -> String) -> Vec<Ui> {
    let mut rows = Vec::new();
    let known = settings["layers"].as_array().into_iter().flatten();
    for (index, layer) in known.enumerate() {
        let action = |field: &str| format!("{}/{index}", action(field));
        let bones: Vec<&str> = layer["bones"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let names = clips.iter().map(|clip| clip_label(clip));
        let start = layer["clip"].as_u64().map(|clip| clip as usize);
        let start = start.and_then(|clip| names.clone().nth(clip));
        rows.extend([
            Ui::property(
                "Слой",
                [Ui::row([
                    Ui::text_input(
                        "",
                        layer["name"].as_str().unwrap_or_default(),
                        &action("layer_name"),
                    ),
                    Ui::button("×", &action("remove_layer")).with_hint("Убрать слой"),
                ])],
            ),
            Ui::property(
                "Кости",
                [Ui::text_input("", bones.join(", "), &action("layer_bones"))],
            ),
            Ui::property(
                "Вес",
                [Ui::slider(
                    "",
                    layer["weight"].as_f64().unwrap_or(1.0),
                    0.0,
                    1.0,
                    &action("layer_weight"),
                )],
            ),
            Ui::property(
                "Прибавлять",
                [Ui::checkbox(
                    "",
                    layer["additive"].as_bool().unwrap_or(false),
                    &action("layer_additive"),
                )],
            ),
            Ui::property(
                "Повтор",
                [Ui::checkbox(
                    "",
                    layer["looping"].as_bool().unwrap_or(false),
                    &action("layer_looping"),
                )],
            ),
            Ui::property(
                "Старт",
                [Ui::select(
                    "",
                    start.unwrap_or_else(|| NONE.to_owned()),
                    std::iter::once(NONE.to_owned()).chain(names),
                    &action("layer_clip"),
                )],
            ),
        ]);
    }
    rows.push(Ui::button("Добавить слой", &action("add_layer")).with_hint(
        "Слой играет свой клип на части костей поверх основного: перезарядка руками на бегу",
    ));
    if rows.len() > 1 {
        rows.push(Ui::hint(
            "Кости — имена через запятую; слой двигает их и всё под ними, пусто — всё тело. «Прибавлять» — движение клипа добавляется к тому, что ниже. В скрипте: ctx.play_animation(\"Reload\", 0.1, #{ layer: \"Upper\" }).",
        ));
    }
    rows
}

/// Edit the layer `index`; the clips are given by their labels.
fn apply_layer(
    settings: &mut Value,
    field: &str,
    index: Option<usize>,
    value: &Value,
    labels: &[String],
) -> PluginResult<bool> {
    if settings["layers"].is_null() {
        settings["layers"] = json!([]);
    }
    let Some(layers) = settings["layers"].as_array_mut() else {
        return Err(PluginError::invalid("layers must be a list"));
    };
    if field == "add_layer" {
        let taken = |name: &str| layers.iter().any(|layer| layer["name"] == name);
        let name = (1..)
            .map(|at| format!("Layer {at}"))
            .find(|name| !taken(name));
        layers.push(json!({"name": name, "bones": [], "weight": 1.0, "additive": false, "looping": false, "clip": null}));
        return Ok(true);
    }
    let index = index
        .filter(|index| *index < layers.len())
        .ok_or_else(|| PluginError::invalid("unknown layer"))?;
    if field == "remove_layer" {
        layers.remove(index);
        return Ok(true);
    }
    let layer = &mut layers[index];
    let text = || {
        let text = value.as_str().map(str::trim);
        text.ok_or_else(|| PluginError::invalid(format!("{field} expects a text")))
    };
    match field {
        "layer_name" => layer["name"] = json!(text()?),
        "layer_bones" => {
            let names = text()?.split(',').map(str::trim);
            layer["bones"] = names.filter(|name| !name.is_empty()).collect();
        }
        "layer_weight" => {
            let weight = value.as_f64().filter(|weight| weight.is_finite());
            let weight = weight.ok_or_else(|| PluginError::invalid("weight expects a number"))?;
            layer["weight"] = json!(weight.clamp(0.0, 1.0));
        }
        "layer_additive" | "layer_looping" => {
            let on = value
                .as_bool()
                .ok_or_else(|| PluginError::invalid(format!("{field} expects a boolean")))?;
            layer[field.trim_start_matches("layer_")] = json!(on);
        }
        "layer_clip" => {
            let name = text()?;
            layer["clip"] = json!(labels.iter().position(|label| label == name));
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(true)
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
        "looping" | "play_on_start" | "root_motion" => {
            settings[field] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid(format!("{field} expects a boolean")))?);
        }
        "root_bone" => {
            let bone = value.as_str().filter(|bone| *bone != FOUND);
            settings["root_bone"] = json!(bone);
        }
        "avatar" => {
            let path = value.as_str().filter(|path| *path != NONE);
            settings["avatar"] = json!(path);
        }
        "controller" => {
            let path = value.as_str().filter(|path| *path != NONE);
            settings["controller"] = json!(path);
        }
        "start" => settings["clip"] = json!(index()?),
        "remove_clip" => {
            let index = index()?;
            let mut clips = clips;
            clips.remove(index);
            let start = settings["clip"].as_u64().unwrap_or(0) as usize;
            let start = if start > index { start - 1 } else { start };
            settings["clip"] = json!(start.min(clips.len().saturating_sub(1)));
            // Layers keep their clips; one whose clip goes has none.
            for layer in settings["layers"].as_array_mut().into_iter().flatten() {
                if let Some(clip) = layer["clip"].as_u64().map(|clip| clip as usize) {
                    layer["clip"] = match clip.cmp(&index) {
                        std::cmp::Ordering::Less => json!(clip),
                        std::cmp::Ordering::Equal => Value::Null,
                        std::cmp::Ordering::Greater => json!(clip - 1),
                    };
                }
            }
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
                    "edit_clip" => {
                        let clip = index.and_then(|index| primary["clips"].get(index));
                        let clip = clip.ok_or_else(|| PluginError::invalid("unknown clip"))?;
                        let path = &clip["path"];
                        return call("open_animation", json!({"id": id, "clip": path}));
                    }
                    "open_graph" => return call("open_animator_graph", json!({ "id": id })),
                    "new_graph" => return call("new_animator_graph", json!({ "id": id })),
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
                let ids = if matches!(field, "speed" | "looping" | "play_on_start" | "root_motion")
                {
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
                    let changed = if field.contains("layer") {
                        let clips = context["clips"].as_array().into_iter().flatten();
                        let labels: Vec<String> = clips.map(clip_label).collect();
                        apply_layer(&mut settings, field, index, &event.value, &labels)?
                    } else {
                        apply(&mut settings, field, index, &event.value)?
                    };
                    if changed {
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
    fn picks_an_avatar_and_tells_what_a_clip_loses() {
        let mut context = context();
        assert!(!text(&section(&context)).contains("avatar/4"));
        context["avatars"] = json!(["Dog/avatar.aavatar"]);
        context["settings"]["avatar"] = json!("Gone/avatar.aavatar");
        context["clips"][0]["dropped"] = json!("shifts of Foot.L");
        let ui = text(&section(&context));
        for part in [
            "avatar/4",
            "Dog/avatar.aavatar",
            "Gone/avatar.aavatar",
            "⚠ shifts of Foot.L",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        let mut settings = context["settings"].clone();
        apply(&mut settings, "avatar", None, &json!("Dog/avatar.aavatar")).unwrap();
        assert_eq!(settings["avatar"], "Dog/avatar.aavatar");
        assert!(ui.contains("new_graph/4") && ui.contains("root_motion/4"));
        apply(&mut settings, "root_motion", None, &json!(true)).unwrap();
        assert_eq!(settings["root_motion"], true);
        assert!(!ui.contains("root_bone/4"), "only with root motion");
        context["settings"] = settings.clone();
        context["bones"] = json!(["Rig", "Rig/root"]);
        let ui = text(&section(&context));
        assert!(ui.contains("root_bone/4") && ui.contains("Rig/root"));
        apply(&mut settings, "root_bone", None, &json!("Rig/root")).unwrap();
        assert_eq!(settings["root_bone"], "Rig/root");
        apply(&mut settings, "root_bone", None, &json!(FOUND)).unwrap();
        assert!(settings["root_bone"].is_null());
        apply(
            &mut settings,
            "controller",
            None,
            &json!("Hero.acontroller"),
        )
        .unwrap();
        assert_eq!(settings["controller"], "Hero.acontroller");
        context["settings"] = settings.clone();
        assert!(text(&section(&context)).contains("open_graph/4"));
        apply(&mut settings, "controller", None, &json!(NONE)).unwrap();
        assert!(settings["controller"].is_null());
        apply(&mut settings, "avatar", None, &json!(NONE)).unwrap();
        assert!(settings["avatar"].is_null());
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

        // Layers.
        let labels = ["Run".to_owned(), "Idle".to_owned()];
        let mut layer = |field: &str, at: Option<usize>, value: Value| {
            apply_layer(&mut settings, field, at, &value, &labels)
                .map(|_| settings["layers"].clone())
        };
        layer("add_layer", None, Value::Null).unwrap();
        assert_eq!(
            layer("add_layer", None, Value::Null).unwrap()[1]["name"],
            "Layer 2"
        );
        layer("remove_layer", Some(0), Value::Null).unwrap();
        for (field, value) in [
            ("layer_name", json!(" Upper ")),
            ("layer_bones", json!("Spine, , Head")),
            ("layer_weight", json!(3)),
            ("layer_additive", json!(true)),
            ("layer_clip", json!("Idle")),
        ] {
            layer(field, Some(0), value).unwrap();
        }
        let made = layer("layer_looping", Some(0), json!(true)).unwrap();
        assert_eq!(
            made,
            json!([{"name": "Upper", "bones": ["Spine", "Head"], "weight": 1.0,
                "additive": true, "looping": true, "clip": 1}])
        );
        assert!(layer("layer_weight", Some(5), json!(1)).is_err());
        assert!(layer("layer_weight", Some(0), json!("x")).is_err());
        let mut shown = context();
        shown["settings"]["layers"] = made;
        let ui = text(&section(&shown));
        for part in ["Upper", "Spine, Head", "layer_clip/4/0", "remove_layer/4/0"] {
            assert!(ui.contains(part), "{part}");
        }
        assert!(apply(&mut settings, "remove_clip", Some(0), &Value::Null).unwrap());
        assert_eq!(settings["layers"][0]["clip"], 0);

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
