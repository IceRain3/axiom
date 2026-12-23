//! A WASM provider of the Inspector's `configurable_joint_section` role: Unity's
//! Configurable Joint — each of the six axes locked, limited or free, with
//! limits and position/rotation drives.
use axiom_plugin_sdk::form::{number, optional, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Configurable Joint (WASM)";
const KIND: &str = "configurable_joint";
const CONTEXT: &str = "project_session.configurable_joint";
const TITLE: &str = "Configurable Joint";
const ICON: &str = "configurable_joint";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Физика";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"connected_body": null, "anchor": [0.0, 0.0, 0.0], "axis": [1.0, 0.0, 0.0], "secondary_axis": [0.0, 1.0, 0.0], "auto_connect": true, "connected_anchor": [0.0, 0.0, 0.0], "break_force": null, "break_torque": null, "enable_collision": false, "use_limits": false, "min": -45.0, "max": 45.0, "use_spring": false, "spring": 0.0, "damper": 0.0, "target_angle": 0.0, "use_motor": false, "motor_speed": 90.0, "motor_force": 100.0, "min_distance": 0.0, "max_distance": 0.0, "low_twist": -20.0, "high_twist": 70.0, "swing1": 40.0, "swing2": 0.0, "limit_spring": 0.0, "limit_damper": 0.0, "motion": ["free", "free", "free"], "angular_motion": ["free", "free", "free"], "linear_limit": 0.0, "target_position": [0.0, 0.0, 0.0], "target_velocity": [0.0, 0.0, 0.0], "max_force": 1000000.0, "angular_spring": 0.0, "angular_damper": 0.0, "angular_max_force": 1000000.0, "target_rotation": [0.0, 0.0, 0.0], "target_angular_velocity": [0.0, 0.0, 0.0]})
}

const FIELDS: &[Field] = &[
    vector("anchor", "Якорь", 0.05, -10000.0, 10000.0),
    vector("axis", "Ось", 0.05, -1.0, 1.0),
    vector("secondary_axis", "Ось 2", 0.05, -1.0, 1.0),
    toggle("auto_connect", "Авто-якорь"),
    vector("connected_anchor", "Якорь 2", 0.05, -100000.0, 100000.0)
        .when(|settings| settings["auto_connect"] == false),
    number("linear_limit", "Предел, м", 0.05, 0.0, 10000.0)
        .when(|settings| (0..3).any(|axis| settings["motion"][axis] == "limited")),
    number("low_twist", "Кручение от", 1.0, -180.0, 180.0)
        .when(|settings| settings["angular_motion"][0] == "limited"),
    number("high_twist", "Кручение до", 1.0, -180.0, 180.0)
        .when(|settings| settings["angular_motion"][0] == "limited"),
    number("swing1", "Качание Y", 1.0, 0.0, 180.0)
        .when(|settings| settings["angular_motion"][1] == "limited"),
    number("swing2", "Качание Z", 1.0, 0.0, 180.0)
        .when(|settings| settings["angular_motion"][2] == "limited"),
    number("limit_spring", "Пружина предела", 1.0, 0.0, 1e9),
    number("limit_damper", "Демпфер предела", 0.1, 0.0, 1e9),
    vector("target_position", "Цель сдвига", 0.05, -10000.0, 10000.0),
    vector(
        "target_velocity",
        "Скорость сдвига",
        0.05,
        -10000.0,
        10000.0,
    ),
    number("spring", "Жёсткость", 1.0, 0.0, 1e9),
    number("damper", "Демпфер", 0.1, 0.0, 1e9),
    number("max_force", "Макс. сила", 10.0, 0.0, 1e12),
    vector("target_rotation", "Цель поворота", 1.0, -3600.0, 3600.0),
    vector(
        "target_angular_velocity",
        "Скорость поворота",
        1.0,
        -100000.0,
        100000.0,
    ),
    number("angular_spring", "Жёсткость поворота", 1.0, 0.0, 1e9),
    number("angular_damper", "Демпфер поворота", 0.1, 0.0, 1e9),
    number("angular_max_force", "Макс. момент", 10.0, 0.0, 1e12),
    optional("break_force", "Порог силы, Н", 10.0, 0.0, 1e9),
    optional("break_torque", "Порог момента, Н·м", 10.0, 0.0, 1e9),
    toggle("enable_collision", "Касания"),
];

