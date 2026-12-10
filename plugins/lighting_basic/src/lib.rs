//! The Lighting window as a dock tab: the sun, environment, shadows and
//! post-processing of the scene, edited through `project_session.lighting`
//! and `project_session.set_lighting` (validated and undoable).
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "lighting";
const CONTEXT: &str = "project_session.lighting";

#[derive(Default)]
struct LightingWindow;

fn number(value: &Value, pointer: &str, fallback: f64) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(fallback)
}

fn flag(value: &Value, pointer: &str) -> bool {
    value
        .pointer(pointer)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn floats(value: &Value, len: usize) -> PluginResult<Vec<f64>> {
    let items = value
        .as_array()
        .filter(|items| items.len() >= len)
        .ok_or_else(|| PluginError::invalid(format!("expected {len} numbers")))?;
    items[..len]
        .iter()
        .map(|item| {
            item.as_f64()
                .filter(|item| item.is_finite())
                .ok_or_else(|| PluginError::invalid("expected numbers"))
        })
        .collect()
}

/// Settings Unity-like defaults ("Сбросить") restore.
fn defaults() -> Value {
    json!({
        "directional": {"direction": [0.6, 1.0, 0.4], "color": [0.9, 0.82, 0.72], "intensity": 3.0},
        "environment": {"enabled": false, "intensity": 1.0, "rotation_degrees": 0.0},
        "post": {"enabled": false, "bloom": true, "exposure_ev": 0.0, "threshold": 1.0, "strength": 0.55},
        "shadows": true,
        "local_lights": true,
        "normal_mapping": true
    })
}

fn panel(settings: &Value) -> Ui {
    if !settings.is_object() {
        return Ui::label("Нет открытого проекта");
    }
    let direction: Vec<f64> = (0..3)
        .map(|axis| number(settings, &format!("/directional/direction/{axis}"), 0.0))
        .collect();
    let color =
        |channel: usize| number(settings, &format!("/directional/color/{channel}"), 1.0) as f32;
    let post = flag(settings, "/post/enabled");
    let environment = flag(settings, "/environment/enabled");
    Ui::column([
        Ui::component(
            "sun",
            "Солнце",
            "light",
            [],
            [
                Ui::property(
                    "Направление",
                    [Ui::vector(direction, 0.01, "sun_direction")],
                ),
                Ui::property(
                    "Цвет",
                    [Ui::color(
                        "",
                        [color(0), color(1), color(2), 1.0],
                        "sun_color",
                    )],
                ),
                Ui::property(
                    "Интенсивность",
                    [Ui::slider(
                        "",
                        number(settings, "/directional/intensity", 3.0),
                        0.0,
                        8.0,
                        "sun_intensity",
                    )],
                ),
                Ui::property(
                    "Тени",
                    [Ui::checkbox("", flag(settings, "/shadows"), "shadows")],
                ),
            ],
        ),
        Ui::component(
            "environment",
            "Окружение",
            "sky",
            [],
            [
                Ui::property(
                    "Небо и отражения",
                    [Ui::checkbox("", environment, "environment")],
                ),
                Ui::property(
                    "Интенсивность",
                    [Ui::slider(
                        "",
                        number(settings, "/environment/intensity", 1.0),
                        0.0,
                        4.0,
                        "environment_intensity",
                    )],
                ),
                Ui::property(
                    "Поворот",
                    [Ui::slider(
                        "",
                        number(settings, "/environment/rotation_degrees", 0.0),
                        -180.0,
                        180.0,
                        "environment_rotation",
                    )],
                ),
            ],
        ),
        Ui::component(
            "post",
            "Пост-обработка",
            "camera",
            [],
            [
                Ui::property("Включена", [Ui::checkbox("", post, "post")]),
                Ui::property(
                    "Экспозиция (EV)",
                    [Ui::slider(
                        "",
                        number(settings, "/post/exposure_ev", 0.0),
                        -4.0,
                        4.0,
                        "exposure",
                    )],
                ),
                Ui::property(
                    "Bloom",
                    [Ui::checkbox("", flag(settings, "/post/bloom"), "bloom")],
                ),
                Ui::property(
                    "Порог bloom",
                    [Ui::slider(
                        "",
                        number(settings, "/post/threshold", 1.0),
                        0.1,
                        16.0,
                        "bloom_threshold",
                    )],
                ),
                Ui::property(
                    "Сила bloom",
                    [Ui::slider(
                        "",
                        number(settings, "/post/strength", 0.55),
                        0.0,
                        2.0,
                        "bloom_strength",
                    )],
                ),
            ],
        ),
        Ui::component(
            "quality",
            "Качество",
            "settings",
            [],
            [
                Ui::property(
                    "Точечные и прожекторы",
                    [Ui::checkbox(
                        "",
                        flag(settings, "/local_lights"),
                        "local_lights",
                    )],
                ),
                Ui::property(
                    "Карты нормалей",
                    [Ui::checkbox(
                        "",
                        flag(settings, "/normal_mapping"),
                        "normal_mapping",
                    )],
                ),
            ],
        ),
        Ui::button("Сбросить настройки освещения", "reset"),
        Ui::hint("Изменения отменяются через Ctrl+Z и сохраняются в проекте."),
    ])
}

/// Apply one panel action to the current settings.
fn apply(settings: &mut Value, action: &str, value: &Value) -> PluginResult<()> {
    let as_number = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid(format!("{action} expects a number")))
    };
    let as_flag = || {
        value
            .as_bool()
            .ok_or_else(|| PluginError::invalid(format!("{action} expects a boolean")))
    };
    let (pointer, new) = match action {
        "sun_direction" => ("/directional/direction", json!(floats(value, 3)?)),
        "sun_color" => {
            let channels = floats(value, 3)?;
            ("/directional/color", json!(channels))
        }
        "sun_intensity" => ("/directional/intensity", json!(as_number()?)),
        "shadows" => ("/shadows", json!(as_flag()?)),
        "environment" => ("/environment/enabled", json!(as_flag()?)),
        "environment_intensity" => ("/environment/intensity", json!(as_number()?)),
        "environment_rotation" => ("/environment/rotation_degrees", json!(as_number()?)),
        "post" => ("/post/enabled", json!(as_flag()?)),
        "exposure" => ("/post/exposure_ev", json!(as_number()?)),
        "bloom" => ("/post/bloom", json!(as_flag()?)),
        "bloom_threshold" => ("/post/threshold", json!(as_number()?)),
        "bloom_strength" => ("/post/strength", json!(as_number()?)),
        "local_lights" => ("/local_lights", json!(as_flag()?)),
        "normal_mapping" => ("/normal_mapping", json!(as_flag()?)),
        "reset" => {
            *settings = defaults();
            return Ok(());
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    };
    let slot = settings
        .pointer_mut(pointer)
        .ok_or_else(|| PluginError::invalid(format!("lighting has no {pointer}")))?;
    *slot = new;
    Ok(())
}

