//! A WASM provider of the Inspector's `skinned_mesh_renderer_section` role:
//! Unity's Skinned Mesh Renderer — draws a rigged model's mesh moved by its
//! bones, with bones per vertex, off-screen updates and shadows.
use axiom_plugin_sdk::form::{choice, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Skinned Mesh Renderer (WASM)";
const KIND: &str = "skinned_mesh_renderer";
const CONTEXT: &str = "project_session.skinned_mesh_renderer";
const TITLE: &str = "Skinned Mesh Renderer";
const ICON: &str = "skinned_mesh";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Меш";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"enabled": true, "cast_shadows": "on", "receive_shadows": true, "in_front": false, "quality": "auto", "update_when_offscreen": false})
}

const FIELDS: &[Field] = &[
    toggle("enabled", "Включён"),
    choice("quality", "Качество", QUALITY),
    toggle("update_when_offscreen", "Вне экрана"),
    choice("cast_shadows", "Тени", SHADOWS),
    toggle("receive_shadows", "Принимает"),
    toggle("in_front", "Поверх мира"),
];

const HINT: &str = "Рисует меш модели со скелетом: вершины двигают кости (аниматор, скрипты). Качество — сколько костей влияют на вершину: меньше — быстрее, но грубее изгибы. «Вне экрана» — обновлять скин, даже когда модель не видна камере (в игре; в редакторе скин обновляется всегда). Добавляется только к мешу модели со скелетом или с формами (FBX, glTF). «Поверх мира» — объект и всё, что под ним, рисуется перед остальными и не уходит в стены: оружие и руки от первого лица.";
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

const QUALITY: &[(&str, &str)] = &[
    ("auto", "Авто"),
    ("one_bone", "1 кость"),
    ("two_bones", "2 кости"),
    ("four_bones", "4 кости"),
];

fn top_rows(_settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mesh = context["mesh"].as_str().unwrap_or(NONE);
    let short = mesh.rsplit('/').take(2).collect::<Vec<_>>();
    let short = short.into_iter().rev().collect::<Vec<_>>().join("/");
    let mut rows = vec![Ui::property("Меш", [Ui::label(short)])];
    match (context["bones"].as_u64(), context["root_bone"].as_str()) {
        (Some(bones), Some(root)) => {
            let root = root.rsplit('/').next().unwrap_or(root);
            rows.push(Ui::property(
                "Кости",
                [Ui::label(format!("{bones}, корень {root}"))],
            ));
        }
        _ if !shapes(context).is_empty() => {}
        _ => rows.push(Ui::hint("Скелет модели не прочитан.")),
    }
    rows.push(material_row(id, context));
    rows
}

fn shapes(context: &Value) -> &[Value] {
    context["shapes"].as_array().map_or(&[], Vec::as_slice)
}

/// The shapes of the mesh: a smile, a blink.
fn bottom_rows(_settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let shapes = shapes(context);
    if shapes.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![Ui::heading("Формы (мимика)")];
    rows.extend(shapes.iter().enumerate().map(|(at, shape)| {
        let weight = shape["weight"].as_f64().unwrap_or(0.0);
        let own = shape["own"].as_f64().unwrap_or(0.0);
        let action = format!("shape:{at}/{id}");
        let field = Ui::number("", weight, 0.01, &action);
        let back = Ui::button("×", &format!("unshape:{at}/{id}"))
            .disabled(weight == own)
            .with_hint("Вернуть как в модели");
        let name = shape["name"].as_str().unwrap_or_default();
        Ui::property(name, [Ui::row([field, back])])
    }));
    rows
}

/// "shape:2" is the third shape; false: back to that of the model.
fn shape_of(key: &str) -> Option<(usize, bool)> {
    let (what, at) = key.split_once(':')?;
    let set = match what {
        "shape" => true,
        "unshape" => false,
        _ => return None,
    };
    Some((at.parse().ok()?, set))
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
                if let Some((at, set)) = shape_of(key) {
                    let shape = shapes(&primary).get(at);
                    let shape = shape.ok_or_else(|| PluginError::invalid("no such shape"))?;
                    let name = &shape["name"];
                    let weight = match set {
                        true => json!(event
                            .value
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?),
                        false => Value::Null,
                    };
                    for other in form::targets(&primary, id) {
                        // Others may be of another model.
                        let own = host::call(CONTEXT, json!({ "id": other }))?;
                        if shapes(&own).iter().any(|own| own["name"] == *name) {
                            let input = json!({"id": other, "name": name, "weight": weight});
                            call("set_mesh_shape", input)?;
                        }
                    }
                    return Ok(Value::Null);
                }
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
            "shapes": [{"name": "Smile", "weight": 0.3, "own": 0.0}, {"name": "Blink", "weight": 0.0, "own": 0.0}],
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
    fn shapes_are_set_and_given_back() {
        let ui = text(&section(&context()));
        assert!(ui.contains("Smile") && ui.contains("shape:1/4") && ui.contains("unshape:0/4"));
        let sent = run(&[("shape:1/4", json!(0.75)), ("unshape:0/4", Value::Null)]);
        let set = sent
            .iter()
            .filter(|(name, _)| name == "project_session.set_mesh_shape");
        let set: Vec<&Value> = set.map(|(_, input)| input).collect();
        let of =
            |id: u64, name: &str, weight: Value| json!({"id": id, "name": name, "weight": weight});
        assert_eq!(*set[0], of(4, "Blink", json!(0.75)));
        assert_eq!(*set[1], of(6, "Blink", json!(0.75)));
        assert_eq!(*set[2], of(4, "Smile", Value::Null));
        // A mesh with shapes needs no bones.
        let mut only = context();
        only["bones"] = Value::Null;
        assert!(!text(&section(&only)).contains("не прочитан"));
    }

    #[test]
    fn bones_quality_and_shadows_are_shown_and_edited() {
        let ui = text(&section(&context()));
        assert!(ui.contains("24, корень Hips") && ui.contains("material/4"));
        let sent = run(&[
            ("quality/4", json!("2 кости")),
            ("update_when_offscreen/4", json!(true)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["quality"], "two_bones");
        assert_eq!(sets[2]["update_when_offscreen"], true);
        let unread = json!({"id": 4, "settings": defaults(), "bones": null});
        assert!(text(&section(&unread)).contains("не прочитан"));
    }
}
