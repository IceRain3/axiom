//! A WASM provider of the Inspector's `articulation_body_section` role: Unity's
//! Articulation Body — bodies linked down the hierarchy (robot arms,
//! chains): each one to its nearest articulated ancestor by one joint type.
use axiom_plugin_sdk::form::{choice, number, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Articulation Body (WASM)";
const KIND: &str = "articulation_body";
const CONTEXT: &str = "project_session.articulation_body";
const TITLE: &str = "Articulation Body";
const ICON: &str = "articulation_body";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Физика";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"immovable": false, "mass": 1.0, "use_gravity": true, "linear_damping": 0.05, "angular_damping": 0.05, "joint_type": "fixed", "anchor": [0.0, 0.0, 0.0], "axis": [1.0, 0.0, 0.0], "motion": "free", "low": -45.0, "high": 45.0, "swing": 45.0, "stiffness": 0.0, "damping": 0.0, "force_limit": 1000000.0, "target": 0.0, "target_velocity": 0.0})
}

const FIELDS: &[Field] = &[
    number("mass", "Масса", 0.05, 0.01, 100000.0),
    toggle("use_gravity", "Гравитация"),
    number("linear_damping", "Затухание", 0.01, 0.0, 100.0),
    number("angular_damping", "Угловое затухание", 0.01, 0.0, 100.0),
    choice("joint_type", "Сустав", TYPES),
    vector("anchor", "Якорь", 0.05, -10000.0, 10000.0)
        .when(|settings| settings["joint_type"] != "fixed"),
    vector("axis", "Ось", 0.05, -1.0, 1.0).when(|settings| settings["joint_type"] != "fixed"),
    choice("motion", "Движение", MOTIONS).when(|settings| settings["joint_type"] != "fixed"),
    number("low", "От", 1.0, -10000.0, 10000.0)
        .when(|settings| settings["joint_type"] != "fixed" && settings["motion"] == "limited"),
    number("high", "До", 1.0, -10000.0, 10000.0)
        .when(|settings| settings["joint_type"] != "fixed" && settings["motion"] == "limited"),
    number("swing", "Качание", 1.0, 0.0, 180.0)
        .when(|settings| settings["joint_type"] == "spherical" && settings["motion"] == "limited"),
    number("stiffness", "Жёсткость", 1.0, 0.0, 1e9)
        .when(|settings| settings["joint_type"] != "fixed"),
    number("damping", "Демпфер", 0.1, 0.0, 1e9).when(|settings| settings["joint_type"] != "fixed"),
    number("force_limit", "Предел силы", 10.0, 0.0, 1e12)
        .when(|settings| settings["joint_type"] != "fixed"),
    number("target", "Цель", 0.5, -10000.0, 10000.0)
        .when(|settings| settings["joint_type"] != "fixed"),
    number("target_velocity", "Скорость цели", 0.5, -100000.0, 100000.0)
        .when(|settings| settings["joint_type"] != "fixed"),
];

const HINT: &str = "Тело, связанное с ближайшим сочленённым телом выше по иерархии одним суставом: Неподвижное, Сдвиг вдоль Оси (От/До в метрах), Поворот вокруг Оси (в градусах) или Шаровое. Привод тянет к Цели с Жёсткостью и Демпфером. Без коллайдера тело ни с чем не сталкивается.";
const MOTIONS: &[(&str, &str)] = &[
    ("locked", "Закреплено"),
    ("limited", "Ограничено"),
    ("free", "Свободно"),
];
const TYPES: &[(&str, &str)] = &[
    ("fixed", "Неподвижное"),
    ("prismatic", "Сдвиг"),
    ("revolute", "Поворот"),
    ("spherical", "Шаровое"),
];

/// Keep low ≤ high pairs consistent after an edit of either.
fn keep_order(settings: &mut Value, key: &str) {
    for (low, high) in [
        ("min", "max"),
        ("low_twist", "high_twist"),
        ("min_distance", "max_distance"),
        ("low", "high"),
    ] {
        let (Some(a), Some(b)) = (settings[low].as_f64(), settings[high].as_f64()) else {
            continue;
        };
        if a > b {
            if key == low {
                settings[high] = json!(a);
            } else {
                settings[low] = json!(b);
            }
        }
    }
}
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

#[allow(clippy::vec_init_then_push)]
fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    match context["articulated_parent"].as_u64() {
        None => {
            rows.push(Ui::hint(
                "Корень цепочки: дочерние сочленённые тела соединяются с ним.",
            ));
            rows.push(Ui::property(
                "Неподвижен",
                [Ui::checkbox(
                    "",
                    settings["immovable"].as_bool().unwrap_or(false),
                    &format!("immovable/{id}"),
                )],
            ));
        }
        Some(parent) => rows.push(Ui::hint(format!(
            "Соединено с {} по типу сустава ниже.",
            object_label(context, parent)
        ))),
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "immovable" {
        settings["immovable"] = json!(value
            .as_bool()
            .ok_or_else(|| PluginError::invalid("expected true or false"))?);
        return Ok(());
    }
    edit(settings, key, value)?;
    keep_order(settings, key);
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
                        call("remove_physics", json!({ "id": id, "kind": KIND }))?;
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
                        "set_physics",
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
                host::call("project_session.add_physics", json!({ "kind": KIND }))?;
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
            "objects": [{"id": 4, "name": "Door"}, {"id": 6, "name": "Frame"}, {"id": 7, "name": "Car"}],
            "has_rigidbody": true, "has_mesh": true, "vehicle": 7, "articulated_parent": null,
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
            .any(|(name, input)| name == "project_session.add_physics" && input["kind"] == KIND));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_physics")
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
    fn root_and_linked_bodies_and_joint_fields() {
        let ctx = context();
        let ui = text(&section(&ctx));
        assert!(ui.contains("immovable/4") && !ui.contains("stiffness/4"));
        let mut linked = ctx.clone();
        linked["articulated_parent"] = json!(6);
        linked["settings"]["joint_type"] = json!("revolute");
        linked["settings"]["motion"] = json!("limited");
        let ui = text(&section(&linked));
        assert!(ui.contains("Frame (6)") && ui.contains("stiffness/4") && ui.contains("low/4"));
        assert!(!ui.contains("immovable/4") && !ui.contains("swing/4"));
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "immovable", &json!(true)).unwrap();
        edit_in(&ctx, &mut settings, "low", &json!(90.0)).unwrap();
        assert_eq!(settings["high"], 90.0);
        let sent = run(&[("joint_type/4", json!("Сдвиг"))]);
        assert_eq!(sets(&sent)[0]["joint_type"], "prismatic");
    }
}
