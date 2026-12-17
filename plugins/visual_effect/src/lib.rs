//! A WASM provider of the Inspector's `visual_effect_section` role: Unity's
//! Visual Effect — GPU-simulated particles. Without a node graph: the
//! Spawn, Initialize, Update and Output blocks are edited as settings,
//! with presets.
use axiom_plugin_sdk::form::{choice, color, integer, number, pair, slider, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Visual Effect (WASM)";
const KIND: &str = "visual_effect";
const CONTEXT: &str = "project_session.visual_effect";
const TITLE: &str = "Visual Effect";
const ICON: &str = "vfx";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Эффекты";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[
    "preset",
    "shape",
    "capacity",
    "burst",
    "looping",
    "world_space",
];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"capacity": 20000, "rate": 2000.0, "burst": 0, "looping": true, "play_on_start": true, "shape": "sphere", "radius": 0.5, "angle": 25.0, "box_size": [1.0, 1.0, 1.0], "lifetime": [1.0, 2.0], "speed": [0.2, 0.8], "gravity": [0.0, 0.0, 0.0], "drag": 1.0, "turbulence": 0.5, "frequency": 1.0, "swirl": 0.0, "color_start": [0.4, 0.7, 1.0, 1.0], "color_end": [0.8, 0.3, 1.0, 0.0], "brightness": 2.0, "size": [0.06, 0.0], "world_space": true, "blend": "additive"})
}

const FIELDS: &[Field] = &[
    integer("capacity", "Ёмкость", 1.0, 131072.0),
    toggle("looping", "Повтор"),
    number("rate", "Частиц/сек", 10.0, 0.0, 1000000.0)
        .when(|settings| settings["looping"] != false),
    integer("burst", "Вспышка", 0.0, 131072.0),
    toggle("play_on_start", "При запуске"),
    choice("shape", "Форма", SPAWN_SHAPES),
    number("radius", "Радиус, м", 0.05, 0.0, 1000.0)
        .when(|settings| settings["shape"] == "sphere" || settings["shape"] == "cone"),
    slider("angle", "Угол, °", 0.0, 180.0).when(|settings| settings["shape"] == "cone"),
    vector("box_size", "Коробка", 0.1, 0.0, 1000.0).when(|settings| settings["shape"] == "box"),
    pair("lifetime", "Жизнь, с", 0.05, 0.01, 60.0),
    pair("speed", "Скорость", 0.05, 0.0, 1000.0),
    vector("gravity", "Гравитация", 0.1, -1000.0, 1000.0),
    slider("drag", "Торможение", 0.0, 10.0),
    slider("turbulence", "Шум", 0.0, 20.0),
    slider("frequency", "Частота", 0.0, 10.0),
    slider("swirl", "Вихрь", -10.0, 10.0),
    color("color_start", "Цвет: начало", true),
    color("color_end", "Цвет: конец", true),
    slider("brightness", "Яркость", 0.0, 20.0),
    pair("size", "Размер", 0.01, 0.0, 100.0),
    toggle("world_space", "В мире"),
    choice("blend", "Смешивание", BLENDS),
];

const HINT: &str = "Частицы считаются на видеокарте (до 131 072 на эффект, до 16 эффектов в сцене). Блоки как в VFX Graph: появление (ёмкость, поток, вспышка), начало (форма, жизнь и скорость: мин X — макс Y), обновление (гравитация, торможение, шум, вихрь вокруг оси Y объекта), вывод (цвет и размер: в начале X и в конце Y жизни, яркость). Графа узлов пока нет. В сцене играет всегда, в игре — с игровым временем.";
const BLENDS: &[(&str, &str)] = &[("alpha", "Прозрачный"), ("additive", "Аддитивный")];

const SPAWN_SHAPES: &[(&str, &str)] = &[
    ("point", "Точка"),
    ("sphere", "Сфера"),
    ("cone", "Конус"),
    ("box", "Коробка"),
];
const PRESET: &str = "— пресет —";
const PRESETS: [&str; 6] = [
    "Светлячки",
    "Галактика",
    "Фонтан",
    "Снегопад",
    "Магическая сфера",
    "Искры",
];

