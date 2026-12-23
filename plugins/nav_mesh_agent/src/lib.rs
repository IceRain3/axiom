//! A WASM provider of the Inspector's `nav_mesh_agent_section` role: Unity's
//! NavMesh Agent — walks its object over the baked floors to a destination
//! or a followed object, avoiding others.
use axiom_plugin_sdk::form::{integer, number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "NavMesh Agent (WASM)";
const KIND: &str = "nav_mesh_agent";
const CONTEXT: &str = "project_session.nav_mesh_agent";
const TITLE: &str = "NavMesh Agent";
const ICON: &str = "nav_agent";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Навигация";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"speed": 3.5, "angular_speed": 120.0, "acceleration": 8.0, "stopping_distance": 0.0, "auto_braking": true, "radius": 0.5, "height": 2.0, "base_offset": 0.0, "obstacle_avoidance": true, "avoidance_priority": 50, "auto_traverse_off_mesh_link": true, "max_slope": 45.0, "step_height": 0.4, "target": null})
}

const FIELDS: &[Field] = &[
    number("speed", "Скорость", 0.1, 0.0, 100.0),
    number("angular_speed", "Поворот", 1.0, 0.0, 10000.0),
    number("acceleration", "Ускорение", 0.1, 0.0, 1000.0),
    number("stopping_distance", "Остановка", 0.05, 0.0, 1000.0),
    toggle("auto_braking", "Тормозит"),
    number("radius", "Радиус", 0.05, 0.05, 10.0),
    number("height", "Высота", 0.1, 0.1, 20.0),
    number("base_offset", "Смещение", 0.05, -100.0, 100.0),
    toggle("obstacle_avoidance", "Обход"),
    integer("avoidance_priority", "Приоритет", 0.0, 99.0)
        .when(|settings| settings["obstacle_avoidance"] == true),
    toggle("auto_traverse_off_mesh_link", "Переходы"),
    number("max_slope", "Уклон, °", 1.0, 0.0, 60.0),
    number("step_height", "Ступенька", 0.05, 0.0, 5.0),
];

const HINT: &str = "Ведёт объект по сетке проходимости. Сетка печётся при старте игры из статических коллайдеров и мешей сцены под самого крупного агента (Радиус, Высота, Уклон, Ступенька); в окне «Сцена» её край обведён синим. Цель — идти за объектом без скрипта. Скрипт агента: ctx.destination = [x, y, z] или id объекта, () — стоп; читает ctx.remaining_distance, ctx.has_path, ctx.on_link, ctx.agent_speed. Смещение — высота точки объекта над полом. Приоритет: меньше — важнее, остальные уступают. Переходы — пользоваться компонентами «Переход навигации».";
const NONE: &str = "— нет —";

/// "Name (id)" of a scene object from the context.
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

/// A select of the scene's objects (and "none") for `key`.
fn object_row(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Ui {
    let current = settings[key]
        .as_u64()
        .map_or(NONE.to_owned(), |object| object_label(context, object));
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
    Ui::property(
        label,
        [Ui::select("", &current, options, &format!("{key}/{id}"))],
    )
}

/// The object id of a label made by [`object_label`] (None for "none").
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

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    match context["baked"]["walkable"].as_u64() {
        Some(0) => rows.push(Ui::hint(
            "Пола для ходьбы нет: агенту нужна статическая геометрия под ним (коллайдер или меш), шире его радиуса.",
        )),
        Some(cells) => rows.push(Ui::property(
            "Сетка",
            [Ui::label(format!(
                "{cells} кл. по {:.2} м",
                context["baked"]["cell"].as_f64().unwrap_or(0.0)
            ))],
        )),
        None => {}
    }
    if context["on_navmesh"] == false {
        rows.push(Ui::hint(
            "Агент не стоит на сетке (дальше 2 м от пола): в игре он не двинется. Поставьте его на пол или поправьте Смещение.",
        ));
    }
    rows.push(object_row("Цель", "target", settings, id, context));
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "target" {
        settings["target"] = object_of(value)?;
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
                let primary = host::call(CONTEXT, json!({ "id": id }))?;
                for id in form::targets(&primary, id) {
                    if key == "remove" {
                        call("remove_nav_component", json!({ "id": id, "kind": KIND }))?;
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
                        "set_nav_component",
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
                host::call("project_session.add_nav_component", json!({ "kind": KIND }))?;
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
            .any(|(name, input)| name == "project_session.add_nav_component"
                && input["kind"] == KIND));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_nav_component")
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
    fn targets_and_floor_state_are_shown_and_picked() {
        let ui = text(&section(&context()));
        assert!(ui.contains("1200 кл.") && ui.contains("target/4") && ui.contains("Goal (6)"));
        assert!(!ui.contains("Agent (4)"), "not itself");
        let mut ctx = context();
        ctx["on_navmesh"] = json!(false);
        ctx["baked"] = json!({"walkable": 0, "cell": 0.25});
        let ui = text(&section(&ctx));
        assert!(ui.contains("Пола для ходьбы нет") && ui.contains("не стоит на сетке"));
        let mut settings = defaults();
        edit_in(&ctx, &mut settings, "target", &json!("Goal (6)")).unwrap();
        assert_eq!(settings["target"], 6);
        edit_in(&ctx, &mut settings, "target", &json!(NONE)).unwrap();
        assert!(settings["target"].is_null());
        assert!(edit_in(&ctx, &mut settings, "target", &json!("Goal")).is_err());
        let sent = run(&[("speed/4", json!(500)), ("target/4", json!("Ledge (7)"))]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["speed"], 100.0);
        assert_eq!(sets[2]["target"], 7);
    }
}
