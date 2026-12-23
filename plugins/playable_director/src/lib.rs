//! A WASM provider of the Inspector's `playable_director_section` role: Unity's
//! Playable Director with its Timeline — tracks of clips over time.
use axiom_plugin_sdk::form::{choice, number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Playable Director (WASM)";
const KIND: &str = "playable_director";
const CONTEXT: &str = "project_session.playable_director";
const TITLE: &str = "Playable Director";
const ICON: &str = "director";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Playables";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"play_on_awake": true, "wrap": "none", "initial_time": 0.0, "tracks": []})
}

const FIELDS: &[Field] = &[
    toggle("play_on_awake", "При старте"),
    choice("wrap", "В конце", WRAPS),
    number("initial_time", "Начало, с", 0.05, 0.0, 3600.0),
];

const HINT: &str = "Таймлайн: дорожки с клипами во времени. «Активация» — объект виден только во время своих клипов; «Анимация» — аниматор объекта играет выбранный клип; «Звук» — источник звука объекта звучит во время клипа; «Сигнал» — в момент метки скрипты этого объекта получают on_signal(ctx, имя). В конце: «Держать» — последний кадр, «Повтор» — сначала, «Стоп» — остановиться. Скрипты: ctx.play_timeline, ctx.pause_timeline, ctx.stop_timeline, ctx.timeline_time.";
const WRAPS: &[(&str, &str)] = &[("hold", "Держать"), ("loop", "Повтор"), ("none", "Стоп")];
const NONE: &str = "— нет —";

/// "Name (id)" of a scene object from the context.
#[allow(dead_code)]
fn object_label(context: &Value, id: u64) -> String {
    let name = context["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|object| object["id"].as_u64() == Some(id))
        .and_then(|object| object["name"].as_str())
        .unwrap_or("?");
    format!("{name} ({id})")
}

/// A select of the scene's objects (and "none").
#[allow(dead_code)]
fn object_select(current: Option<u64>, id: u64, context: &Value, action: &str) -> Ui {
    let label = current.map_or(NONE.to_owned(), |object| object_label(context, object));
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|object| Some((object["id"].as_u64()?, object["name"].as_str())))
            .filter(|(object, _)| *object != id)
            .take(500)
            .map(|(object, name)| format!("{} ({object})", name.unwrap_or("?"))),
    );
    Ui::select("", &label, options, action)
}

/// The object id of a label made by [`object_label`] (null for "none").
#[allow(dead_code)]
fn object_of(value: &Value) -> PluginResult<Value> {
    let label = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected an object"))?;
    if label == NONE {
        return Ok(Value::Null);
    }
    let id = label
        .rsplit_once(" (")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(|| PluginError::invalid(format!("unknown object {label}")))?;
    Ok(json!(id))
}

