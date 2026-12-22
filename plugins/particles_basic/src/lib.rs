//! A WASM provider of the Inspector's `particles_section` role: the
//! Particle System of the selected object (Unity's Particle System,
//! simplified). Presets, shape, emission, motion, size and colour over
//! life, edited through `project_session.set_particles`. Scripts drive it
//! with `ctx.emit_particles = N`, `ctx.play_particles` and
//! `ctx.stop_particles`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PRESET: &str = "— пресет —";
const SHAPES: [(&str, &str); 3] = [
    ("billboard", "Квадрат к камере"),
    ("cube", "Куб"),
    ("sphere", "Сфера"),
];
const BLENDS: [(&str, &str); 2] = [("alpha", "Прозрачность"), ("additive", "Свет")];
const NONE: &str = "— нет —";
const PRESETS: [&str; 6] = ["Огонь", "Искры", "Дым", "Магия", "Снег", "Взрыв"];

#[derive(Default)]
struct ParticlesSection;

fn number(value: &Value, pointer: &str, fallback: f64) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(fallback)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn color(value: &Value, key: &str) -> [f32; 4] {
    let mut color = [1.0; 4];
    for (index, channel) in color.iter_mut().enumerate() {
        *channel = number(value, &format!("/{key}/{index}"), 1.0) as f32;
    }
    color
}

