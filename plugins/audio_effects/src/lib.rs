//! A WASM provider of the Inspector's `audio_effects_section` role:
//! Unity's Audio components besides the Audio Source — Audio Listener,
//! Audio Reverb Zone and the Chorus, Distortion, Echo, High Pass, Low Pass
//! and Reverb filters. They are added from Add Component › Аудио (menu
//! entries in "Компонент/Аудио") and edited through
//! `project_session.set_audio_effects`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const MENU: &str = "Компонент/Аудио";

/// (kind, component title, icon) in Unity's alphabetical order.
const COMPONENTS: [(&str, &str, &str); 8] = [
    ("chorus", "Audio Chorus Filter", "audio"),
    ("distortion", "Audio Distortion Filter", "audio"),
    ("echo", "Audio Echo Filter", "audio"),
    ("high_pass", "Audio High Pass Filter", "audio"),
    ("listener", "Audio Listener", "speaker"),
    ("low_pass", "Audio Low Pass Filter", "audio"),
    ("reverb", "Audio Reverb Filter", "audio"),
    ("reverb_zone", "Audio Reverb Zone", "sky"),
];

/// A field: (key, label, min, max, slider).
type Field = (&'static str, &'static str, f64, f64, bool);

fn fields(kind: &str) -> &'static [Field] {
    match kind {
        "chorus" => &[
            ("dry", "Сухой сигнал", 0.0, 1.0, true),
            ("wet", "Хорус", 0.0, 1.0, true),
            ("delay_ms", "Задержка, мс", 1.0, 100.0, false),
            ("rate", "Частота, Гц", 0.0, 20.0, false),
            ("depth", "Глубина", 0.0, 1.0, true),
        ],
        "distortion" => &[("level", "Искажение", 0.0, 1.0, true)],
        "echo" => &[
            ("delay_ms", "Задержка, мс", 10.0, 1000.0, false),
            ("decay", "Затухание", 0.0, 1.0, true),
            ("dry", "Сухой сигнал", 0.0, 1.0, true),
            ("wet", "Эхо", 0.0, 1.0, true),
        ],
        "high_pass" | "low_pass" => &[
            ("cutoff", "Срез, Гц", 10.0, 22000.0, false),
            ("resonance", "Резонанс (Q)", 1.0, 10.0, false),
        ],
        "reverb" => &[
            ("dry", "Сухой сигнал", 0.0, 1.0, true),
            ("room", "Комната", 0.0, 1.0, true),
            ("decay_time", "Затухание, с", 0.1, 20.0, false),
            ("damping", "Глушение ВЧ", 0.0, 1.0, true),
        ],
        "reverb_zone" => &[
            ("min_distance", "Мин. расстояние", 0.0, 1000.0, false),
            ("max_distance", "Макс. расстояние", 0.0, 1000.0, false),
            ("room", "Комната", 0.0, 1.0, true),
            ("decay_time", "Затухание, с", 0.1, 20.0, false),
            ("damping", "Глушение ВЧ", 0.0, 1.0, true),
        ],
        _ => &[],
    }
}

fn hint(kind: &str, context: &Value) -> Option<String> {
    let effects = &context["effects"];
    let listener = effects["listener"].as_bool().unwrap_or(false);
    let source = context["source"].as_bool().unwrap_or(false);
    match kind {
        "listener" => Some(
            "Сцена слышна отсюда, а не от камеры. Фильтры на этом объекте меняют весь звук."
                .into(),
        ),
        "reverb_zone" => Some(
            "Внутри мин. расстояния слушатель слышит полную реверберацию, к макс. она стихает."
                .into(),
        ),
        _ if !source && !listener => Some(
            "Фильтр работает на объекте с компонентом «Источник звука» (его звук) или с компонентом «Слушатель звука» (весь звук)."
                .into(),
        ),
        _ => None,
    }
}

#[derive(Default)]
struct AudioEffects;

fn section(context: &Value) -> Ui {
    let (Some(effects), Some(id)) = (
        context.get("effects").filter(|effects| effects.is_object()),
        context.get("id").and_then(Value::as_u64),
    ) else {
        return Ui::column([]);
    };
    let mut blocks = Vec::new();
    for (kind, title, icon) in COMPONENTS {
        let present = if kind == "listener" {
            effects["listener"].as_bool().unwrap_or(false)
        } else {
            effects[kind].is_object()
        };
        if !present {
            continue;
        }
        let settings = &effects[kind];
        let mut rows: Vec<Ui> = fields(kind)
            .iter()
            .map(|&(key, label, min, max, slider)| {
                let value = settings[key].as_f64().unwrap_or(min);
                let action = format!("set/{id}/{kind}/{key}");
                let widget = if slider {
                    Ui::slider("", value, min, max, &action)
                } else {
                    let speed = ((max - min) / 400.0).max(0.01);
                    Ui::number("", value, speed, &action)
                };
                Ui::property(label, [widget])
            })
            .collect();
        if let Some(text) = hint(kind, context) {
            rows.push(Ui::hint(text));
        }
        blocks.push(Ui::component(
            &format!("audio_effects/{kind}/{id}"),
            title,
            icon,
            [MenuItem::new(
                "Удалить компонент",
                &format!("remove/{id}/{kind}"),
                false,
            )],
            rows,
        ));
    }
    Ui::column(blocks)
}

