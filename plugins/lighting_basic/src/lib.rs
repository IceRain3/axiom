//! The Lighting window as a dock tab: the scene's light objects, the sky
//! and reflections, exposure and bloom, and quality switches. Lights are
//! objects (Directional, Point and Spot Light, edited in the Inspector);
//! scenes without them use the default sun shown here. Edits go through
//! `project_session.set_lighting` (validated and undoable).
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "lighting";
const CONTEXT: &str = "project_session.lighting_overview";
const AROUND: [(&str, &str); 2] = [("sky", "Небо сцены"), ("studio", "Студия")];
const REFLECTIONS: [(&str, &str); 4] = [
    ("off", "Только небо"),
    ("low", "Низкие"),
    ("medium", "Обычные"),
    ("high", "Высокие"),
];
const FOGS: [(&str, &str); 3] = [
    ("linear", "Линейный"),
    ("exponential", "Экспоненциальный"),
    ("exponential_squared", "Экспоненциальный, квадрат"),
];
const SMOOTH: [(u64, &str); 4] = [(0, "Нет"), (2, "2 точки"), (4, "4 точки"), (8, "8 точек")];
const KINDS: [(&str, &str, &str); 3] = [
    ("directional", "Directional Light", "солнце"),
    ("point", "Point Light", "лампа"),
    ("spot", "Spot Light", "прожектор"),
];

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

/// Settings "Сбросить" restores.
fn defaults() -> Value {
    json!({
        "directional": {"direction": [0.6, 1.0, 0.4], "color": [0.9, 0.82, 0.72], "intensity": 3.0},
        "environment": {"enabled": true, "intensity": 1.0, "rotation_degrees": 0.0, "source": "sky"},
        "post": {"enabled": false, "bloom": true, "exposure_ev": 0.0, "threshold": 1.0, "strength": 0.55},
        "fog": {"enabled": false, "kind": "exponential", "color": [0.5, 0.5, 0.5], "density": 0.01, "start": 0.0, "end": 300.0},
        "shadows": true,
        "local_lights": true,
        "normal_mapping": true,
        "antialiasing": 4
    })
}

fn slider(label: &str, value: f64, min: f64, max: f64, action: &str) -> Ui {
    Ui::property(label, [Ui::slider("", value, min, max, action)])
}

fn toggle(label: &str, value: bool, action: &str) -> Ui {
    Ui::property(label, [Ui::checkbox("", value, action)])
}

/// The light objects of the scene and buttons that create new ones.
fn lights_section(overview: &Value) -> Ui {
    let lights = overview["lights"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    if lights.is_empty() {
        rows.push(Ui::hint(
            "В сцене нет источников света — сцену освещает солнце по умолчанию (ниже). \
             Добавьте направленный свет, чтобы управлять солнцем как объектом.",
        ));
    }
    for light in &lights {
        let id = light["id"].as_u64().unwrap_or(0);
        let kind = light["kind"].as_str().unwrap_or("directional");
        let role = KINDS
            .iter()
            .find(|(key, ..)| *key == kind)
            .map_or("свет", |(.., role)| role);
        let mut state = format!("{role} · {:.1}", number(light, "/intensity", 0.0));
        if flag(light, "/ignored") {
            state.push_str(" · не используется");
        }
        rows.push(Ui::row([
            Ui::icon(&format!("{kind}_light")),
            Ui::button(
                light["name"].as_str().unwrap_or("Light"),
                &format!("select/{id}"),
            )
            .selected(flag(light, "/selected")),
            Ui::label(state),
        ]));
    }
    rows.push(Ui::row(
        KINDS
            .iter()
            .map(|(key, name, _)| Ui::button(format!("+ {name}"), &format!("add/{key}")))
            .collect::<Vec<_>>(),
    ));
    let title = match lights.len() {
        0 => "Источники света".to_owned(),
        count => format!("Источники света · {count}"),
    };
    Ui::component("lights", title, "light", [], rows)
}

/// The legacy sun of scenes without light objects.
fn default_sun(settings: &Value) -> Ui {
    let direction: Vec<f64> = (0..3)
        .map(|axis| number(settings, &format!("/directional/direction/{axis}"), 0.0))
        .collect();
    let color =
        |channel: usize| number(settings, &format!("/directional/color/{channel}"), 1.0) as f32;
    Ui::component(
        "sun",
        "Солнце по умолчанию",
        "directional_light",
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
            slider(
                "Интенсивность",
                number(settings, "/directional/intensity", 3.0),
                0.0,
                8.0,
                "sun_intensity",
            ),
            toggle("Тени", flag(settings, "/shadows"), "shadows"),
        ],
    )
}

