//! A WASM provider of the Inspector's `light_probe_group_section` role: Unity's
//! Light Probe Group — positions where baked lighting would be sampled.
use axiom_plugin_sdk::form::vector;
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Light Probe Group (WASM)";
const KIND: &str = "light_probe_group";
const CONTEXT: &str = "project_session.light_probe_group";
const TITLE: &str = "Light Probe Group";
const ICON: &str = "light_probe";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Рендеринг";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"probes": [[-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [-0.5, 0.5, -0.5], [0.5, 0.5, -0.5], [-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [0.5, 0.5, 0.5]]})
}

const FIELDS: &[Field] = &[];

const HINT: &str = "Точки (в осях объекта), где запечённое освещение замерялось бы для движущихся объектов. Видны в окне «Сцена» у выбранного объекта. Запекания освещения в движке пока нет: зонды хранятся и редактируются, но на картинку не влияют.";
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

const MAX_PROBES: usize = 4096;
/// Probes listed one by one (more are kept but not listed).
const LISTED: usize = 24;

fn top_rows(settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    let probes = settings["probes"].as_array().cloned().unwrap_or_default();
    rows.push(Ui::property(
        "Зондов",
        [Ui::label(format!("{}", probes.len()))],
    ));
    for (index, probe) in probes.iter().enumerate().take(LISTED) {
        let values: Vec<f64> = (0..3)
            .map(|axis| probe[axis].as_f64().unwrap_or(0.0))
            .collect();
        rows.push(Ui::property(
            format!("{}", index + 1),
            [
                Ui::vector(values, 0.05, &format!("probe.{index}/{id}")),
                Ui::button("×", &format!("probe_remove.{index}/{id}")),
            ],
        ));
    }
    rows.push(Ui::property(
        "Сетка",
        [
            Ui::button("2×2×2", &format!("grid.2/{id}")),
            Ui::button("3×3×3", &format!("grid.3/{id}")),
        ],
    ));
    rows.push(Ui::property(
        "",
        [
            Ui::button("Добавить", &format!("probe_add/{id}")).disabled(probes.len() >= MAX_PROBES),
            Ui::button("Очистить", &format!("clear/{id}")).disabled(probes.is_empty()),
        ],
    ));
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    let mut probes: Vec<Value> = settings["probes"].as_array().cloned().unwrap_or_default();
    let (field, index) = match key.split_once('.') {
        Some((field, index)) => (field, index.parse::<usize>().ok()),
        None => (key, None),
    };
    match field {
        "clear" => probes.clear(),
        "probe_add" => {
            if probes.len() >= MAX_PROBES {
                return Err(PluginError::invalid("at most 4096 probes"));
            }
            // Next to the last one.
            let last = probes.last().cloned().unwrap_or(json!([0.0, 0.0, 0.0]));
            let x = last[0].as_f64().unwrap_or(0.0) + 1.0;
            probes.push(json!([x, last[1], last[2]]));
        }
        "grid" => {
            let side = index
                .filter(|side| (2..=8).contains(side))
                .ok_or_else(|| PluginError::invalid("bad grid"))?;
            probes.clear();
            for i in 0..side * side * side {
                let at = |n: usize| n as f64 / (side - 1) as f64 - 0.5;
                probes.push(json!([
                    at(i % side),
                    at(i / side % side),
                    at(i / (side * side))
                ]));
            }
        }
        "probe_remove" | "probe" => {
            let index = index
                .filter(|index| *index < probes.len())
                .ok_or_else(|| PluginError::invalid("no such probe"))?;
            if field == "probe_remove" {
                probes.remove(index);
            } else {
                let mut holder = json!({ "p": probes[index].clone() });
                form::apply(
                    &mut holder,
                    &[vector("p", "", 0.05, -100000.0, 100000.0)],
                    "p",
                    value,
                )?;
                probes[index] = holder["p"].clone();
            }
        }
        _ => return edit(settings, key, value),
    }
    settings["probes"] = json!(probes);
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
    fn probes_are_added_moved_laid_out_and_removed() {
        let ctx = context();
        let mut settings = defaults();
        assert_eq!(settings["probes"].as_array().unwrap().len(), 8);
        edit_in(&ctx, &mut settings, "probe_add", &Value::Null).unwrap();
        assert_eq!(settings["probes"][8], json!([1.5, 0.5, 0.5]));
        edit_in(
            &ctx,
            &mut settings,
            "probe.8",
            &json!({"axis": 1, "value": 3.0}),
        )
        .unwrap();
        assert_eq!(settings["probes"][8][1], 3.0);
        edit_in(&ctx, &mut settings, "probe_remove.0", &Value::Null).unwrap();
        assert_eq!(settings["probes"].as_array().unwrap().len(), 8);
        edit_in(&ctx, &mut settings, "grid.3", &Value::Null).unwrap();
        assert_eq!(settings["probes"].as_array().unwrap().len(), 27);
        assert_eq!(settings["probes"][26], json!([0.5, 0.5, 0.5]));
        assert!(edit_in(
            &ctx,
            &mut settings,
            "probe.99",
            &json!({"axis": 0, "value": 1.0})
        )
        .is_err());
        edit_in(&ctx, &mut settings, "clear", &Value::Null).unwrap();
        assert_eq!(settings["probes"], json!([]));
        let sent = run(&[("grid.2/4", Value::Null)]);
        assert_eq!(sets(&sent)[0]["probes"].as_array().unwrap().len(), 8);
    }
}