/// A preset's settings (fields not listed take the engine's defaults).
fn preset(name: &str) -> Option<Value> {
    Some(match name {
        "Светлячки" => json!({"capacity": 2000, "rate": 120.0, "shape": "box",
            "box_size": [8.0, 3.0, 8.0], "lifetime": [3.0, 6.0], "speed": [0.0, 0.2],
            "drag": 0.8, "turbulence": 1.5, "frequency": 0.6,
            "color_start": [1.0, 0.9, 0.3, 1.0], "color_end": [0.6, 1.0, 0.3, 0.0],
            "brightness": 4.0, "size": [0.08, 0.04]}),
        "Галактика" => json!({"capacity": 60000, "rate": 12000.0, "shape": "sphere",
            "radius": 3.0, "lifetime": [3.0, 5.0], "speed": [0.0, 0.1], "drag": 0.2,
            "turbulence": 0.3, "frequency": 1.0, "swirl": 1.2,
            "color_start": [0.5, 0.6, 1.0, 1.0], "color_end": [1.0, 0.4, 0.8, 0.0],
            "brightness": 2.5, "size": [0.04, 0.0], "world_space": false}),
        "Фонтан" => json!({"capacity": 20000, "rate": 4000.0, "shape": "cone", "radius": 0.1,
            "angle": 12.0, "lifetime": [1.5, 2.0], "speed": [5.0, 6.0],
            "gravity": [0.0, -9.8, 0.0], "drag": 0.1, "turbulence": 0.0,
            "color_start": [0.6, 0.8, 1.0, 0.9], "color_end": [0.3, 0.5, 1.0, 0.0],
            "brightness": 1.5, "size": [0.05, 0.03]}),
        "Снегопад" => json!({"capacity": 30000, "rate": 3000.0, "shape": "box",
            "box_size": [20.0, 0.5, 20.0], "lifetime": [6.0, 8.0], "speed": [0.0, 0.0],
            "gravity": [0.0, -1.0, 0.0], "drag": 1.0, "turbulence": 0.6, "frequency": 0.4,
            "color_start": [1.0, 1.0, 1.0, 1.0], "color_end": [0.9, 0.95, 1.0, 0.0],
            "brightness": 1.0, "size": [0.06, 0.06], "blend": "alpha"}),
        "Магическая сфера" => {
            json!({"capacity": 30000, "rate": 8000.0, "shape": "sphere",
            "radius": 0.6, "lifetime": [0.8, 1.6], "speed": [0.1, 0.4], "drag": 0.5,
            "turbulence": 3.0, "frequency": 2.0, "swirl": 2.5,
            "color_start": [0.4, 0.7, 1.0, 1.0], "color_end": [0.8, 0.3, 1.0, 0.0],
            "brightness": 3.0, "size": [0.05, 0.0], "world_space": false})
        }
        "Искры" => json!({"capacity": 10000, "rate": 0.0, "burst": 3000, "looping": false,
            "shape": "point", "lifetime": [0.5, 1.2], "speed": [3.0, 9.0],
            "gravity": [0.0, -6.0, 0.0], "drag": 1.0, "turbulence": 0.0,
            "color_start": [1.0, 0.8, 0.3, 1.0], "color_end": [1.0, 0.2, 0.0, 0.0],
            "brightness": 6.0, "size": [0.05, 0.0]}),
        _ => return None,
    })
}

fn top_rows(_settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    vec![
        Ui::property(
            "Пресет",
            [Ui::select(
                "",
                PRESET,
                std::iter::once(PRESET)
                    .chain(PRESETS)
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                &format!("preset/{id}"),
            )],
        ),
        Ui::property(
            "",
            [Ui::button("⟳ Перезапустить", &format!("restart/{id}"))],
        ),
    ]
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "preset" {
        let name = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("preset expects a name"))?;
        if name == PRESET {
            return Ok(());
        }
        let mut fresh =
            preset(name).ok_or_else(|| PluginError::invalid(format!("unknown preset {name}")))?;
        fresh["play_on_start"] = settings
            .get("play_on_start")
            .cloned()
            .unwrap_or(json!(true));
        *settings = fresh;
        return Ok(());
    }
    form::apply(settings, FIELDS, key, value)?;
    // Min stays below max; a burst fits the capacity.
    for range in ["lifetime", "speed"] {
        if let (Some(min), Some(max)) = (settings[range][0].as_f64(), settings[range][1].as_f64()) {
            if max < min {
                settings[range] = json!([max, min]);
            }
        }
    }
    if let (Some(burst), Some(capacity)) =
        (settings["burst"].as_u64(), settings["capacity"].as_u64())
    {
        settings["burst"] = json!(burst.min(capacity));
    }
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
                    edit(&mut settings, key, &event.value)?;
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
            "images": ["Textures/spot.png"], "playing": false})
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
    fn presets_and_ranges_stay_valid() {
        for name in PRESETS {
            let mut settings = defaults();
            edit(&mut settings, "preset", &json!(name)).unwrap();
            assert!(settings["capacity"].as_u64().unwrap() >= 1, "{name}");
            assert_eq!(settings["play_on_start"], true);
        }
        let mut settings = defaults();
        edit(&mut settings, "lifetime", &json!([5.0, 1.0])).unwrap();
        assert_eq!(settings["lifetime"], json!([1.0, 5.0]));
        edit(&mut settings, "capacity", &json!(100)).unwrap();
        edit(&mut settings, "burst", &json!(5000)).unwrap();
        assert_eq!(settings["burst"], 100);
        let ui = text(&section(&context()));
        assert!(ui.contains("restart/4") && ui.contains("radius/4") && !ui.contains("angle/4"));
        let sent = run(&[("preset/4", json!("Фонтан")), ("restart/4", Value::Null)]);
        assert_eq!(sets(&sent).len(), 2);
        assert!(sent
            .iter()
            .any(|(name, _)| name == "project_session.restart_particles"));
    }
}