/// Complete settings of a preset (fields not listed use engine defaults).
fn preset(name: &str) -> Option<Value> {
    Some(match name {
        "Огонь" => json!({"shape": "billboard", "rate": 40.0, "lifetime": 1.2, "speed": 1.5,
            "spread_degrees": 15.0, "gravity": -0.1, "size": [0.6, 0.15],
            "color_start": [1.0, 0.6, 0.15, 0.9], "color_end": [0.9, 0.1, 0.02, 0.0],
            "brightness": 2.0, "max_particles": 200, "looping": true, "blend": "additive"}),
        "Искры" => json!({"shape": "billboard", "rate": 60.0, "lifetime": 0.8, "speed": 6.0,
            "spread_degrees": 35.0, "gravity": 1.0, "size": [0.1, 0.03],
            "color_start": [1.0, 0.9, 0.5, 1.0], "color_end": [1.0, 0.4, 0.1, 0.0],
            "brightness": 6.0, "max_particles": 300, "looping": true, "blend": "additive"}),
        "Дым" => json!({"shape": "billboard", "rate": 12.0, "lifetime": 4.0, "speed": 0.8,
            "spread_degrees": 20.0, "gravity": -0.03, "size": [0.5, 2.0],
            "color_start": [0.45, 0.45, 0.48, 0.5], "color_end": [0.2, 0.2, 0.22, 0.0],
            "brightness": 1.0, "max_particles": 120, "looping": true}),
        "Магия" => json!({"shape": "billboard", "rate": 30.0, "lifetime": 2.0, "speed": 1.2,
            "spread_degrees": 180.0, "gravity": -0.05, "size": [0.3, 0.05],
            "color_start": [0.5, 0.7, 1.0, 1.0], "color_end": [0.8, 0.3, 1.0, 0.0],
            "brightness": 3.0, "max_particles": 200, "looping": true, "world_space": false,
            "blend": "additive"}),
        "Снег" => json!({"shape": "billboard", "rate": 40.0, "lifetime": 6.0, "speed": 0.5,
            "spread_degrees": 180.0, "gravity": 0.05, "size": [0.08, 0.08],
            "color_start": [1.0, 1.0, 1.0, 1.0], "color_end": [0.85, 0.9, 1.0, 0.4],
            "brightness": 1.2, "max_particles": 400, "looping": true}),
        "Взрыв" => json!({"shape": "cube", "rate": 0.0, "burst": 150, "lifetime": 1.0,
            "speed": 8.0, "spread_degrees": 180.0, "gravity": 0.6, "size": [0.25, 0.1],
            "color_start": [1.0, 0.85, 0.3, 1.0], "color_end": [0.7, 0.1, 0.0, 0.0],
            "brightness": 5.0, "max_particles": 300, "looping": false}),
        _ => return None,
    })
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
    let shape = settings["shape"].as_str().unwrap_or("billboard");
    let shape_name = SHAPES
        .iter()
        .find(|(key, _)| *key == shape)
        .map_or(SHAPES[0].1, |(_, name)| name);
    let looping = flag(settings, "looping");
    let slider = |text: &str, field: &str, fallback: f64, min: f64, max: f64| {
        Ui::property(
            text,
            [Ui::slider(
                "",
                number(settings, &format!("/{field}"), fallback),
                min,
                max,
                &action(field),
            )],
        )
    };
    let mut rows = vec![
        Ui::property(
            "Пресет",
            [Ui::select(
                "",
                PRESET,
                std::iter::once(PRESET)
                    .chain(PRESETS)
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                &action("preset"),
            )],
        ),
        Ui::property("", [Ui::button("⟳ Перезапустить", &action("restart"))]),
        Ui::property(
            "Форма",
            [Ui::select(
                "",
                shape_name,
                SHAPES
                    .iter()
                    .map(|(_, name)| (*name).to_owned())
                    .collect::<Vec<_>>(),
                &action("shape"),
            )],
        ),
        Ui::property("Повтор", [Ui::checkbox("", looping, &action("looping"))]),
    ];
    if shape == "billboard" {
        let image = settings["texture"].as_str().unwrap_or_default();
        let mut images = vec![NONE.to_owned()];
        images.extend(
            context["images"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(500)
                .map(str::to_owned),
        );
        rows.push(Ui::property(
            "Картинка",
            [Ui::select(
                "",
                if image.is_empty() { NONE } else { image },
                images,
                &action("texture"),
            )],
        ));
        if image.is_empty() {
            rows.push(Ui::property(
                "Мягкий край",
                [Ui::checkbox(
                    "",
                    settings["soft_edges"].as_bool().unwrap_or(true),
                    &action("soft_edges"),
                )],
            ));
        }
    }
    let blend = settings["blend"].as_str().unwrap_or("alpha");
    let blend_name = BLENDS
        .iter()
        .find(|(key, _)| *key == blend)
        .map_or(BLENDS[0].1, |(_, name)| name);
    rows.push(Ui::property(
        "Смешивание",
        [Ui::select(
            "",
            blend_name,
            BLENDS
                .iter()
                .map(|(_, name)| (*name).to_owned())
                .collect::<Vec<_>>(),
            &action("blend"),
        )],
    ));
    if looping {
        rows.push(slider("Частиц/сек", "rate", 20.0, 0.0, 300.0));
    }
    rows.extend([
        Ui::property(
            "Вспышка",
            [Ui::number(
                "",
                number(settings, "/burst", 0.0),
                1.0,
                &action("burst"),
            )],
        ),
        slider("Жизнь, с", "lifetime", 2.0, 0.1, 10.0),
        slider("Скорость", "speed", 2.0, 0.0, 20.0),
        slider("Разброс, °", "spread_degrees", 25.0, 0.0, 180.0),
        slider("Гравитация", "gravity", 0.0, -2.0, 2.0),
        Ui::property(
            "Размер",
            [Ui::vector(
                [
                    number(settings, "/size/0", 0.2),
                    number(settings, "/size/1", 0.05),
                ],
                0.01,
                &action("size"),
            )],
        ),
        Ui::property(
            "Цвет: начало",
            [Ui::color(
                "",
                color(settings, "color_start"),
                &action("color_start"),
            )],
        ),
        Ui::property(
            "Цвет: конец",
            [Ui::color(
                "",
                color(settings, "color_end"),
                &action("color_end"),
            )],
        ),
        slider("Яркость", "brightness", 1.0, 0.0, 8.0),
        Ui::property(
            "Макс. частиц",
            [Ui::number(
                "",
                number(settings, "/max_particles", 300.0),
                5.0,
                &action("max_particles"),
            )],
        ),
        Ui::property(
            "При запуске",
            [Ui::checkbox(
                "",
                flag(settings, "play_on_start"),
                &action("play_on_start"),
            )],
        ),
        Ui::property(
            "В мире",
            [Ui::checkbox(
                "",
                flag(settings, "world_space"),
                &action("world_space"),
            )],
        ),
        Ui::hint(
            "Вспышка — сколько частиц сразу при старте. Размер — в начале (X) и в конце (Y) жизни. Непрозрачность — четвёртое число цвета: в конце 0 — частица тает. «Мягкий край»: круглая точка вместо квадрата. Смешивание «Свет» прибавляет цвет к тому, что позади: огонь, искры, магия. «В мире»: частицы не следуют за объектом. Частицы летят вдоль оси +Y объекта. В сцене видны, пока объект выбран (как в Unity), в игре — всегда. В скрипте: ctx.emit_particles = 30; ctx.play_particles = true; ctx.stop_particles = true.",
        ),
    ]);
    Ui::component(
        &format!("particles/{id}"),
        "Particle System",
        "particles",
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
    let numbers = |count: usize| -> PluginResult<Vec<f64>> {
        let list: Vec<f64> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .filter(|value| value.is_finite())
            .collect();
        if list.len() == count {
            Ok(list)
        } else {
            Err(PluginError::invalid(format!(
                "{field} expects {count} numbers"
            )))
        }
    };
    match field {
        "preset" => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("preset expects a name"))?;
            if name == PRESET {
                return Ok(());
            }
            let mut fresh = preset(name)
                .ok_or_else(|| PluginError::invalid(format!("unknown preset {name}")))?;
            // A preset keeps whether the system starts with the game.
            fresh["play_on_start"] = settings
                .get("play_on_start")
                .cloned()
                .unwrap_or(json!(true));
            *settings = fresh;
        }
        "shape" => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("shape expects a name"))?;
            let (key, _) = SHAPES
                .iter()
                .find(|(key, label)| *label == name || *key == name)
                .ok_or_else(|| PluginError::invalid(format!("unknown shape {name}")))?;
            settings["shape"] = json!(key);
        }
        "blend" => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("blend expects a name"))?;
            let (key, _) = BLENDS
                .iter()
                .find(|(key, label)| *label == name || *key == name)
                .ok_or_else(|| PluginError::invalid(format!("unknown blending {name}")))?;
            settings["blend"] = json!(key);
        }
        "texture" => {
            let path = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("texture expects an image"))?;
            settings["texture"] = json!(if path == NONE { "" } else { path });
        }
        "burst" | "max_particles" => {
            let count = as_number()?.round().clamp(0.0, 2000.0) as u64;
            settings[field] = json!(if field == "max_particles" {
                count.max(1)
            } else {
                count
            });
        }
        "rate" | "lifetime" | "speed" | "spread_degrees" | "gravity" | "brightness" => {
            settings[field] = json!(as_number()?)
        }
        "size" => {
            // The vector widget sends one axis: {"axis": i, "value": x}.
            let size = if let Some(axis) = value.get("axis").and_then(Value::as_u64) {
                let number = value["value"]
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| PluginError::invalid("size expects a number"))?;
                let mut size = [
                    settings["size"][0].as_f64().unwrap_or(0.2),
                    settings["size"][1].as_f64().unwrap_or(0.05),
                ];
                *size
                    .get_mut(axis as usize)
                    .ok_or_else(|| PluginError::invalid("size: bad axis"))? = number;
                size.to_vec()
            } else {
                numbers(2)?
            };
            settings["size"] = json!([size[0].clamp(0.0, 10.0), size[1].clamp(0.0, 10.0)]);
        }
        "color_start" | "color_end" => {
            let mut rgba = numbers(4).or_else(|_| numbers(3))?;
            rgba.resize(4, 1.0);
            settings[field] = json!(rgba
                .iter()
                .map(|value| value.clamp(0.0, 1.0))
                .collect::<Vec<_>>());
        }
        "looping" | "play_on_start" | "world_space" | "soft_edges" => {
            settings[field] = json!(as_flag()?)
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(())
}