/// The fog: far things go over into its colour.
fn fog(settings: &Value) -> Ui {
    let on = flag(settings, "/fog/enabled");
    let kind = settings["fog"]["kind"].as_str().unwrap_or("exponential");
    let mut rows = vec![toggle("Включён", on, "fog")];
    if on {
        let shown = FOGS.iter().find(|(key, _)| *key == kind);
        let shown = shown.map_or(FOGS[1].1, |(_, label)| label);
        let part = |at: usize| number(settings, &format!("/fog/color/{at}"), 0.5) as f32;
        rows.push(Ui::property(
            "Вид",
            [Ui::select("", shown, FOGS.map(|(_, label)| label.to_owned()), "fog_kind")
                .with_hint("Линейный — от одного расстояния до другого; экспоненциальный — везде одной густоты; квадрат — рядом чисто, дальше сразу густо")],
        ));
        rows.push(Ui::property(
            "Цвет",
            [Ui::color("", [part(0), part(1), part(2), 1.0], "fog_color")],
        ));
        if kind == "linear" {
            for (label, key, usual) in [("Начало, м", "start", 0.0), ("Конец, м", "end", 300.0)]
            {
                let value = number(settings, &format!("/fog/{key}"), usual);
                rows.push(Ui::property(
                    label,
                    [Ui::number("", value, 1.0, &format!("fog_{key}"))],
                ));
            }
        } else {
            let value = number(settings, "/fog/density", 0.01);
            rows.push(Ui::property(
                "Густота",
                [Ui::number("", value, 0.001, "fog_density")],
            ));
        }
    }
    Ui::component("fog", "Туман", "sky", [], rows)
}

fn panel(overview: &Value) -> Ui {
    let settings = &overview["settings"];
    if !settings.is_object() {
        return Ui::label("Нет открытого проекта");
    }
    let from_objects = flag(overview, "/from_objects");
    let mut children = vec![lights_section(overview)];
    if !from_objects {
        children.push(default_sun(settings));
    }
    let studio = settings["environment"]["source"] == "studio";
    let level = settings["environment"]["reflections"].as_str();
    let level = REFLECTIONS.iter().find(|(key, _)| Some(*key) == level);
    let level = level.map_or(REFLECTIONS[2].1, |(_, label)| label);
    let mut around = vec![
        toggle(
            "Включены",
            flag(settings, "/environment/enabled"),
            "environment",
        ),
        Ui::property(
            "Отражать",
            [Ui::select(
                "",
                AROUND[usize::from(studio)].1,
                AROUND.map(|(_, label)| label.to_owned()),
                "environment_source",
            )
            .with_hint("Что видно в блестящих предметах и какой свет идёт со всех сторон. Небо сцены — небо или цвет фона основной камеры; студия — комната с тремя лампами, для показа предметов")],
        ),
        slider(
            "Яркость",
            number(settings, "/environment/intensity", 1.0),
            0.0,
            4.0,
            "environment_intensity",
        ),
        Ui::property(
            "Отражения",
            [Ui::select(
                "",
                level,
                REFLECTIONS.map(|(_, label)| label.to_owned()),
                "environment_reflections",
            )
            .with_hint("Предметы, пол и лампы в блестящих поверхностях, пока они на экране. Игрок может выбрать своё: ctx.reflections")],
        ),
        slider(
            "Затенение отражений",
            number(settings, "/environment/occlusion", 1.0),
            0.0,
            1.0,
            "environment_occlusion",
        ),
    ];
    if studio {
        around.push(slider(
            "Поворот студии",
            number(settings, "/environment/rotation_degrees", 0.0),
            -180.0,
            180.0,
            "environment_rotation",
        ));
    }
    children.push(Ui::component(
        "environment",
        "Небо и отражения",
        "sky",
        [],
        around,
    ));
    children.push(fog(settings));
    let mut post = vec![
        toggle("Включена", flag(settings, "/post/enabled"), "post"),
        slider(
            "Экспозиция",
            number(settings, "/post/exposure_ev", 0.0),
            -4.0,
            4.0,
            "exposure",
        ),
        toggle("Bloom", flag(settings, "/post/bloom"), "bloom"),
    ];
    if flag(settings, "/post/bloom") {
        post.push(slider(
            "Порог bloom",
            number(settings, "/post/threshold", 1.0),
            0.1,
            16.0,
            "bloom_threshold",
        ));
        post.push(slider(
            "Сила bloom",
            number(settings, "/post/strength", 0.55),
            0.0,
            2.0,
            "bloom_strength",
        ));
    }
    children.push(Ui::component(
        "post",
        "Камера и пост-обработка",
        "post",
        [],
        post,
    ));
    let mut quality = vec![toggle(
        "Карты нормалей",
        flag(settings, "/normal_mapping"),
        "normal_mapping",
    )];
    let samples = settings["antialiasing"].as_u64().unwrap_or(4);
    let shown = SMOOTH.iter().find(|(count, _)| *count == samples);
    let shown = shown.map_or(SMOOTH[2].1, |(_, label)| label);
    quality.push(Ui::property(
        "Сглаживание краёв",
        [Ui::select("", shown, SMOOTH.map(|(_, label)| label.to_owned()), "antialiasing")
            .with_hint("MSAA: сколько точек у каждого пикселя на краях. Больше — ровнее и медленнее; если видеокарта столько не умеет, берётся меньше")],
    ));
    if !from_objects {
        quality.push(toggle(
            "Локальные огни сцены",
            flag(settings, "/local_lights"),
            "local_lights",
        ));
    }
    children.push(Ui::component("quality", "Качество", "quality", [], quality).collapsed());
    children.push(Ui::row([
        Ui::button("Сбросить настройки", "reset"),
        Ui::hint("Ctrl+Z отменяет изменения; всё сохраняется со сценой."),
    ]));
    Ui::column(children)
}

