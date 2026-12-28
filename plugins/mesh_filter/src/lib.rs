//! A WASM provider of the Inspector's `mesh_filter_section` role: Unity's Mesh
//! Filter — which mesh the object has (a built-in primitive or a model's
//! mesh).
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Mesh Filter (WASM)";
const KIND: &str = "mesh_filter";
const CONTEXT: &str = "project_session.mesh_filter";
const TITLE: &str = "Mesh Filter";
const ICON: &str = "mesh_filter";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Меш";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"mesh": "__axiom_builtin__/cube.json"})
}

const FIELDS: &[Field] = &[];

const HINT: &str = "Какой меш у объекта: встроенный (куб, сфера…) или меш модели проекта. Рисует его компонент «Отображение меша». Меш со скелетом (персонаж) хранится в компоненте «Отображение меша с костями», здесь его не выбрать. Без меша объект пустой.";
const NONE: &str = "— нет —";

fn choices(context: &Value) -> Vec<(String, String)> {
    context["meshes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mesh| {
            Some((
                mesh["path"].as_str()?.to_owned(),
                mesh["label"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let current = settings["mesh"].as_str();
    let list = choices(context);
    let label = match current {
        None => NONE.to_owned(),
        Some(path) => list
            .iter()
            .find(|(candidate, _)| candidate == path)
            .map_or(path.to_owned(), |(_, label)| label.clone()),
    };
    let mut options = vec![NONE.to_owned()];
    options.extend(list.into_iter().map(|(_, label)| label));
    let mut rows = vec![Ui::property(
        "Меш",
        [Ui::select("", &label, options, &format!("mesh/{id}")).with_hint(current.unwrap_or(""))],
    )];
    if current.is_none() {
        rows.push(Ui::hint("Меш не выбран: объект ничего не рисует."));
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

/// The mesh is picked by its label.
fn edit_in(context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key != "mesh" {
        return edit(settings, key, value);
    }
    let label = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("mesh expects a name"))?;
    settings["mesh"] = if label == NONE {
        Value::Null
    } else {
        let path = choices(context)
            .into_iter()
            .find(|(_, candidate)| candidate == label)
            .map(|(path, _)| path)
            .ok_or_else(|| PluginError::invalid(format!("unknown mesh {label}")))?;
        json!(path)
    };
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
                        call("remove_mesh_component", json!({ "id": id, "kind": KIND }))?;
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
                    call("set_mesh", json!({"id": id, "mesh": settings["mesh"]}))?;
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
                host::call(
                    "project_session.add_mesh_component",
                    json!({ "kind": KIND }),
                )?;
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
            "meshes": [{"path": "__axiom_builtin__/cube.json", "label": "Cube"},
                {"path": "Models/Crate/material-0.json", "label": "Models/Crate/material-0.json"}],
            "mesh": "__axiom_builtin__/cube.json",
            "material": "Red", "materials": ["Red", "Blue"], "has_mesh": true,
            "bones": 24, "root_bone": "Armature/Hips",
            "objects": [{"id": 4, "name": "Agent"}, {"id": 6, "name": "Goal"}, {"id": 7, "name": "Ledge"}],
            "baked": {"walkable": 1200, "cell": 0.25}, "on_navmesh": true,
            "start_connected": true, "end_connected": false,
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
            .any(|(name, input)| name == "project_session.add_mesh_component"
                && input["kind"] == KIND));
        sent
    }

    #[allow(dead_code)]
    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_mesh_component")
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
    fn meshes_are_picked_by_label() {
        let ui = text(&section(&context()));
        assert!(ui.contains("mesh/4") && ui.contains("Cube"));
        let mut settings = defaults();
        edit_in(
            &context(),
            &mut settings,
            "mesh",
            &json!("Models/Crate/material-0.json"),
        )
        .unwrap();
        assert_eq!(settings["mesh"], "Models/Crate/material-0.json");
        edit_in(&context(), &mut settings, "mesh", &json!(NONE)).unwrap();
        assert!(settings["mesh"].is_null());
        assert!(edit_in(&context(), &mut settings, "mesh", &json!("Teapot")).is_err());
        let empty = json!({"id": 4, "settings": {"mesh": null}, "meshes": []});
        assert!(text(&section(&empty)).contains("не выбран"));
        let sent = run(&[("mesh/4", json!("Cube"))]);
        let meshes: Vec<_> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.set_mesh")
            .map(|(_, input)| input["mesh"].clone())
            .collect();
        assert_eq!(
            meshes,
            vec![
                json!("__axiom_builtin__/cube.json"),
                json!("__axiom_builtin__/cube.json")
            ]
        );
    }
}
