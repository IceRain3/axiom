//! A WASM provider of the Inspector's `lod_group_section` role: Unity's LOD
//! Group — renderers swapped by how large the group appears on screen.
use axiom_plugin_sdk::form::number;
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "LOD Group (WASM)";
const KIND: &str = "lod_group";
const CONTEXT: &str = "project_session.lod_group";
const TITLE: &str = "LOD Group";
const ICON: &str = "lod";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Рендеринг";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"size": 1.0, "levels": [{"height": 0.6, "renderers": []}, {"height": 0.3, "renderers": []}, {"height": 0.1, "renderers": []}]})
}

const FIELDS: &[Field] = &[number("size", "Размер", 0.05, 0.001, 100000.0)];

const HINT: &str = "Уровни детализации: пока высота группы на экране (доля высоты кадра, «Размер» — её мировой размер) не меньше порога уровня, видны его объекты, а объекты остальных уровней скрыты; ниже последнего порога скрыто всё. Объекты — сам объект и его потомки.";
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

const MAX_LEVELS: usize = 8;

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    let levels = settings["levels"].as_array().cloned().unwrap_or_default();
    for (index, level) in levels.iter().enumerate() {
        rows.push(Ui::property(
            format!("LOD {index}"),
            [
                Ui::number(
                    "%",
                    level["height"].as_f64().unwrap_or(0.0) * 100.0,
                    0.5,
                    &format!("lod_height.{index}/{id}"),
                ),
                Ui::button("×", &format!("lod_remove.{index}/{id}")).disabled(levels.len() <= 1),
            ],
        ));
        for (slot, renderer) in level["renderers"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let object = renderer.as_u64().unwrap_or(0);
            rows.push(Ui::property(
                "",
                [
                    Ui::label(object_label(context, object)),
                    Ui::button("×", &format!("renderer_remove.{index}.{slot}/{id}")),
                ],
            ));
        }
        rows.push(Ui::property(
            "Добавить",
            [object_select(
                None,
                u64::MAX,
                context,
                &format!("renderer_add.{index}/{id}"),
            )],
        ));
    }
    rows.push(Ui::property(
        "Ниже",
        [Ui::label(format!(
            "{:.1} % — скрыто",
            levels
                .last()
                .and_then(|level| level["height"].as_f64())
                .unwrap_or(0.0)
                * 100.0
        ))],
    ));
    if levels.len() < MAX_LEVELS {
        rows.push(Ui::button("Добавить уровень", &format!("lod_add/{id}")));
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
    let mut levels: Vec<Value> = settings["levels"].as_array().cloned().unwrap_or_default();
    let Some((field, rest)) = key.split_once('.') else {
        if key == "lod_add" {
            if levels.len() >= MAX_LEVELS {
                return Err(PluginError::invalid("at most 8 levels"));
            }
            let last = levels
                .last()
                .and_then(|level| level["height"].as_f64())
                .unwrap_or(1.0);
            levels.push(json!({"height": last / 2.0, "renderers": []}));
            settings["levels"] = json!(levels);
            return Ok(());
        }
        return edit(settings, key, value);
    };
    let mut parts = rest.split('.').map(|part| part.parse::<usize>().ok());
    let index = parts
        .next()
        .flatten()
        .filter(|index| *index < levels.len())
        .ok_or_else(|| PluginError::invalid("no such level"))?;
    match field {
        "lod_height" => {
            let percent = value
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or_else(|| PluginError::invalid("expected a percentage"))?;
            // Between its neighbours: levels fall from near to far.
            let above = if index == 0 {
                1.0
            } else {
                levels[index - 1]["height"].as_f64().unwrap_or(1.0) - 0.001
            };
            let below = levels
                .get(index + 1)
                .map_or(0.0, |level| level["height"].as_f64().unwrap_or(0.0) + 0.001);
            levels[index]["height"] = json!((percent / 100.0).clamp(below, above.max(below)));
        }
        "lod_remove" => {
            if levels.len() <= 1 {
                return Err(PluginError::invalid("a LOD Group keeps one level"));
            }
            levels.remove(index);
        }
        "renderer_add" => {
            let object = object_of(value)?;
            if object.is_null() {
                return Ok(());
            }
            let renderers = levels[index]["renderers"]
                .as_array_mut()
                .ok_or_else(|| PluginError::invalid("bad level"))?;
            if !renderers.contains(&object) && renderers.len() < 256 {
                renderers.push(object);
            }
        }
        "renderer_remove" => {
            let slot = parts
                .next()
                .flatten()
                .ok_or_else(|| PluginError::invalid("no such renderer"))?;
            let renderers = levels[index]["renderers"]
                .as_array_mut()
                .ok_or_else(|| PluginError::invalid("bad level"))?;
            if slot >= renderers.len() {
                return Err(PluginError::invalid("no such renderer"));
            }
            renderers.remove(slot);
        }
        _ => return edit(settings, key, value),
    }
    settings["levels"] = json!(levels);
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
            "objects": [{"id": 4, "name": "Tree"}, {"id": 6, "name": "Tree LOD1"}, {"id": 7, "name": "Lamp"}],
            "images": ["Textures/hero.png", "Textures/sky.jpg"],
            "image_size": [200, 100], "is_camera": true, "clear": "skybox", "is_light": true,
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
    fn levels_and_renderers_are_edited() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "renderer_add.0", &json!("Tree (4)")).unwrap();
        edit_in(
            &ctx,
            &mut settings,
            "renderer_add.1",
            &json!("Tree LOD1 (6)"),
        )
        .unwrap();
        edit_in(
            &ctx,
            &mut settings,
            "renderer_add.1",
            &json!("Tree LOD1 (6)"),
        )
        .unwrap();
        assert_eq!(settings["levels"][1]["renderers"], json!([6]));
        // Heights stay between their neighbours.
        edit_in(&ctx, &mut settings, "lod_height.1", &json!(90.0)).unwrap();
        assert!((settings["levels"][1]["height"].as_f64().unwrap() - 0.599).abs() < 1e-9);
        edit_in(&ctx, &mut settings, "lod_add", &Value::Null).unwrap();
        assert_eq!(settings["levels"][3]["height"], 0.05);
        edit_in(&ctx, &mut settings, "renderer_remove.1.0", &Value::Null).unwrap();
        assert!(edit_in(&ctx, &mut settings, "renderer_remove.1.0", &Value::Null).is_err());
        edit_in(&ctx, &mut settings, "lod_remove.3", &Value::Null).unwrap();
        assert!(edit_in(&ctx, &mut settings, "lod_remove.9", &Value::Null).is_err());
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(ui.contains("Tree (4)") && ui.contains("LOD 2"));
        let sent = run(&[("size/4", json!(3.0))]);
        assert_eq!(sets(&sent)[0]["size"], 3.0);
    }
}