const HINT: &str = "Каждая из шести осей (сдвиг и поворот по X, Y, Z оси сустава) закреплена, ограничена или свободна. Ограниченные сдвиги — в пределах радиуса; повороты — Кручение от/до и Качание. Приводы тянут к Цели (сдвиг в м, поворот в °) с Жёсткостью и Демпфером.";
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
const MOTIONS: &[(&str, &str)] = &[
    ("locked", "Закреплено"),
    ("limited", "Ограничено"),
    ("free", "Свободно"),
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

/// The connected object, or a hint that the joint holds to the world.
#[allow(clippy::vec_init_then_push)]
fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    if context["has_rigidbody"] == false {
        rows.push(Ui::hint(
            "Нужен компонент «Физическое тело» на этом объекте (Добавить компонент › Физика).",
        ));
    }
    rows.push(Ui::property(
        "Связан с",
        [object_select(
            settings["connected_body"].as_u64(),
            id,
            context,
            &format!("connected_body/{id}"),
        )],
    ));
    if settings["connected_body"].is_null() {
        rows.push(Ui::hint(
            "Без связанного объекта сустав держится за точку в мире.",
        ));
    }
    for (axis, label) in ["Сдвиг X", "Сдвиг Y", "Сдвиг Z"].iter().enumerate() {
        rows.push(motion_row(label, "motion", axis, settings, id));
    }
    for (axis, label) in ["Поворот X", "Поворот Y", "Поворот Z"].iter().enumerate()
    {
        rows.push(motion_row(label, "angular_motion", axis, settings, id));
    }
    rows
}

#[allow(clippy::vec_init_then_push)]
fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let _ = (settings, id, context);
    #[allow(unused_mut)]
    let mut rows: Vec<Ui> = Vec::new();
    rows
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

/// A motion select of `motion.<axis>` / `angular_motion.<axis>`.
#[allow(dead_code)]
fn motion_row(label: &str, key: &str, axis: usize, settings: &Value, id: u64) -> Ui {
    let current = settings[key][axis].as_str().unwrap_or("free");
    let text = MOTIONS
        .iter()
        .find(|(value, _)| *value == current)
        .map_or("Свободно", |(_, text)| *text);
    Ui::property(
        label,
        [Ui::select(
            "",
            text,
            MOTIONS
                .iter()
                .map(|(_, text)| text.to_string())
                .collect::<Vec<_>>(),
            &format!("{key}.{axis}/{id}"),
        )],
    )
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "connected_body" {
        settings["connected_body"] = object_of(value)?;
        return Ok(());
    }
    if let Some((field, axis)) = key.split_once('.') {
        if matches!(field, "motion" | "angular_motion") {
            let axis: usize = axis
                .parse()
                .ok()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("bad axis"))?;
            let label = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected a motion"))?;
            let motion = MOTIONS
                .iter()
                .find(|(key, text)| *key == label || *text == label)
                .map(|(key, _)| *key)
                .ok_or_else(|| PluginError::invalid("motion is locked, limited or free"))?;
            if !settings[field].is_array() {
                settings[field] = json!(["free", "free", "free"]);
            }
            settings[field][axis] = json!(motion);
            return Ok(());
        }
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
    fn connects_to_objects_and_breaks_under_force() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "connected_body", &json!("Frame (6)")).unwrap();
        assert_eq!(settings["connected_body"], 6);
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        assert!(text(&section(&shown)).contains("Frame (6)"));
        edit_in(&ctx, &mut settings, "connected_body", &json!(NONE)).unwrap();
        assert!(settings["connected_body"].is_null());
        assert!(edit_in(&ctx, &mut settings, "connected_body", &json!("Ghost")).is_err());
        let sent = run(&[
            ("break_force.on/4", json!(true)),
            ("anchor/4", json!({"axis": 2, "value": -0.5})),
        ]);
        let sets = sets(&sent);
        assert!(sets[0]["break_force"].is_number());
        assert_eq!(sets[2]["anchor"], json!([0.0, 0.0, -0.5]));
    }

    #[test]
    fn axes_are_locked_limited_or_free() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "motion.1", &json!("Ограничено")).unwrap();
        edit_in(&ctx, &mut settings, "angular_motion.0", &json!("locked")).unwrap();
        assert_eq!(settings["motion"], json!(["free", "limited", "free"]));
        assert_eq!(settings["angular_motion"][0], "locked");
        assert!(edit_in(&ctx, &mut settings, "motion.5", &json!("free")).is_err());
        assert!(edit_in(&ctx, &mut settings, "motion.0", &json!("wobbly")).is_err());
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(
            ui.contains("linear_limit/4")
                && ui.contains("motion.2/4")
                && !ui.contains("low_twist/4")
        );
    }
}