/// A select of the project's images (and "none") for `key`.
#[allow(dead_code)]
fn image_row(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Ui {
    let current = settings[key]
        .as_str()
        .filter(|path| !path.is_empty())
        .unwrap_or(NONE);
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["images"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(500)
            .map(str::to_owned),
    );
    Ui::property(
        label,
        [Ui::select("", current, options, &format!("{key}/{id}"))],
    )
}

/// An image path from a select ("" for none).
#[allow(dead_code)]
fn image_of(value: &Value) -> PluginResult<Value> {
    let path = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected an image"))?;
    Ok(json!(if path == NONE { "" } else { path }))
}

/// Three axis checkboxes for a `[bool; 3]`.
#[allow(dead_code)]
fn axes_row(label: &str, key: &str, settings: &Value, id: u64) -> Ui {
    Ui::property(
        label,
        [Ui::row(["X", "Y", "Z"].iter().enumerate().map(
            |(axis, name)| {
                Ui::checkbox(
                    *name,
                    settings[key][axis].as_bool().unwrap_or(true),
                    &format!("{key}.{axis}/{id}"),
                )
            },
        ))],
    )
}

/// Set one axis of a `[bool; 3]` from "<key>.<axis>".
#[allow(dead_code)]
fn set_axis(settings: &mut Value, key: &str, value: &Value) -> PluginResult<bool> {
    let Some((field, axis)) = key.split_once('.') else {
        return Ok(false);
    };
    if !matches!(field, "axes" | "rotation_axes") {
        return Ok(false);
    }
    let axis: usize = axis
        .parse()
        .ok()
        .filter(|axis| *axis < 3)
        .ok_or_else(|| PluginError::invalid("bad axis"))?;
    let on = value
        .as_bool()
        .ok_or_else(|| PluginError::invalid("expected a boolean"))?;
    let mut axes = [true; 3];
    for (slot, item) in axes
        .iter_mut()
        .zip(settings[field].as_array().into_iter().flatten())
    {
        *slot = item.as_bool().unwrap_or(true);
    }
    axes[axis] = on;
    settings[field] = json!(axes);
    Ok(true)
}

const MAX_TRACKS: usize = 32;
const MAX_CLIPS: usize = 64;
const KINDS: &[(&str, &str)] = &[
    ("activation", "Активация"),
    ("animation", "Анимация"),
    ("audio", "Звук"),
    ("signal", "Сигнал"),
];

fn kind_label(kind: &str) -> &'static str {
    KINDS
        .iter()
        .find(|(name, _)| *name == kind)
        .map_or("?", |(_, label)| label)
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    let tracks = settings["tracks"].as_array().cloned().unwrap_or_default();
    let length = tracks
        .iter()
        .flat_map(|track| track["clips"].as_array().cloned().unwrap_or_default())
        .map(|clip| {
            clip["start"].as_f64().unwrap_or(0.0) + clip["duration"].as_f64().unwrap_or(0.0)
        })
        .fold(0.0, f64::max);
    rows.push(Ui::property("Длина", [Ui::label(format!("{length:.2} с"))]));
    for (index, track) in tracks.iter().enumerate() {
        let kind = track["kind"].as_str().unwrap_or("activation");
        let kinds: Vec<String> = KINDS.iter().map(|(_, label)| (*label).to_owned()).collect();
        rows.push(Ui::property(
            format!("Дорожка {}", index + 1),
            [
                Ui::select(
                    "",
                    kind_label(kind),
                    kinds,
                    &format!("track_kind.{index}/{id}"),
                ),
                Ui::checkbox(
                    "Выкл.",
                    track["muted"] == true,
                    &format!("track_muted.{index}/{id}"),
                ),
                Ui::button("×", &format!("track_remove.{index}/{id}")),
            ],
        ));
        if kind != "signal" {
            rows.push(Ui::property(
                "Объект",
                [object_select(
                    track["target"].as_u64(),
                    u64::MAX,
                    context,
                    &format!("track_target.{index}/{id}"),
                )],
            ));
        }
        let names: Vec<String> = track["target"]
            .as_u64()
            .and_then(|target| context["clips"][target.to_string()].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
        for (slot, clip) in track["clips"].as_array().into_iter().flatten().enumerate() {
            let at = format!("{index}.{slot}/{id}");
            let mut cells = vec![Ui::number(
                "с",
                clip["start"].as_f64().unwrap_or(0.0),
                0.05,
                &format!("clip_start.{at}"),
            )];
            if kind != "signal" {
                cells.push(Ui::number(
                    "длит.",
                    clip["duration"].as_f64().unwrap_or(1.0),
                    0.05,
                    &format!("clip_duration.{at}"),
                ));
            }
            let name = clip["name"].as_str().unwrap_or_default();
            match kind {
                "animation" => {
                    let mut options = vec![NONE.to_owned()];
                    options.extend(names.iter().cloned());
                    let current = if name.is_empty() { NONE } else { name };
                    cells.push(Ui::select("", current, options, &format!("clip_name.{at}")));
                }
                "signal" => cells.push(Ui::text_input("", name, &format!("clip_name.{at}"))),
                _ => {}
            }
            cells.push(Ui::button("×", &format!("clip_remove.{at}")));
            rows.push(Ui::property(format!("  {}", slot + 1), cells));
        }
        if track["clips"].as_array().map_or(0, Vec::len) < MAX_CLIPS {
            let label = if kind == "signal" {
                "Добавить метку"
            } else {
                "Добавить клип"
            };
            rows.push(Ui::button(label, &format!("clip_add.{index}/{id}")));
        }
    }
    if tracks.len() < MAX_TRACKS {
        rows.push(Ui::property(
            "Дорожка",
            KINDS
                .iter()
                .map(|(kind, label)| {
                    Ui::button(format!("+ {label}"), &format!("track_add.{kind}/{id}"))
                })
                .collect::<Vec<_>>(),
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

fn seconds(value: &Value) -> PluginResult<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 3600.0))
        .ok_or_else(|| PluginError::invalid("expected seconds"))
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    let mut tracks: Vec<Value> = settings["tracks"].as_array().cloned().unwrap_or_default();
    let Some((field, rest)) = key.split_once('.') else {
        return edit(settings, key, value);
    };
    if field == "track_add" {
        if tracks.len() >= MAX_TRACKS {
            return Err(PluginError::invalid("at most 32 tracks"));
        }
        if !KINDS.iter().any(|(kind, _)| *kind == rest) {
            return Err(PluginError::invalid(format!("unknown track {rest}")));
        }
        tracks.push(json!({"kind": rest, "name": "", "target": null, "muted": false, "clips": []}));
        settings["tracks"] = json!(tracks);
        return Ok(());
    }
    let mut parts = rest.split('.');
    let track = parts
        .next()
        .and_then(|index| index.parse::<usize>().ok())
        .filter(|index| *index < tracks.len())
        .ok_or_else(|| PluginError::invalid("no such track"))?;
    let slot = parts.next().and_then(|index| index.parse::<usize>().ok());
    let clips_len = tracks[track]["clips"].as_array().map_or(0, Vec::len);
    let clip = || {
        slot.filter(|slot| *slot < clips_len)
            .ok_or_else(|| PluginError::invalid("no such clip"))
    };
    match field {
        "track_kind" => {
            let label = value.as_str().unwrap_or_default();
            let kind = KINDS
                .iter()
                .find(|(_, name)| *name == label)
                .map(|(kind, _)| *kind)
                .ok_or_else(|| PluginError::invalid(format!("unknown track {label}")))?;
            tracks[track]["kind"] = json!(kind);
        }
        "track_muted" => tracks[track]["muted"] = json!(value.as_bool().unwrap_or(false)),
        "track_remove" => {
            tracks.remove(track);
        }
        "track_target" => tracks[track]["target"] = object_of(value)?,
        "clip_add" => {
            if clips_len >= MAX_CLIPS {
                return Err(PluginError::invalid("at most 64 clips"));
            }
            let end = tracks[track]["clips"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|clip| {
                    clip["start"].as_f64().unwrap_or(0.0) + clip["duration"].as_f64().unwrap_or(0.0)
                })
                .fold(0.0, f64::max);
            let signal = tracks[track]["kind"] == "signal";
            let name = if signal {
                format!("signal{}", clips_len + 1)
            } else {
                String::new()
            };
            let clip = json!({"start": end.min(3600.0), "duration": if signal { 0.0 } else { 1.0 }, "name": name});
            tracks[track]["clips"]
                .as_array_mut()
                .ok_or_else(|| PluginError::invalid("bad track"))?
                .push(clip);
        }
        "clip_remove" => {
            let slot = clip()?;
            if let Some(clips) = tracks[track]["clips"].as_array_mut() {
                clips.remove(slot);
            }
        }
        "clip_start" => tracks[track]["clips"][clip()?]["start"] = json!(seconds(value)?),
        "clip_duration" => tracks[track]["clips"][clip()?]["duration"] = json!(seconds(value)?),
        "clip_name" => {
            let slot = clip()?;
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected a name"))?;
            let name = if name == NONE { "" } else { name };
            if name.chars().count() > 128 {
                return Err(PluginError::invalid("the name is too long"));
            }
            tracks[track]["clips"][slot]["name"] = json!(name);
        }
        _ => return edit(settings, key, value),
    }
    settings["tracks"] = json!(tracks);
    Ok(())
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
                        call("remove_effect", json!({ "id": id, "kind": KIND }))?;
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
                    edit_in(&context, &mut settings, key, &event.value)?;
                    call(
                        "set_effect",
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
                host::call("project_session.add_effect", json!({ "kind": KIND }))?;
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
            "objects": [{"id": 4, "name": "Map"}, {"id": 6, "name": "Hero"}, {"id": 7, "name": "Door"}],
            "images": ["Textures/tiles.png", "Textures/grass.png"],
            "grid": {"id": 2, "name": "Grid"}, "brush": null, "has_renderer": true,
            "clip_info": {"width": 320, "height": 240, "frames": 30, "duration": 1.5}, "has_mesh": true,
            "clips": {"6": ["Wave", "Run"]}, "sources": [7],
            "playing": false})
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
        assert!(sent
            .iter()
            .any(|(name, input)| name == "project_session.add_effect" && input["kind"] == KIND));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_effect")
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
    fn tracks_and_clips_are_edited() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "track_add.animation", &Value::Null).unwrap();
        edit_in(&ctx, &mut settings, "track_add.signal", &Value::Null).unwrap();
        assert!(edit_in(&ctx, &mut settings, "track_add.video", &Value::Null).is_err());
        edit_in(&ctx, &mut settings, "track_target.0", &json!("Hero (6)")).unwrap();
        edit_in(&ctx, &mut settings, "clip_add.0", &Value::Null).unwrap();
        edit_in(&ctx, &mut settings, "clip_add.0", &Value::Null).unwrap();
        assert_eq!(settings["tracks"][0]["clips"][1]["start"], 1.0);
        edit_in(&ctx, &mut settings, "clip_name.0.1", &json!("Wave")).unwrap();
        edit_in(&ctx, &mut settings, "clip_duration.0.1", &json!(2.5)).unwrap();
        edit_in(&ctx, &mut settings, "clip_remove.0.0", &Value::Null).unwrap();
        assert_eq!(
            settings["tracks"][0]["clips"],
            json!([{"start": 1.0, "duration": 2.5, "name": "Wave"}])
        );
        edit_in(&ctx, &mut settings, "clip_add.1", &Value::Null).unwrap();
        assert_eq!(settings["tracks"][1]["clips"][0]["name"], "signal1");
        edit_in(&ctx, &mut settings, "clip_name.1.0", &json!("boom")).unwrap();
        assert!(edit_in(&ctx, &mut settings, "clip_start.1.5", &json!(1.0)).is_err());
        edit_in(&ctx, &mut settings, "track_kind.1", &json!("Звук")).unwrap();
        assert_eq!(settings["tracks"][1]["kind"], "audio");
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(ui.contains("Wave") && ui.contains("Run") && ui.contains("3.50 с"));
        edit_in(&ctx, &mut settings, "track_remove.0", &Value::Null).unwrap();
        assert_eq!(settings["tracks"].as_array().unwrap().len(), 1);
        let sent = run(&[("wrap/4", json!("Повтор"))]);
        assert_eq!(sets(&sent)[0]["wrap"], "loop");
    }
}
