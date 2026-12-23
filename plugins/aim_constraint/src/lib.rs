//! A WASM provider of the Inspector's `aim_constraint_section` role: Unity's Aim
//! Constraint — points one of the object's axes at its weighted sources.
use axiom_plugin_sdk::form::{choice, slider, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Aim Constraint (WASM)";
const KIND: &str = "aim_constraint";
const CONTEXT: &str = "project_session.aim_constraint";
const TITLE: &str = "Aim Constraint";
const ICON: &str = "aim";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Разное";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"active": true, "weight": 1.0, "sources": [], "offset": [0.0, 0.0, 0.0], "axes": [true, true, true], "rotation_axes": [true, true, true], "aim_vector": [0.0, 0.0, 1.0], "up_vector": [0.0, 1.0, 0.0], "world_up": "scene", "world_up_vector": [0.0, 1.0, 0.0], "world_up_object": null, "roll": 0.0, "use_up_object": false})
}

const WORLD_UP: &[(&str, &str)] = &[
    ("scene", "Сцена"),
    ("object_up", "На объект"),
    ("object_rotation_up", "Как объект"),
    ("vector", "Вектор"),
    ("none", "Нет"),
];

const FIELDS: &[Field] = &[
    toggle("active", "Включено"),
    slider("weight", "Вес", 0.0, 1.0),
    vector("aim_vector", "Цель", 0.05, -1.0, 1.0),
    vector("up_vector", "Верх", 0.05, -1.0, 1.0),
    choice("world_up", "Верх мира", WORLD_UP),
    vector("world_up_vector", "Вектор", 0.05, -1.0, 1.0).when(|settings| {
        matches!(
            settings["world_up"].as_str(),
            Some("vector" | "object_rotation_up")
        )
    }),
    vector("offset", "Поворот", 1.0, -3600.0, 3600.0),
];

const HINT: &str = "Направляет ось объекта «Цель» на источники (средняя точка по весам); ось «Верх» смотрит вверх: по сцене, на объект, как объект, по вектору или «нет» (наименьший поворот). «Активировать» запоминает смещения так, чтобы объект остался где стоит; «Обнулить» — убирает их, объект встаёт к источникам. Действует в окне «Сцена» и в игре; дети объекта следуют за ним.";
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

/// Sources: an object and a weight each.
fn source_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    let sources = settings["sources"].as_array().cloned().unwrap_or_default();
    for (index, source) in sources.iter().enumerate() {
        rows.push(Ui::property(
            format!("Источник {}", index + 1),
            [
                object_select(
                    source["object"].as_u64(),
                    id,
                    context,
                    &format!("source.{index}/{id}"),
                ),
                Ui::button("×", &format!("source_remove.{index}/{id}")),
            ],
        ));
        rows.push(Ui::property(
            "Вес",
            [Ui::slider(
                "",
                source["weight"].as_f64().unwrap_or(1.0),
                0.0,
                1.0,
                &format!("source_weight.{index}/{id}"),
            )],
        ));
    }
    if sources.is_empty() {
        rows.push(Ui::hint(
            "Нет источников: добавьте объект, за которым следовать.",
        ));
    }
    if sources.len() < 16 {
        rows.push(Ui::button("Добавить источник", &format!("source_add/{id}")));
    }
    rows
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = vec![Ui::row([
        Ui::button("Активировать", &format!("activate/{id}")),
        Ui::button("Обнулить", &format!("zero/{id}")),
    ])];
    rows.extend(source_rows(settings, id, context));
    rows
}

#[allow(clippy::vec_init_then_push)]
fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let _ = (settings, id, context);
    #[allow(unused_mut)]
    let mut rows: Vec<Ui> = Vec::new();
    let mode = settings["world_up"].as_str().unwrap_or("scene");
    if matches!(mode, "object_up" | "object_rotation_up") {
        rows.push(Ui::property(
            "Объект верха",
            [object_select(
                settings["world_up_object"].as_u64(),
                id,
                context,
                &format!("world_up_object/{id}"),
            )],
        ));
    }
    rows.push(axes_row("Оси", "axes", settings, id));
    rows
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

