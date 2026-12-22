//! The Profiler window (Unity's Profiler, simplified): charts of editor
//! frame time and game simulation time over the last frames, averages,
//! render statistics of the drawn view and scene counts. Data comes from
//! `project_session.profiler`; recording can be paused and cleared.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "profiler";
const CONTEXT: &str = "project_session.profiler";
/// 60 FPS frame budget, milliseconds.
const BUDGET: f32 = 1000.0 / 60.0;

#[derive(Default)]
struct Profiler;

fn number(value: &Value, pointer: &str) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn series(value: &Value, key: &str) -> Vec<f32> {
    value[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .map(|value| value as f32)
        .collect()
}

/// A chart scale with headroom, at least `floor`.
fn ceiling(values: &[f32], floor: f32) -> f32 {
    let top = values.iter().copied().fold(0.0_f32, f32::max);
    (top * 1.15).max(floor)
}

fn row(text: &str, value: String) -> Ui {
    Ui::property(text, [Ui::label(value)])
}

fn panel(context: &Value) -> Ui {
    if context.is_null() {
        return Ui::hint("Нет данных профайлера.");
    }
    let recording = context["recording"].as_bool().unwrap_or(true);
    let frames = series(context, "frame_ms");
    let game = series(context, "game_ms");
    let latest = &context["latest"];
    let playing = latest["playing"].as_bool().unwrap_or(false);
    let gpu = latest["gpu_ms"]
        .as_f64()
        .map_or_else(|| "—".to_owned(), |ms| format!("{ms:.2} мс"));
    let mut rows = vec![
        Ui::row([
            if recording {
                Ui::button("Пауза", "record").selected(true)
            } else {
                Ui::button("Запись", "record")
            },
            Ui::button("Очистить", "clear"),
            Ui::label(if playing {
                "Игра идёт"
            } else {
                "Редактор"
            }),
        ]),
        row("FPS", format!("{:.0}", number(context, "/average/fps"))),
        row(
            "Кадр, мс",
            format!(
                "{:.1} · макс {:.1}",
                number(context, "/average/frame_ms"),
                number(context, "/max/frame_ms")
            ),
        ),
        Ui::plot(frames.iter().copied(), 0.0, ceiling(&frames, 33.4), 90.0).marker(BUDGET),
        row(
            "Игра, мс",
            format!(
                "{:.2} · макс {:.2} · тиков {}",
                number(context, "/average/game_ms"),
                number(context, "/max/game_ms"),
                number(context, "/latest/ticks")
            ),
        ),
        Ui::plot(game.iter().copied(), 0.0, ceiling(&game, 2.0), 70.0),
        Ui::heading("Рендер"),
        row(
            "Draw calls",
            format!(
                "{} (тени: {})",
                number(context, "/latest/draw_calls"),
                number(context, "/latest/shadow_draw_calls")
            ),
        ),
        row(
            "Видимо / всего",
            format!(
                "{} / {}",
                number(context, "/latest/visible"),
                number(context, "/latest/submitted")
            ),
        ),
        row(
            "CPU, мс",
            format!(
                "отсеч. {:.2} · запись {:.2}",
                number(context, "/latest/cull_ms"),
                number(context, "/latest/encode_ms")
            ),
        ),
        row("GPU", gpu),
        Ui::heading("Сцена"),
        row("Объекты", format!("{}", number(context, "/scene/objects"))),
        row(
            "Скрипты / тела",
            format!(
                "{} / {}",
                number(context, "/scene/scripts"),
                number(context, "/scene/bodies")
            ),
        ),
        row(
            "Свет / звук",
            format!(
                "{} / {}",
                number(context, "/scene/lights"),
                number(context, "/scene/audio_sources")
            ),
        ),
        row(
            "Частицы",
            format!(
                "{} сист. · сейчас {}",
                number(context, "/scene/particle_systems"),
                number(context, "/latest/particles")
            ),
        ),
    ];
    rows.push(Ui::hint(
        "Последние 300 кадров редактора и игры, когда она идёт. Жёлтая линия — 16,7 мс (60 FPS). \
         «Игра» — фиксированные тики: скрипты и физика. Рендер — окно «Сцена», во время игры — окно «Игра».",
    ));
    Ui::column(rows)
}

impl Plugin for Profiler {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "Профайлер", CONTEXT)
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
                match event.action.as_str() {
                    "record" => {
                        let context = host::call(CONTEXT, json!({}))?;
                        let recording = context["recording"].as_bool().unwrap_or(true);
                        host::call(
                            "project_session.profiler_settings",
                            json!({ "recording": !recording }),
                        )?;
                    }
                    "clear" => {
                        host::call("project_session.clear_profiler", json!({}))?;
                    }
                    other => return Err(PluginError::invalid(format!("unknown action {other}"))),
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(Profiler);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "recording": true, "count": 3,
            "latest": {"frame_ms": 20.0, "game_ms": 1.5, "ticks": 1, "playing": true,
                "submitted": 40, "visible": 31, "draw_calls": 12, "shadow_draw_calls": 5,
                "cull_ms": 0.1, "encode_ms": 0.4, "gpu_ms": null, "particles": 77},
            "average": {"frame_ms": 16.0, "fps": 62.5, "game_ms": 1.2, "draw_calls": 12.0},
            "max": {"frame_ms": 20.0, "game_ms": 1.5},
            "frame_ms": [12.0, 16.0, 20.0], "game_ms": [1.0, 1.1, 1.5],
            "scene": {"objects": 55, "scripts": 5, "bodies": 40, "lights": 1,
                "particle_systems": 3, "audio_sources": 4}
        })
    }

    #[test]
    fn renders_charts_and_statistics() {
        let text = serde_json::to_string(&panel(&context())).unwrap();
        for part in [
            "\"plot\"",
            "62",
            "12 (тени: 5)",
            "31 / 40",
            "сейчас 77",
            "Игра идёт",
            "—",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(serde_json::to_string(&panel(&Value::Null))
            .unwrap()
            .contains("Нет данных"));
        assert_eq!(ceiling(&[], 33.4), 33.4);
        assert!(ceiling(&[100.0], 33.4) > 100.0);
    }

    #[test]
    fn record_toggles_and_clear_calls_the_host() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == CONTEXT {
                context()
            } else {
                Value::Null
            })
        });
        let mut plugin = Profiler;
        for action in ["record", "clear"] {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": null}),
                )
                .unwrap();
        }
        assert!(plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "x", "value": null})
            )
            .is_err());
        let sent = sent.borrow();
        assert_eq!(
            sent[1],
            (
                "project_session.profiler_settings".into(),
                json!({"recording": false})
            )
        );
        assert_eq!(sent[2].0, "project_session.clear_profiler");
        mock::clear();
    }
}
