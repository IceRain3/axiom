//! A WASM provider of the Inspector's `volume_section` role: Unity's Volume —
//! post-processing overrides everywhere or near the camera.
use axiom_plugin_sdk::form::{choice, color, number, optional, slider, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Volume (WASM)";
const KIND: &str = "volume";
const CONTEXT: &str = "project_session.volume";
const TITLE: &str = "Volume";
const ICON: &str = "volume";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Разное";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"global": true, "shape": "box", "size": [10.0, 10.0, 10.0], "radius": 5.0, "blend_distance": 0.0, "weight": 1.0, "priority": 0.0, "exposure_ev": null, "bloom_threshold": null, "bloom_strength": null, "saturation": 1.2, "contrast": null, "color_filter": null, "vignette": 0.25})
}

const FIELDS: &[Field] = &[
    toggle("global", "Глобальный"),
    choice("shape", "Форма", SHAPES).when(|settings| settings["global"] != true),
    vector("size", "Размер", 0.1, 0.0, 100000.0)
        .when(|settings| settings["global"] != true && settings["shape"] != "sphere"),
    number("radius", "Радиус", 0.1, 0.0, 100000.0)
        .when(|settings| settings["global"] != true && settings["shape"] == "sphere"),
    number("blend_distance", "Переход", 0.1, 0.0, 100000.0)
        .when(|settings| settings["global"] != true),
    slider("weight", "Вес", 0.0, 1.0),
    number("priority", "Приоритет", 1.0, -10000.0, 10000.0),
    optional("exposure_ev", "Экспозиция", 0.1, -4.0, 4.0),
    optional("bloom_threshold", "Порог bloom", 0.05, 0.1, 16.0),
    optional("bloom_strength", "Сила bloom", 0.05, 0.0, 2.0),
    optional("saturation", "Насыщенность", 0.05, 0.0, 2.0),
    optional("contrast", "Контраст", 0.05, 0.0, 2.0),
    optional("vignette", "Виньетка", 0.05, 0.0, 1.0),
];

const HINT: &str = "Меняет постобработку: везде (Глобальный) или когда камера внутри формы (плавно за «Переход» метров до неё). Галочка включает параметр; выключенные остаются как в настройках освещения. Несколько зон смешиваются по Приоритету (больше — поверх) и Весу. Зона включает HDR-постобработку, даже если она выключена в освещении. Насыщенность 0 — серое, 2 — яркое; Фильтр умножает цвет. Тональная кривая решает, что делать со светом ярче экрана: Reinhard (обычная) мягко прижимает всё, и белый выходит серым; ACES контрастнее, как в кино; без кривой цвета материалов без освещения и спрайтов видны точно как заданы, а слишком яркое обрезается до белого.";
const SHAPES: &[(&str, &str)] = &[("box", "Коробка"), ("sphere", "Сфера")];
/// What becomes of light brighter than the screen.
const TONES: &[(&str, &str)] = &[
    ("", "Как в освещении"),
    ("none", "Нет (точные цвета)"),
    ("reinhard", "Reinhard (мягкая)"),
    ("aces", "ACES (как в кино)"),
];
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
    let options = vec![NONE.to_owned()];
    Ui::select("", &label, options, action).of_objects(Some(id))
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

fn top_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

/// The colour filter: off, or a colour.
fn bottom_rows(settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    let filter = &settings["color_filter"];
    let on = filter.is_array();
    let mut rgba = [1.0_f32; 4];
    for (slot, value) in rgba.iter_mut().zip(filter.as_array().into_iter().flatten()) {
        *slot = value.as_f64().unwrap_or(1.0) as f32;
    }
    let mut widgets = vec![Ui::checkbox("", on, &format!("filter_on/{id}"))];
    if on {
        widgets.push(Ui::color("", rgba, &format!("filter/{id}")));
    }
    let tone = settings["tone_mapping"].as_str();
    let known = TONES.iter().find(|(key, _)| Some(*key) == tone);
    let label = known.map_or(TONES[0].1, |(_, label)| label);
    let labels: Vec<String> = TONES.iter().map(|(_, label)| (*label).to_owned()).collect();
    let tone = Ui::select("", label, labels, &format!("tone_mapping/{id}"));
    vec![
        Ui::property("Фильтр", widgets),
        Ui::property("Тональная кривая", [tone]),
    ]
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    match key {
        "filter_on" => {
            let on = value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected a boolean"))?;
            settings["color_filter"] = if on {
                json!([1.0, 0.9, 0.8])
            } else {
                Value::Null
            };
            Ok(())
        }
        "tone_mapping" => {
            let known = TONES.iter().find(|(_, label)| value == *label);
            let (tone, _) = known.ok_or_else(|| PluginError::invalid("unknown curve"))?;
            settings["tone_mapping"] = match *tone {
                "" => Value::Null,
                tone => json!(tone),
            };
            Ok(())
        }
        "filter" => {
            let mut filter = json!({});
            form::apply(&mut filter, &[color("c", "", false)], "c", value)?;
            settings["color_filter"] = filter["c"].clone();
            Ok(())
        }
        _ => edit(settings, key, value),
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
    fn overrides_and_the_filter_are_switched() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "filter_on", &json!(true)).unwrap();
        assert_eq!(settings["color_filter"], json!([1.0, 0.9, 0.8]));
        edit_in(&ctx, &mut settings, "filter", &json!([0.5, 0.6, 0.7, 1.0])).unwrap();
        assert_eq!(settings["color_filter"], json!([0.5, 0.6, 0.7]));
        edit_in(&ctx, &mut settings, "contrast.on", &json!(true)).unwrap();
        assert_eq!(settings["contrast"], 0.0);
        edit_in(
            &ctx,
            &mut settings,
            "tone_mapping",
            &json!("ACES (как в кино)"),
        )
        .unwrap();
        assert_eq!(settings["tone_mapping"], "aces");
        edit_in(
            &ctx,
            &mut settings,
            "tone_mapping",
            &json!("Как в освещении"),
        )
        .unwrap();
        assert!(settings["tone_mapping"].is_null());
        assert!(edit_in(&ctx, &mut settings, "tone_mapping", &json!("x")).is_err());
        let ui = text(&section(&ctx));
        assert!(ui.contains("filter_on/4") && !ui.contains("blend_distance/4"));
        let sent = run(&[("global/4", json!(false)), ("saturation/4", json!(5.0))]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["global"], false);
        assert_eq!(sets[2]["saturation"], 2.0);
    }
}
