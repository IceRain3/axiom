//! A WASM provider of the Inspector's `ui_document_section` role: Unity's UI
//! Document — a UXML layout with USS styles drawn over the game view.
use axiom_plugin_sdk::form::{choice, integer, number};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "UI Document (WASM)";
const KIND: &str = "ui_document";
const CONTEXT: &str = "project_session.ui_document";
const TITLE: &str = "UI Document";
const ICON: &str = "ui_document";
/// Where Add Component lists it.
const MENU: &str = "Компонент/UI Toolkit";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"source": "", "sort_order": 0, "scale_mode": "scale_with_screen_size", "reference_resolution": [1280, 720], "scale": 1.0})
}

const FIELDS: &[Field] = &[
    integer("sort_order", "Порядок", -32767.0, 32767.0),
    choice("scale_mode", "Масштаб", SCALES),
    number("scale", "Множитель", 0.05, 0.05, 20.0)
        .when(|settings| settings["scale_mode"] == "constant_pixel_size"),
];

const HINT: &str = "Интерфейс из файла .uxml (UI Toolkit) со стилями .uss поверх окна «Игра». Поддерживаются элементы VisualElement, Label, Button, Image, Toggle, ProgressBar, TextField (только показ), селекторы по типу, .классу, #имени, :hover, :checked и основные свойства (размеры, flex, отступы, цвета, шрифт, рамки, position: absolute). «Создать документ» пишет пример в папку UI. Скрипты этого объекта: on_click(ctx, имя) на кнопках; ctx.ui_text = #{score: \"10\"}, ctx.ui_show = #{menu: false}, ctx.ui_value = #{health: 50}. «Порядок» — какой документ выше.";
const SCALES: &[(&str, &str)] = &[
    ("constant_pixel_size", "Пиксели"),
    ("scale_with_screen_size", "По экрану"),
];
const RESOLUTIONS: &[&str] = &["1280×720", "1920×1080", "2560×1440", "800×600", "1080×1920"];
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
    let _ = (settings, id, context);
    #[allow(unused_mut)]
    let mut rows: Vec<Ui> = Vec::new();
    rows.push(image_row("Документ", "source", settings, id, context));
    rows.push(Ui::button("Создать документ", &format!("create/{id}")));
    let resolution = format!(
        "{}×{}",
        settings["reference_resolution"][0].as_u64().unwrap_or(1280),
        settings["reference_resolution"][1].as_u64().unwrap_or(720)
    );
    if settings["scale_mode"] == "scale_with_screen_size" {
        let mut options: Vec<String> = RESOLUTIONS.iter().map(|r| (*r).to_owned()).collect();
        if !options.contains(&resolution) {
            options.insert(0, resolution.clone());
        }
        rows.push(Ui::property(
            "Эталон",
            [Ui::select(
                "",
                &resolution,
                options,
                &format!("resolution/{id}"),
            )],
        ));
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
    if key == "source" {
        settings["source"] = image_of(value)?;
        return Ok(());
    }
    if key == "resolution" {
        let text = value.as_str().unwrap_or_default();
        let parsed = text
            .split_once('×')
            .and_then(|(w, h)| Some([w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?]))
            .filter(|[w, h]| (1..=16_384).contains(w) && (1..=16_384).contains(h))
            .ok_or_else(|| PluginError::invalid(format!("bad resolution {text}")))?;
        settings["reference_resolution"] = json!(parsed);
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
                if key == "create" {
                    return call("create_ui_document", json!({ "id": id }));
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
            "objects": [{"id": 4, "name": "Map"}, {"id": 6, "name": "Hero"}, {"id": 7, "name": "Door"}],
            "images": ["Textures/tiles.png", "Textures/grass.png"],
            "grid": {"id": 2, "name": "Grid"}, "brush": null, "has_renderer": true,
            "clip_info": {"width": 320, "height": 240, "frames": 30, "duration": 1.5}, "has_mesh": true,
            "clips": {"6": ["Wave", "Run"]}, "sources": [7],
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
    fn documents_are_chosen_created_and_scaled() {
        let ctx = context();
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "source", &json!("Textures/tiles.png")).unwrap();
        edit_in(&ctx, &mut settings, "resolution", &json!("1920×1080")).unwrap();
        assert_eq!(settings["reference_resolution"], json!([1920, 1080]));
        assert!(edit_in(&ctx, &mut settings, "resolution", &json!("big")).is_err());
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(ui.contains("create/4") && ui.contains("1920×1080") && !ui.contains("Множитель"));
        let sent = run(&[
            ("create/4", Value::Null),
            ("scale_mode/4", json!("Пиксели")),
        ]);
        assert!(sent
            .iter()
            .any(|(name, input)| name == "project_session.create_ui_document" && input["id"] == 4));
        assert_eq!(sets(&sent)[0]["scale_mode"], "constant_pixel_size");
    }
}
