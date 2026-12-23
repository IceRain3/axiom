//! A WASM provider of the Inspector's `sprite_shape_renderer_section` role: Unity's
//! Sprite Shape Renderer — a 2D shape along points in the object's XY plane,
//! filled and edged.
use axiom_plugin_sdk::form::{choice, color, number, pair, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Sprite Shape Renderer (WASM)";
const KIND: &str = "sprite_shape_renderer";
const CONTEXT: &str = "project_session.sprite_shape_renderer";
const TITLE: &str = "Sprite Shape Renderer";
const ICON: &str = "sprite_shape";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Разное";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"points": [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]], "closed": true, "smooth": false, "fill": true, "fill_color": [0.45, 0.7, 0.35, 1.0], "fill_texture": "", "tiling": 1.0, "edge_color": [0.25, 0.18, 0.1, 1.0], "edge_width": 0.15, "mask_interaction": "none"})
}

const FIELDS: &[Field] = &[
    toggle("closed", "Замкнута"),
    toggle("smooth", "Сглаживать"),
    toggle("fill", "Заливка").when(|settings| settings["closed"] == true),
    color("fill_color", "Цвет заливки", true)
        .when(|settings| settings["closed"] == true && settings["fill"] == true),
    number("tiling", "Плитка, м", 0.05, 0.01, 1000.0)
        .when(|settings| settings["closed"] == true && settings["fill"] == true),
    number("edge_width", "Край", 0.01, 0.0, 100.0),
    color("edge_color", "Цвет края", true)
        .when(|settings| settings["edge_width"].as_f64().unwrap_or(0.0) > 0.0),
    choice("mask_interaction", "Маска", MASKS),
];

const HINT: &str = "Двумерная фигура по точкам в плоскости XY объекта (платформы, холмы, острова в 2D). Замкнутая фигура заливается цветом или текстурой (повтор каждые «Плитка» метров), по контуру идёт край заданной ширины. Сглаживать — плавная кривая через точки. Маска — показывать только внутри или вне маски спрайтов. Без света и теней.";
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

const MASKS: &[(&str, &str)] = &[
    ("none", "Нет"),
    ("visible_inside_mask", "Внутри маски"),
    ("visible_outside_mask", "Вне маски"),
];

fn top_rows(settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    let points = settings["points"].as_array().cloned().unwrap_or_default();
    let mut rows = vec![Ui::property(
        "Точки",
        [Ui::label(format!("{} шт.", points.len()))],
    )];
    for (index, point) in points.iter().enumerate().take(128) {
        let xy = [
            point[0].as_f64().unwrap_or(0.0),
            point[1].as_f64().unwrap_or(0.0),
        ];
        rows.push(Ui::property(
            format!("{}", index + 1),
            [
                Ui::vector(xy, 0.05, &format!("point.{index}/{id}")),
                Ui::button("×", &format!("point_remove.{index}/{id}")),
            ],
        ));
    }
    if points.len() < 128 {
        rows.push(Ui::button("Добавить точку", &format!("point_add/{id}")));
    }
    rows
}

fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    vec![image_row("Текстура", "fill_texture", settings, id, context)]
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "fill_texture" {
        settings["fill_texture"] = image_of(value)?;
        return Ok(());
    }
    let mut points: Vec<[f64; 2]> = settings["points"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| [p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0)])
        .collect();
    if key == "point_add" {
        if points.len() >= 128 {
            return Err(PluginError::invalid("at most 128 points"));
        }
        // Halfway between the last point and the first.
        let next = match (points.first(), points.last()) {
            (Some(a), Some(b)) => [(a[0] + b[0]) * 0.5 + 0.5, (a[1] + b[1]) * 0.5],
            _ => [0.0, 0.0],
        };
        points.push(next);
    } else if let Some(index) = key
        .strip_prefix("point_remove.")
        .and_then(|i| i.parse::<usize>().ok())
    {
        if points.len() <= 2 || index >= points.len() {
            return Err(PluginError::invalid("a shape keeps two points"));
        }
        points.remove(index);
    } else if let Some(index) = key
        .strip_prefix("point.")
        .and_then(|i| i.parse::<usize>().ok())
    {
        let point = points
            .get_mut(index)
            .ok_or_else(|| PluginError::invalid("bad point"))?;
        let mut xy = json!({ "p": *point });
        form::apply(
            &mut xy,
            &[pair("p", "", 0.05, -10000.0, 10000.0)],
            "p",
            value,
        )?;
        *point = [
            xy["p"][0].as_f64().unwrap_or(0.0),
            xy["p"][1].as_f64().unwrap_or(0.0),
        ];
    } else {
        return edit(settings, key, value);
    }
    settings["points"] = json!(points);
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
    fn points_are_added_moved_and_removed() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "point_add", &Value::Null).unwrap();
        assert_eq!(settings["points"].as_array().unwrap().len(), 5);
        edit_in(
            &ctx,
            &mut settings,
            "point.0",
            &json!({"axis": 1, "value": -3.0}),
        )
        .unwrap();
        assert_eq!(settings["points"][0], json!([-1.0, -3.0]));
        edit_in(&ctx, &mut settings, "point_remove.4", &Value::Null).unwrap();
        edit_in(
            &ctx,
            &mut settings,
            "fill_texture",
            &json!("Textures/grass.png"),
        )
        .unwrap();
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(ui.contains("point.3/4") && ui.contains("Textures/grass.png"));
        let sent = run(&[("mask_interaction/4", json!("Внутри маски"))]);
        assert_eq!(sets(&sent)[0]["mask_interaction"], "visible_inside_mask");
    }
}
