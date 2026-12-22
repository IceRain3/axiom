//! A WASM provider of the Inspector's `animation_section` role: Unity's legacy
//! Animation — plays a model's clips without an Animator, with a default clip,
//! play automatically and a wrap mode.
use axiom_plugin_sdk::form::{choice, number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Animation (WASM)";
const KIND: &str = "animation";
const CONTEXT: &str = "project_session.animation";
const TITLE: &str = "Animation";
const ICON: &str = "legacy_animation";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Разное";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"clips": [], "clip": 0, "play_on_start": true, "looping": true, "speed": 1.0, "wrap": "default"})
}

const FIELDS: &[Field] = &[
    toggle("play_on_start", "Автозапуск"),
    choice("wrap", "Конец", WRAPS),
    toggle("looping", "Повтор").when(|settings| settings["wrap"] == "default"),
    number("speed", "Скорость", 0.05, -10.0, 10.0),
];

const HINT: &str = "Проигрывает клипы модели без компонента «Аниматор» (как «Простая анимация» в Unity). Основной клип играет сам, если включён Автозапуск. Конец: «Один раз» — сыграть и вернуться к началу, «Повтор», «Туда-обратно», «Держать конец». Скрипт: ctx.play_animation = \"Имя\", ctx.stop_animation = true.";
const NONE: &str = "— нет —";

const WRAPS: &[(&str, &str)] = &[
    ("default", "По умолчанию"),
    ("once", "Один раз"),
    ("loop", "Повтор"),
    ("ping_pong", "Туда-обратно"),
    ("clamp_forever", "Держать конец"),
];

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    if context["has_animator"] == true {
        rows.push(Ui::hint(
            "У объекта есть «Аниматор»: «Простая анимация» с ним не работает.",
        ));
    }
    let clips: Vec<String> = settings["clips"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let info = |path: &str| -> String {
        context["clips"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|clip| clip["path"] == path)
            .map_or(path.to_owned(), |clip| match clip["error"].as_str() {
                Some(error) => format!("{path}: {error}"),
                None => format!(
                    "{} ({:.1} с)",
                    clip["name"].as_str().unwrap_or(path),
                    clip["duration"].as_f64().unwrap_or(0.0)
                ),
            })
    };
    for (index, path) in clips.iter().enumerate() {
        rows.push(Ui::property(
            format!("Клип {}", index + 1),
            [
                Ui::label(info(path)),
                Ui::button("×", &format!("clip_remove.{index}/{id}")),
            ],
        ));
    }
    if clips.is_empty() {
        rows.push(Ui::hint("Нет клипов: добавьте клип модели (.aanim)."));
    } else {
        let current = settings["clip"].as_u64().unwrap_or(0) as usize;
        rows.push(Ui::property(
            "Основной",
            [Ui::select(
                "",
                info(clips.get(current).map_or("", String::as_str)),
                clips.iter().map(|path| info(path)).collect::<Vec<_>>(),
                &format!("default/{id}"),
            )],
        ));
    }
    let available: Vec<String> = context["available"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| !clips.iter().any(|clip| clip == path))
        .map(str::to_owned)
        .collect();
    if !available.is_empty() && clips.len() < 64 {
        let mut options = vec![NONE.to_owned()];
        options.extend(available);
        rows.push(Ui::property(
            "Добавить",
            [Ui::select("", NONE, options, &format!("clip_add/{id}"))],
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

fn edit_in(context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if !settings["clips"].is_array() {
        settings["clips"] = json!([]);
    }
    if key == "clip_add" {
        let path = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("clip expects a path"))?;
        if path != NONE {
            settings["clips"]
                .as_array_mut()
                .expect("array")
                .push(json!(path));
        }
        return Ok(());
    }
    if let Some(index) = key
        .strip_prefix("clip_remove.")
        .and_then(|i| i.parse::<usize>().ok())
    {
        let clips = settings["clips"].as_array_mut().expect("array");
        if index >= clips.len() {
            return Err(PluginError::invalid("bad clip"));
        }
        clips.remove(index);
        let count = clips.len();
        let current = settings["clip"].as_u64().unwrap_or(0) as usize;
        settings["clip"] = json!(current.min(count.saturating_sub(1)));
        return Ok(());
    }
    if key == "default" {
        let label = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("expected a clip"))?;
        let index = settings["clips"]
            .as_array()
            .into_iter()
            .flatten()
            .position(|path| {
                let path = path.as_str().unwrap_or_default();
                let named = context["clips"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|clip| clip["path"] == path)
                    .and_then(|clip| clip["name"].as_str())
                    .unwrap_or(path);
                label == path || label.starts_with(&format!("{named} ("))
            })
            .ok_or_else(|| PluginError::invalid(format!("unknown clip {label}")))?;
        settings["clip"] = json!(index);
        return Ok(());
    }
    edit(settings, key, value)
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
                        call("set_animation", json!({ "id": id, "settings": null }))?;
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
                    call("set_animation", json!({"id": id, "settings": settings}))?;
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
                host::call("project_session.add_animation", json!({}))?;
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
            "objects": [{"id": 4, "name": "Turret"}, {"id": 6, "name": "Target"}, {"id": 7, "name": "Sky"}],
            "images": ["Textures/tree.png", "Textures/grass.png"],
            "clips": [{"path": "Models/Hero/anim-0.aanim", "name": "Walk", "duration": 1.2}],
            "available": ["Models/Hero/anim-0.aanim", "Models/Hero/anim-1.aanim"],
            "has_animator": false,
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
            .any(|(name, _)| name == "project_session.add_animation"));
        sent
    }

    #[allow(dead_code)]
    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_animation")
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
    fn clips_are_added_chosen_and_removed() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(
            &ctx,
            &mut settings,
            "clip_add",
            &json!("Models/Hero/anim-0.aanim"),
        )
        .unwrap();
        edit_in(
            &ctx,
            &mut settings,
            "clip_add",
            &json!("Models/Hero/anim-1.aanim"),
        )
        .unwrap();
        edit_in(
            &ctx,
            &mut settings,
            "default",
            &json!("Models/Hero/anim-1.aanim"),
        )
        .unwrap();
        assert_eq!(settings["clip"], 1);
        edit_in(&ctx, &mut settings, "default", &json!("Walk (1.2 с)")).unwrap();
        assert_eq!(settings["clip"], 0);
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        assert!(text(&section(&shown)).contains("Walk (1.2 с)"));
        edit_in(&ctx, &mut settings, "clip_remove.1", &Value::Null).unwrap();
        assert_eq!(settings["clips"].as_array().unwrap().len(), 1);
        let sent = run(&[("wrap/4", json!("Туда-обратно"))]);
        let sets: Vec<_> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.set_animation")
            .map(|(_, input)| input["settings"]["wrap"].clone())
            .collect();
        assert_eq!(sets, vec![json!("ping_pong"), json!("ping_pong")]);
    }
}