/// Apply one settings action to the current settings.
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
        "sun_direction" => {
            // The vector widget sends one axis: {"axis": i, "value": x}.
            let direction = if let Some(axis) = value.get("axis").and_then(Value::as_u64) {
                let mut direction = floats(&settings["directional"]["direction"], 3)
                    .unwrap_or_else(|_| vec![0.0, -1.0, 0.0]);
                let number = value["value"]
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| PluginError::invalid("expected a number"))?;
                *direction
                    .get_mut(axis as usize)
                    .ok_or_else(|| PluginError::invalid("bad axis"))? = number;
                direction
            } else {
                floats(value, 3)?
            };
            ("/directional/direction", json!(direction))
        }
        "sun_color" => ("/directional/color", json!(floats(value, 3)?)),
        "sun_intensity" => ("/directional/intensity", json!(as_number()?)),
        "shadows" => ("/shadows", json!(as_flag()?)),
        "environment" => ("/environment/enabled", json!(as_flag()?)),
        "environment_intensity" => ("/environment/intensity", json!(as_number()?)),
        "environment_occlusion" => ("/environment/occlusion", json!(as_number()?)),
        "environment_rotation" => ("/environment/rotation_degrees", json!(as_number()?)),
        "environment_reflections" => {
            let known = REFLECTIONS.iter().find(|(_, label)| value == label);
            let known = known.ok_or_else(|| PluginError::invalid("unknown reflections"))?;
            ("/environment/reflections", json!(known.0))
        }
        "environment_source" => {
            let known = AROUND.iter().find(|(_, label)| value == label);
            let known = known.ok_or_else(|| PluginError::invalid("unknown surroundings"))?;
            ("/environment/source", json!(known.0))
        }
        "post" => ("/post/enabled", json!(as_flag()?)),
        "exposure" => ("/post/exposure_ev", json!(as_number()?)),
        "bloom" => ("/post/bloom", json!(as_flag()?)),
        "bloom_threshold" => ("/post/threshold", json!(as_number()?)),
        "bloom_strength" => ("/post/strength", json!(as_number()?)),
        "fog" => ("/fog/enabled", json!(as_flag()?)),
        "fog_color" => ("/fog/color", json!(floats(value, 3)?)),
        "fog_density" => ("/fog/density", json!(as_number()?.clamp(0.0, 1.0))),
        "fog_start" => ("/fog/start", json!(as_number()?.max(0.0))),
        "fog_end" => ("/fog/end", json!(as_number()?.max(0.0))),
        "antialiasing" => {
            let known = SMOOTH.iter().find(|(_, label)| value == label);
            let known = known.ok_or_else(|| PluginError::invalid("unknown antialiasing"))?;
            ("/antialiasing", json!(known.0))
        }
        "fog_kind" => {
            let known = FOGS.iter().find(|(_, label)| value == label);
            let known = known.ok_or_else(|| PluginError::invalid("unknown kind of fog"))?;
            ("/fog/kind", json!(known.0))
        }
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