impl Plugin for LightingWindow {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Освещение", CONTEXT)
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let settings = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(panel(&settings))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                let mut settings = host::call(CONTEXT, json!({}))?;
                apply(&mut settings, &event.action, &event.value)?;
                host::call("project_session.set_lighting", settings).map(|_| Value::Null)
            }
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
        }
    }
}

axiom_plugin!(LightingWindow);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn event(action: &str, value: Value) -> Value {
        json!({"panel": PANEL, "action": action, "value": value})
    }

    #[test]
    fn describes_a_panel_with_lighting_context() {
        let description = LightingWindow::describe();
        assert_eq!(description.panels[0].context.as_deref(), Some(CONTEXT));
        assert_eq!(description.panels[0].title, "Освещение");
    }

    #[test]
    fn renders_settings_and_writes_changes() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == CONTEXT {
                return Ok(defaults());
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = LightingWindow;
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": defaults()}))
            .unwrap();
        let text = tree.to_string();
        for label in ["Солнце", "Окружение", "Пост-обработка", "sun_intensity"]
        {
            assert!(text.contains(label), "{label}");
        }
        assert!(plugin
            .invoke("ui_panel", json!({"panel": PANEL}))
            .unwrap()
            .to_string()
            .contains("Нет открытого проекта"));

        plugin
            .invoke("ui_event", event("sun_intensity", json!(5.5)))
            .unwrap();
        plugin
            .invoke("ui_event", event("sun_color", json!([1.0, 0.5, 0.25, 1.0])))
            .unwrap();
        plugin
            .invoke("ui_event", event("post", json!(true)))
            .unwrap();
        assert!(plugin
            .invoke("ui_event", event("sun_direction", json!([1.0])))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("shadows", json!(3)))
            .is_err());
        assert!(plugin.invoke("ui_event", event("nope", json!(1))).is_err());
        let sent = sent.borrow();
        assert_eq!(sent.len(), 3);
        assert!(sent
            .iter()
            .all(|(name, _)| name == "project_session.set_lighting"));
        assert_eq!(sent[0].1["directional"]["intensity"], 5.5);
        assert_eq!(sent[1].1["directional"]["color"], json!([1.0, 0.5, 0.25]));
        assert_eq!(sent[2].1["post"]["enabled"], true);
        mock::clear();
    }
}