impl Plugin for ParticlesSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Частицы (WASM)")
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
                if field == "restart" {
                    return call("restart_particles", json!({}));
                }
                let primary = host::call("project_session.particles", json!({ "id": id }))?;
                for id in targets(&primary, id) {
                    if field == "remove" {
                        call("remove_particles", json!({ "id": id }))?;
                        continue;
                    }
                    let context = host::call("project_session.particles", json!({ "id": id }))?;
                    let mut settings = context
                        .get("settings")
                        .filter(|settings| settings.is_object())
                        .cloned()
                        .ok_or_else(|| PluginError::invalid("the object has no particle system"))?;
                    apply(&mut settings, field, &event.value)?;
                    call("set_particles", json!({"id": id, "settings": settings}))?;
                }
                // A new preset or shape shows from the start.
                if matches!(field, "preset" | "shape" | "looping" | "burst") {
                    call("restart_particles", json!({}))?;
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

axiom_plugin!(ParticlesSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn settings() -> Value {
        json!({"shape": "billboard", "rate": 20.0, "burst": 0, "lifetime": 2.0, "speed": 2.0,
            "spread_degrees": 25.0, "gravity": 0.0, "size": [0.2, 0.05],
            "color_start": [1.0, 0.85, 0.4, 1.0], "color_end": [1.0, 0.3, 0.1, 1.0],
            "brightness": 1.0, "max_particles": 300, "looping": true, "play_on_start": true,
            "world_space": true, "texture": "", "soft_edges": true, "blend": "alpha"})
    }

    fn context() -> Value {
        json!({"id": 4, "settings": settings(), "selection": [4, 6],
            "images": ["Textures/leaf.png"]})
    }

    fn text(ui: &Ui) -> String {
        serde_json::to_string(ui).unwrap()
    }

    #[test]
    fn one_axis_of_the_size_is_edited() {
        let mut edited = settings();
        apply(&mut edited, "size", &json!({"axis": 1, "value": 0.3})).unwrap();
        assert_eq!(edited["size"], json!([0.2, 0.3]));
        apply(&mut edited, "size", &json!({"axis": 0, "value": 50.0})).unwrap();
        assert_eq!(edited["size"][0], 10.0, "clamped");
        assert!(apply(&mut edited, "size", &json!({"axis": 2, "value": 1.0})).is_err());
    }

    #[test]
    fn images_soft_edges_and_blending_are_edited() {
        let mut edited = settings();
        apply(&mut edited, "texture", &json!("Textures/leaf.png")).unwrap();
        apply(&mut edited, "blend", &json!("Свет")).unwrap();
        apply(&mut edited, "soft_edges", &json!(false)).unwrap();
        assert_eq!(edited["texture"], "Textures/leaf.png");
        assert_eq!(
            (&edited["blend"], &edited["soft_edges"]),
            (&json!("additive"), &json!(false))
        );
        // With an image the edge is the image's.
        let mut shown = context();
        assert!(text(&section(&shown)).contains("soft_edges/4"));
        shown["settings"] = edited.clone();
        let ui = text(&section(&shown));
        assert!(ui.contains("Textures/leaf.png") && !ui.contains("soft_edges/4"));
        shown["settings"]["shape"] = json!("cube");
        let ui = text(&section(&shown));
        assert!(ui.contains("blend/4") && !ui.contains("texture/4"));
        apply(&mut edited, "texture", &json!(NONE)).unwrap();
        assert_eq!(edited["texture"], "");
        assert!(apply(&mut edited, "blend", &json!("нет такого")).is_err());
        assert!(apply(&mut edited, "texture", &json!(3)).is_err());
    }

    #[test]
    fn renders_the_system_and_nothing_without_one() {
        let ui = text(&section(&context()));
        for part in [
            "Particle System",
            "rate/4",
            "color_end/4",
            "restart/4",
            "Квадрат к камере",
            "Взрыв",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        let mut once = context();
        once["settings"]["looping"] = json!(false);
        assert!(!text(&section(&once)).contains("rate/4"));
        assert_eq!(section(&json!({"id": 4, "settings": null})), Ui::column([]));
    }

    #[test]
    fn presets_are_valid_and_edits_reach_every_selected_object() {
        for name in PRESETS {
            let mut value = settings();
            apply(&mut value, "preset", &json!(name)).unwrap();
            assert!(value["max_particles"].as_u64().unwrap() >= 1, "{name}");
            assert_eq!(value["play_on_start"], true);
        }
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == "project_session.particles" {
                let mut context = context();
                context["id"] = input["id"].clone();
                return Ok(context);
            }
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let mut plugin = ParticlesSection;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        for (action, value) in [
            ("speed/4", json!(5.0)),
            ("shape/4", json!("Сфера")),
            ("size/4", json!([1.0, 0.5])),
            ("color_start/4", json!([0.1, 0.2, 0.3, 1.0])),
            ("burst/4", json!(12.4)),
            ("restart/4", Value::Null),
            ("remove/4", Value::Null),
        ] {
            plugin.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(plugin
            .invoke("ui_event", event("speed/4", json!("fast")))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("shape/4", json!("cone")))
            .is_err());
        let sent = sent.borrow();
        let sets: Vec<&Value> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.set_particles")
            .map(|(_, input)| input)
            .collect();
        // Two selected objects per edit.
        assert_eq!(sets.len(), 10);
        assert_eq!(sets[0]["settings"]["speed"], 5.0);
        assert_eq!(sets[1]["id"], 6);
        assert_eq!(sets[2]["settings"]["shape"], "sphere");
        assert_eq!(sets[4]["settings"]["size"], json!([1.0, 0.5]));
        assert_eq!(sets[6]["settings"]["color_start"][2], 0.3);
        assert_eq!(sets[8]["settings"]["burst"], 12);
        assert!(sent
            .iter()
            .any(|(name, _)| name == "project_session.restart_particles"));
        assert_eq!(
            sent.iter()
                .filter(|(name, _)| name == "project_session.remove_particles")
                .count(),
            2
        );
        mock::clear();
    }
}