/// The source index of "<field>.<index>".
fn source_index(key: &str, field: &str) -> Option<usize> {
    key.strip_prefix(field)?.strip_prefix('.')?.parse().ok()
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if set_axis(settings, key, value)? {
        return Ok(());
    }
    if !settings["sources"].is_array() {
        settings["sources"] = json!([]);
    }
    let sources = settings["sources"].as_array_mut().expect("array");
    if key == "source_add" {
        if sources.len() >= 16 {
            return Err(PluginError::invalid("at most 16 sources"));
        }
        sources.push(json!({"object": null, "weight": 1.0}));
        return Ok(());
    }
    if let Some(index) = source_index(key, "source_remove") {
        if index >= sources.len() {
            return Err(PluginError::invalid("bad source"));
        }
        sources.remove(index);
        return Ok(());
    }
    if let Some(index) = source_index(key, "source_weight") {
        let weight = value
            .as_f64()
            .filter(|weight| weight.is_finite())
            .ok_or_else(|| PluginError::invalid("weight expects a number"))?;
        let source = sources
            .get_mut(index)
            .ok_or_else(|| PluginError::invalid("bad source"))?;
        source["weight"] = json!(weight.clamp(0.0, 1.0));
        return Ok(());
    }
    if let Some(index) = source_index(key, "source") {
        let object = object_of(value)?;
        let source = sources
            .get_mut(index)
            .ok_or_else(|| PluginError::invalid("bad source"))?;
        source["object"] = object;
        return Ok(());
    }
    if key == "world_up_object" {
        settings["world_up_object"] = object_of(value)?;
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
                if key == "activate" || key == "zero" {
                    let primary = host::call(CONTEXT, json!({ "id": id }))?;
                    for id in form::targets(&primary, id) {
                        call(
                            "activate_constraint",
                            json!({"id": id, "kind": KIND, "zero": key == "zero"}),
                        )?;
                    }
                    return Ok(Value::Null);
                }
                let primary = host::call(CONTEXT, json!({ "id": id }))?;
                for id in form::targets(&primary, id) {
                    if key == "remove" {
                        call("remove_constraint", json!({ "id": id, "kind": KIND }))?;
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
                        "set_constraint",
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
                host::call("project_session.add_constraint", json!({ "kind": KIND }))?;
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
        assert!(
            sent.iter()
                .any(|(name, input)| name == "project_session.add_constraint"
                    && input["kind"] == KIND)
        );
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_constraint")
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
    fn sources_are_added_picked_weighted_and_removed() {
        let mut settings = defaults();
        let ctx = context();
        edit_in(&ctx, &mut settings, "source_add", &Value::Null).unwrap();
        edit_in(&ctx, &mut settings, "source.0", &json!("Target (6)")).unwrap();
        edit_in(&ctx, &mut settings, "source_weight.0", &json!(3.0)).unwrap();
        assert_eq!(settings["sources"][0], json!({"object": 6, "weight": 1.0}));
        edit_in(&ctx, &mut settings, "axes.1", &json!(false)).unwrap();
        assert_eq!(settings["axes"], json!([true, false, true]));
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(
            ui.contains("Target (6)")
                && ui.contains("activate/4")
                && ui.contains("source_remove.0/4")
        );
        edit_in(&ctx, &mut settings, "source_remove.0", &Value::Null).unwrap();
        assert!(settings["sources"].as_array().unwrap().is_empty());
        assert!(edit_in(&ctx, &mut settings, "source_remove.0", &Value::Null).is_err());
        let sent = run(&[("activate/4", Value::Null), ("weight/4", json!(0.5))]);
        let activated: Vec<_> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.activate_constraint")
            .map(|(_, input)| input["zero"].clone())
            .collect();
        assert_eq!(activated, vec![json!(false), json!(false)]);
        assert_eq!(sets(&sent)[0]["weight"], 0.5);
    }
}