impl LightingWindow {
    fn event(&mut self, event: UiEvent) -> PluginResult {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        if let Some(id) = event.action.strip_prefix("select/") {
            let id: u64 = id
                .parse()
                .map_err(|_| PluginError::invalid("bad object id"))?;
            return host::call("project_session.select", json!({ "id": id })).map(|_| Value::Null);
        }
        if let Some(kind) = event.action.strip_prefix("add/") {
            if !KINDS.iter().any(|(key, ..)| *key == kind) {
                return Err(PluginError::invalid(format!("unknown light type {kind}")));
            }
            return host::call(
                "project_session.add_object",
                json!({ "type": format!("{kind}_light") }),
            )
            .map(|_| Value::Null);
        }
        let mut settings = host::call("project_session.lighting", json!({}))?;
        apply(&mut settings, &event.action, &event.value)?;
        host::call("project_session.set_lighting", settings).map(|_| Value::Null)
    }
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
                let overview = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(panel(&overview))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => self.event(parse(input)?),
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

    fn overview(lights: Value) -> Value {
        json!({
            "settings": defaults(),
            "from_objects": lights.as_array().is_some_and(|lights| !lights.is_empty()),
            "lights": lights,
        })
    }

    #[test]
    fn describes_a_panel_with_lighting_context() {
        let description = LightingWindow::describe();
        assert_eq!(description.panels[0].context.as_deref(), Some(CONTEXT));
        assert_eq!(description.panels[0].title, "Освещение");
    }

    #[test]
    fn shows_light_objects_or_the_default_sun() {
        let mut plugin = LightingWindow;
        let render = |plugin: &mut LightingWindow, context: Value| {
            plugin
                .invoke("ui_panel", json!({"panel": PANEL, "context": context}))
                .unwrap()
                .to_string()
        };
        let legacy = render(&mut plugin, overview(json!([])));
        assert!(legacy.contains("Солнце по умолчанию") && legacy.contains("sun_intensity"));
        assert!(legacy.contains("add/directional"));
        let lit = render(
            &mut plugin,
            overview(json!([{"id": 4, "name": "Sun", "kind": "directional",
                "intensity": 3.0, "ignored": false, "selected": true}])),
        );
        assert!(lit.contains("select/4") && lit.contains("Источники света · 1"));
        assert!(!lit.contains("sun_intensity"));
        assert!(render(&mut plugin, Value::Null).contains("Нет открытого проекта"));
        // The fog shows what its kind has, once it is on.
        let mut foggy = overview(json!([]));
        assert!(!render(&mut plugin, foggy.clone()).contains("fog_density"));
        apply(&mut foggy["settings"], "fog", &json!(true)).unwrap();
        assert!(render(&mut plugin, foggy.clone()).contains("fog_density"));
        apply(&mut foggy["settings"], "fog_kind", &json!("Линейный")).unwrap();
        apply(&mut foggy["settings"], "fog_end", &json!(80.0)).unwrap();
        let ui = render(&mut plugin, foggy.clone());
        assert!(ui.contains("fog_end") && !ui.contains("fog_density"));
        assert_eq!(foggy["settings"]["fog"]["kind"], "linear");
        assert_eq!(foggy["settings"]["fog"]["end"], 80.0);
        assert!(apply(&mut foggy["settings"], "fog_kind", &json!("x")).is_err());
        apply(&mut foggy["settings"], "antialiasing", &json!("8 точек")).unwrap();
        assert_eq!(foggy["settings"]["antialiasing"], 8);
        assert!(render(&mut plugin, foggy).contains("8 точек"));
    }

    #[test]
    fn edits_settings_selects_and_adds_lights() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == "project_session.lighting" {
                return Ok(defaults());
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = LightingWindow;
        plugin
            .invoke("ui_event", event("exposure", json!(1.5)))
            .unwrap();
        plugin
            .invoke("ui_event", event("sun_color", json!([1.0, 0.5, 0.25, 1.0])))
            .unwrap();
        plugin
            .invoke("ui_event", event("select/4", json!(null)))
            .unwrap();
        plugin
            .invoke("ui_event", event("add/spot", json!(null)))
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event("sun_direction", json!({"axis": 1, "value": -2.0})),
            )
            .unwrap();
        assert!(plugin
            .invoke("ui_event", event("add/area", json!(null)))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("shadows", json!(3)))
            .is_err());
        let sent = sent.borrow();
        assert_eq!(sent[0].1["post"]["exposure_ev"], 1.5);
        assert_eq!(sent[1].1["directional"]["color"], json!([1.0, 0.5, 0.25]));
        assert_eq!(sent[2], ("project_session.select".into(), json!({"id": 4})));
        assert_eq!(
            sent[3],
            (
                "project_session.add_object".into(),
                json!({"type": "spot_light"})
            )
        );
        assert_eq!(
            sent[4].1["directional"]["direction"],
            json!([0.6, -2.0, 0.4]),
            "one axis from the vector widget"
        );
        mock::clear();
    }
}
