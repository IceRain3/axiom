//! A WASM provider of the Inspector's `mesh_renderer_section` role: Unity's Mesh
//! Renderer — draws the object's mesh with its material and shadow options.
use axiom_plugin_sdk::form::{choice, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Mesh Renderer (WASM)";
const KIND: &str = "mesh_renderer";
const CONTEXT: &str = "project_session.mesh_renderer";
const TITLE: &str = "Mesh Renderer";
const ICON: &str = "mesh_renderer";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Меш";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"enabled": true, "cast_shadows": "on", "receive_shadows": true, "in_front": false})
}

const FIELDS: &[Field] = &[
    toggle("enabled", "Включён"),
    choice("cast_shadows", "Тени", SHADOWS),
    toggle("receive_shadows", "Принимает"),
    toggle("in_front", "Поверх мира"),
];

const HINT: &str = "Рисует меш из компонента «Меш объекта». Выключите — меш не виден, а объект остаётся (коллайдер, скрипты, звук). Тени: «Нет» — не отбрасывает, «Только тень» — сам невидим, но тень есть. Принимает — на нём видны тени других. Материал правится в секции материала. «Поверх мира» — объект и всё, что под ним, рисуется перед остальными и не уходит в стены: оружие и руки от первого лица.";
const NONE: &str = "— нет —";
const SHADOWS: &[(&str, &str)] = &[
    ("off", "Нет"),
    ("on", "Отбрасывает"),
    ("shadows_only", "Только тень"),
];

/// The object's material, assigned from the project's materials.
fn material_row(id: u64, context: &Value) -> Ui {
    let current = context["material"].as_str().unwrap_or(NONE);
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    Ui::property(
        "Материал",
        [Ui::select("", current, options, &format!("material/{id}"))],
    )
}

fn top_rows(_settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = vec![material_row(id, context)];
    if context["has_mesh"] == false {
        rows.push(Ui::hint(
            "У объекта нет меша: добавьте компонент «Меш объекта» и выберите меш.",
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
                if key == "material" {
                    let primary = host::call(CONTEXT, json!({ "id": id }))?;
                    let name = event
                        .value
                        .as_str()
                        .ok_or_else(|| PluginError::invalid("material expects a name"))?;
                    let name = if name == NONE {
                        Value::Null
                    } else {
                        json!(name)
                    };
                    for id in form::targets(&primary, id) {
                        call("assign_material", json!({ "id": id, "name": name }))?;
                    }
                    return Ok(Value::Null);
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
                    call(
                        "set_mesh_component",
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
    fn shadows_and_materials_are_edited() {
        let ui = text(&section(&context()));
        assert!(ui.contains("material/4") && ui.contains("Red"));
        let sent = run(&[
            ("cast_shadows/4", json!("Только тень")),
            ("material/4", json!("Blue")),
            ("material/4", json!(NONE)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["cast_shadows"], "shadows_only");
        let assigned: Vec<_> = sent
            .iter()
            .filter(|(name, _)| name == "project_session.assign_material")
            .map(|(_, input)| input["name"].clone())
            .collect();
        assert_eq!(
            assigned,
            [json!("Blue"), json!("Blue"), Value::Null, Value::Null]
        );
        let bare = json!({"id": 4, "settings": defaults(), "has_mesh": false});
        assert!(text(&section(&bare)).contains("нет меша"));
    }
}