/// Set one field of a component, kept within its range.
fn edit(effects: &mut Value, kind: &str, key: &str, value: f64) -> PluginResult<()> {
    let &(_, _, min, max, _) = fields(kind)
        .iter()
        .find(|field| field.0 == key)
        .ok_or_else(|| PluginError::invalid(format!("unknown field {kind}.{key}")))?;
    if !value.is_finite() {
        return Err(PluginError::invalid("expected a number"));
    }
    if !effects[kind].is_object() {
        return Err(PluginError::invalid("the object has no such component"));
    }
    let mut value = value.clamp(min, max);
    // A reverb zone keeps its outer edge beyond the inner one.
    if kind == "reverb_zone" {
        let zone = &effects[kind];
        let inner = zone["min_distance"].as_f64().unwrap_or(0.0);
        let outer = zone["max_distance"].as_f64().unwrap_or(max);
        match key {
            "min_distance" if value >= outer => value = (outer - 0.1).max(0.0),
            "max_distance" if value <= inner => value = inner + 0.1,
            _ => {}
        }
    }
    effects[kind][key] = json!(value);
    Ok(())
}

impl AudioEffects {
    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let parts: Vec<&str> = event.action.split('/').collect();
        let id = |text: &str| -> PluginResult<u64> {
            text.parse()
                .map_err(|_| PluginError::invalid("bad object id"))
        };
        match parts.as_slice() {
            ["remove", object, kind] => {
                host::call(
                    "project_session.remove_audio_component",
                    json!({"id": id(object)?, "kind": kind}),
                )?;
            }
            ["set", object, kind, key] => {
                let object = id(object)?;
                let value = event
                    .value
                    .as_f64()
                    .ok_or_else(|| PluginError::invalid("expected a number"))?;
                let context = host::call("project_session.audio_effects", json!({ "id": object }))?;
                let mut effects = context["effects"].clone();
                edit(&mut effects, kind, key, value)?;
                host::call(
                    "project_session.set_audio_effects",
                    json!({"id": object, "effects": effects}),
                )?;
            }
            _ => {
                return Err(PluginError::invalid(format!(
                    "unknown action {}",
                    event.action
                )))
            }
        }
        Ok(())
    }
}

impl Plugin for AudioEffects {
    fn describe() -> Description {
        let mut description = Description::new().panel(PANEL, "Аудиокомпоненты (WASM)");
        for (kind, title, icon) in COMPONENTS {
            description =
                description.menu(MenuEntry::new(MENU, title, &format!("add_{kind}")).icon(icon));
        }
        description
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
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            // Add Component › Аудио: on the selected objects.
            "menu" => {
                let action = input
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PluginError::invalid("menu expects an action"))?;
                let kind = action
                    .strip_prefix("add_")
                    .filter(|kind| COMPONENTS.iter().any(|(known, _, _)| known == kind))
                    .ok_or_else(|| PluginError::invalid(format!("unknown action {action}")))?;
                host::call(
                    "project_session.add_audio_component",
                    json!({ "kind": kind }),
                )?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(AudioEffects);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "id": 4,
            "effects": {
                "listener": true,
                "echo": {"delay_ms": 500.0, "decay": 0.5, "dry": 1.0, "wet": 1.0},
                "reverb_zone": {"min_distance": 10.0, "max_distance": 15.0, "room": 0.6,
                    "decay_time": 2.5, "damping": 0.5}
            },
            "source": false,
            "listener_elsewhere": null,
            "playing": false
        })
    }

    #[test]
    fn shows_components_and_edits_through_project_commands() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(match name {
                "project_session.audio_effects" => context(),
                _ => Value::Null,
            })
        });
        let mut plugin = AudioEffects;
        let panel = plugin
            .invoke(
                "ui_panel",
                json!({"panel": "section", "context": context()}),
            )
            .unwrap();
        let text = panel.to_string();
        for title in ["Audio Listener", "Audio Echo Filter", "Audio Reverb Zone"] {
            assert!(text.contains(title), "{title}");
        }
        assert!(!text.contains("Low Pass"));
        let event = |action: &str, value: Value| json!({"panel": "section", "action": action, "value": value});
        plugin
            .invoke("ui_event", event("set/4/echo/delay_ms", json!(5000.0)))
            .unwrap();
        // The inner zone edge stays inside the outer one.
        plugin
            .invoke(
                "ui_event",
                event("set/4/reverb_zone/min_distance", json!(40.0)),
            )
            .unwrap();
        plugin
            .invoke("ui_event", event("remove/4/echo", Value::Null))
            .unwrap();
        plugin
            .invoke("menu", json!({"action": "add_low_pass"}))
            .unwrap();
        assert!(plugin
            .invoke("menu", json!({"action": "add_flanger"}))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("set/4/low_pass/cutoff", json!(100.0)))
            .is_err());
        let calls = calls.borrow();
        let writes: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.audio_effects")
            .collect();
        assert_eq!(writes[0].1["effects"]["echo"]["delay_ms"], 1000.0);
        assert_eq!(writes[1].1["effects"]["reverb_zone"]["min_distance"], 14.9);
        assert_eq!(
            writes[2],
            &(
                "project_session.remove_audio_component".to_owned(),
                json!({"id": 4, "kind": "echo"})
            )
        );
        assert_eq!(writes[3].1, json!({"kind": "low_pass"}));
        mock::clear();
    }

    #[test]
    fn adds_from_the_audio_page_of_add_component() {
        let description = AudioEffects::describe();
        assert_eq!(description.menus.len(), 8);
        assert!(description
            .menus
            .iter()
            .all(|entry| entry.menu == "Компонент/Аудио"));
        let empty = AudioEffects
            .invoke("ui_panel", json!({"panel": "section", "context": null}))
            .unwrap();
        assert_eq!(empty, json!({"type": "column", "children": []}));
    }
}
